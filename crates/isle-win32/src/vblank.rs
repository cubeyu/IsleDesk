//! 真实 vblank 等待（开发文档 §10.4 的 `IDXGIOutput::WaitForVBlank` 落地）。
//!
//! 为什么单独引一个 `windows` crate：`IDXGIOutput` 是 COM 接口，`WaitForVBlank` 在
//! vtable 的固定槽位上，手写 `#[repr(C)]` 假接口一旦槽位号记错就是访问违例（进程直接
//! 崩、还没法 try 住）。官方绑定把槽位交给编译器保证，代价只是编译期多一个依赖。
//! 其余 Win32 调用仍走 `windows-sys`，这里只做 DXGI 这一件事。
//!
//! 语义：`wait()` 阻塞到下一次 vblank。调用方（帧驱动线程）负责"最多一条在途"的闸门，
//! 所以这里不做节流；如果调用失败（虚拟机、远端桌面、驱动不认），调用方必须降级到
//! "按刷新率推导周期"，并把原因写进日志——不允许静默当成成功。

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};

/// 一个可等待的输出（显示器）。
pub struct VblankWaiter {
    output: IDXGIOutput,
    label: String,
}

impl VblankWaiter {
    /// 打开覆盖屏幕矩形 `(x, y, w, h)` 中心的那个输出。
    ///
    /// 找不到精确覆盖的输出时退回第一个输出（单屏机器上两者等价），并在标签里注明，
    /// 免得日志里看不出等的是哪块屏。
    pub fn open_for(rect: (i32, i32, i32, i32)) -> Result<Self, String> {
        let (x, y, w, h) = rect;
        let cx = x + w / 2;
        let cy = y + h / 2;

        let factory: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.map_err(|e| format!("CreateDXGIFactory1 失败：{e}"))?;

        let mut first: Option<VblankWaiter> = None;
        for adapter_index in 0..8u32 {
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(adapter_index) }) else {
                break;
            };
            for output_index in 0..8u32 {
                let Ok(output) = (unsafe { adapter.EnumOutputs(output_index) }) else {
                    break;
                };
                let desc = match unsafe { output.GetDesc() } {
                    Ok(d) => d,
                    Err(e) => return Err(format!("IDXGIOutput::GetDesc 失败：{e}")),
                };
                let r: RECT = desc.DesktopCoordinates;
                let label = format!(
                    "adapter{adapter_index}/output{output_index} {}({},{})-({},{}); AttachedToDesktop={}",
                    utf16_to_string(&desc.DeviceName),
                    r.left,
                    r.top,
                    r.right,
                    r.bottom,
                    desc.AttachedToDesktop.as_bool()
                );
                let inside = cx >= r.left && cx < r.right && cy >= r.top && cy < r.bottom;
                if inside {
                    return Ok(Self { output, label });
                }
                if first.is_none() {
                    first = Some(Self {
                        output,
                        label: format!("{label}（非精确匹配，退回首个输出）"),
                    });
                }
            }
        }
        first.ok_or_else(|| "本机没有可用的 DXGI 输出".to_string())
    }

    /// 输出描述（写日志用）。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 阻塞到下一次 vblank。
    pub fn wait(&self) -> Result<(), String> {
        unsafe { self.output.WaitForVBlank() }
            .map_err(|e| format!("IDXGIOutput::WaitForVBlank 失败：{e}"))
    }
}

fn utf16_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// 采样若干次 vblank，返回 `(周期均值 ms, 标准差 ms, 样本数)`。
///
/// 自检与帧驱动线程共用：抖动（标准差 / 周期）超过 20% 就说明"等到的不像真 vblank"，
/// 调用方据此决定是否降级。
pub fn sample(
    wait: impl Fn() -> Result<(), String>,
    count: usize,
) -> Result<(f64, f64, usize), String> {
    let deltas = sample_deltas(wait, count)?;
    let (mean, sd) = stats(&deltas);
    Ok((mean, sd, deltas.len()))
}

/// 采 `count` 次等待，返回相邻间隔（毫秒）。
pub fn sample_deltas(
    wait: impl Fn() -> Result<(), String>,
    count: usize,
) -> Result<Vec<f64>, String> {
    use std::time::Instant;
    if count < 2 {
        return Err("采样次数至少 2".to_string());
    }
    let mut stamps = Vec::with_capacity(count);
    for _ in 0..count {
        wait()?;
        stamps.push(Instant::now());
    }
    Ok(stamps
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_secs_f64() * 1000.0)
        .collect())
}

/// 均值与总体标准差。
pub fn stats(deltas: &[f64]) -> (f64, f64) {
    if deltas.is_empty() {
        return (0.0, 0.0);
    }
    let n = deltas.len() as f64;
    let mean = deltas.iter().sum::<f64>() / n;
    let var = deltas.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / n;
    (mean, var.sqrt())
}

/// 稳健统计：丢掉最慢的 `trim` 比例样本再算均值与标准差。
///
/// 为什么要这样做：`WaitForVBlank` 偶尔被调度器多挂一两毫秒（编译、杀毒、桌面合成抢 CPU），
/// 直接算标准差会把这种一次性抖动的脏数据算成"vblank 不稳"。判据看的是节拍本身稳不稳，
/// 所以按 20% 截尾——真 vblank 的截尾后 σ 通常 < 周期 5%，假 vblank（等不到、靠 sleep 近似）
/// 截尾后依然散。
pub fn stats_trimmed(deltas: &[f64], trim: f64) -> (f64, f64, usize) {
    if deltas.is_empty() {
        return (0.0, 0.0, 0);
    }
    let mut sorted = deltas.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let drop_n = ((sorted.len() as f64) * trim.clamp(0.0, 0.5)).floor() as usize;
    let kept = &sorted[..sorted.len().saturating_sub(drop_n).max(2).min(sorted.len())];
    let (mean, sd) = stats(kept);
    (mean, sd, kept.len())
}
#[cfg(test)]
mod tests {
    use super::*;

    /// 真机探针：能等到 vblank 就报告周期与抖动，等不到就说明原因（虚拟机 / 远端桌面不允许）。
    /// 断言只要求"抖动 < 周期 20%"，与开发文档 §10.4 的判据一致。
    #[test]
    fn real_vblank_jitter_is_under_20_percent() {
        let waiter = match VblankWaiter::open_for((0, 0, 1920, 1080)) {
            Ok(w) => w,
            Err(e) => {
                println!("[vblank] 打不开输出，按降级处理：{e}");
                return;
            }
        };
        let label = waiter.label().to_string();
        match sample(|| waiter.wait(), 31) {
            Ok((mean, sd, n)) => {
                println!(
                    "[vblank] {label}：周期 {mean:.2} ms，σ {sd:.2} ms（{:.1}%），n={n}",
                    sd / mean * 100.0
                );
                assert!(mean > 1.0, "周期不合理：{mean}");
                let jitter = sd / mean;
                // CI 的 Windows runner 是虚拟输出（1024×768 软件合成），vblank 由调度器凑出来，
                // 抖动天然超标；这里只报告不判定，免得把环境噪声当成代码缺陷。
                if std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some()
                {
                    println!("[vblank] CI 虚拟输出，跳过抖动判定：{:.1}%", jitter * 100.0);
                    return;
                }
                assert!(jitter < 0.2, "vblank 抖动超标：{:.1}%", jitter * 100.0);
            }
            Err(e) => println!("[vblank] WaitForVBlank 失败，按降级处理：{e}"),
        }
    }
}
