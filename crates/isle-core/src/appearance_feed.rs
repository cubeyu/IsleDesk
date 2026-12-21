//! 外观采样流水线：原始亮度 →（低通 + 抑制）→ 调度器。
//!
//! `appearance.light_filter_tau_s` 与 `appearance.emit_delta` 从第六十批起就在 schema
//! 里、被校验、被序列化，但**没有运行期读取者**（第七十三条已登记 §5）。这一层把
//! `isle_appearance::LowPass` 接到产品路径上：
//!
//! ```text
//! preview::luminance_at（太阳高度角解析）─┐
//!                                        ├─ SampleFeed::feed ─→ Some(L) ─→ ThemeScheduler::on_sample
//! appearance.light_filter_tau_s ─────────┤                     └→ None：这一拍不判
//! appearance.emit_delta ─────────────────┘
//! ```
//!
//! ## 三条口径
//!
//! 1. **`dt` 取两次喂入的时刻差**，不是"上次发射到现在"。一阶 IIR 的 `α = dt/(τ+dt)`
//!    描述的是这一帧推进了多少，跟抑制与否无关。
//! 2. **时钟回拨 / 同毫秒重入按 `dt = 0` 处理**：不推进滤波状态，也不把 `last_ms`
//!    往回拨（否则回拨一次之后每帧都当 0 推进，滤波等于冻住）。
//! 3. **抑制掉的帧不返回任何值**。调用方拿到 `None` 就不该判主题——把抑制值当成
//!    "亮度没变"再喂给调度器，等于把去抖做两遍，`schedule.debounce_ms` 会失真。
//!
//! 参数越界（非有限、τ ≤ 0、δ ∉ [0,1]）在这里各自回默认值，不报错：`Config::repair`
//! 已经在读盘时修过一遍，能走到这里的越界值只可能来自测试或直接构造。

use isle_appearance::LowPass;

use crate::config::Config;

/// τ 的默认值（秒），与 `Config::default().appearance.light_filter_tau_s` 一致。
pub const DEFAULT_TAU_S: f64 = 60.0;
/// 抑制阈值默认值，与 `Config::default().appearance.emit_delta` 一致。
pub const DEFAULT_EMIT_DELTA: f64 = 0.002;

/// 原始亮度进、可用于判主题的亮度出。
#[derive(Debug, Clone)]
pub struct SampleFeed {
    tau_s: f64,
    emit_delta: f64,
    lp: LowPass,
    /// 上一次喂入的时刻（毫秒）。`None` = 还没喂过。
    last_ms: Option<u64>,
    /// 喂进来的帧数。
    fed: u64,
    /// 因低于 `emit_delta` 被抑制的帧数。
    suppressed: u64,
}

impl SampleFeed {
    /// 按给定参数建。越界值各自回默认（见模块注释第 4 段）。
    pub fn new(tau_s: f64, emit_delta: f64) -> Self {
        let (tau_s, emit_delta) = sanitize(tau_s, emit_delta);
        Self {
            tau_s,
            emit_delta,
            lp: LowPass::new(tau_s, emit_delta),
            last_ms: None,
            fed: 0,
            suppressed: 0,
        }
    }

    /// 照 `config.appearance` 的两个键建。
    pub fn from_config(cfg: &Config) -> Self {
        Self::new(cfg.appearance.light_filter_tau_s, cfg.appearance.emit_delta)
    }

    /// 喂一帧原始亮度，返回需要判主题的亮度（被抑制时 `None`）。
    ///
    /// 首帧直接对齐到原始值并返回——不这样的话，冷启动头几拍会被 `emit_delta`
    /// 压住，桌面停在启动时的主题上不动。
    pub fn feed(&mut self, raw: f64, now_ms: u64) -> Option<f64> {
        let dt_s = match self.last_ms {
            Some(prev) if now_ms >= prev => (now_ms - prev) as f64 / 1000.0,
            // 首帧、或时钟回拨：不推进。
            _ => 0.0,
        };
        match self.last_ms {
            None => self.last_ms = Some(now_ms),
            Some(prev) if now_ms >= prev => self.last_ms = Some(now_ms),
            Some(_) => {}
        }
        self.fed = self.fed.saturating_add(1);
        match self.lp.update(raw, dt_s) {
            Some(v) => Some(v),
            None => {
                self.suppressed = self.suppressed.saturating_add(1);
                None
            }
        }
    }

    /// 参数变了就换滤波器：值不跳（对齐到当前值），抑制基准一起重置。
    ///
    /// 返回是否真的换了。参数没变时**不**碰状态——`on_reload` 每次都会调它，
    /// 无脑重建会让每改一次无关配置就把滤波进度清零。
    pub fn retune(&mut self, tau_s: f64, emit_delta: f64) -> bool {
        let (tau_s, emit_delta) = sanitize(tau_s, emit_delta);
        if tau_s == self.tau_s && emit_delta == self.emit_delta {
            return false;
        }
        self.tau_s = tau_s;
        self.emit_delta = emit_delta;
        let keep = self.lp.value();
        self.lp = LowPass::new(tau_s, emit_delta);
        self.lp.reset(keep);
        true
    }

    /// 最近一次滤波后的亮度（不论有没有返回过）。
    pub fn value(&self) -> Option<f64> {
        self.lp.value()
    }

    pub fn tau_s(&self) -> f64 {
        self.tau_s
    }

    pub fn emit_delta(&self) -> f64 {
        self.emit_delta
    }

    pub fn last_ms(&self) -> Option<u64> {
        self.last_ms
    }

    /// 喂入帧数。
    pub fn fed(&self) -> u64 {
        self.fed
    }

    /// 被抑制的帧数。
    pub fn suppressed(&self) -> u64 {
        self.suppressed
    }

    /// 一行诊断：`τ=60s δ=0.002 fed=12 suppressed=9 L=0.4821`。
    pub fn summary(&self) -> String {
        match self.value() {
            Some(v) => format!(
                "τ={}s δ={} fed={} suppressed={} L={v:.4}",
                trim(self.tau_s),
                trim(self.emit_delta),
                self.fed,
                self.suppressed
            ),
            None => format!(
                "τ={}s δ={} fed={} suppressed={} L=-",
                trim(self.tau_s),
                trim(self.emit_delta),
                self.fed,
                self.suppressed
            ),
        }
    }
}

fn sanitize(tau_s: f64, emit_delta: f64) -> (f64, f64) {
    let tau = if tau_s.is_finite() && tau_s > 0.0 {
        tau_s
    } else {
        DEFAULT_TAU_S
    };
    let delta = if emit_delta.is_finite() && (0.0..=1.0).contains(&emit_delta) {
        emit_delta
    } else {
        DEFAULT_EMIT_DELTA
    };
    (tau, delta)
}

/// 60.0 → "60"、0.002 → "0.002"，日志里不留 `60.000000`。
fn trim(v: f64) -> String {
    format!("{v}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_passes_through() {
        let mut f = SampleFeed::new(60.0, 0.002);
        assert_eq!(f.feed(0.73, 1_000), Some(0.73));
        assert_eq!(f.value(), Some(0.73));
        assert_eq!(f.fed(), 1);
        assert_eq!(f.suppressed(), 0);
        assert_eq!(f.last_ms(), Some(1_000));
    }

    #[test]
    fn small_change_is_suppressed_and_counted() {
        let mut f = SampleFeed::new(60.0, 0.002);
        f.feed(0.5, 0);
        assert_eq!(f.feed(0.5001, 10_000), None);
        assert_eq!(f.fed(), 2);
        assert_eq!(f.suppressed(), 1);
        // 被抑制的帧仍然推进了滤波状态：值已经不是 0.5
        assert!(f.value().unwrap() > 0.5);
    }

    #[test]
    fn big_step_after_long_dt_passes() {
        let mut f = SampleFeed::new(60.0, 0.002);
        f.feed(0.0, 0);
        // 一拍 10 s、τ=60 s：α = 1/7。连喂 40 拍（≈6.7τ）应逼近 1 并越过 0.002。
        let mut emitted = 0;
        for i in 1..=40u64 {
            if f.feed(1.0, i * 10_000).is_some() {
                emitted += 1;
            }
        }
        assert!(emitted > 0, "一路喂阶跃却一次没放行");
        assert!(f.value().unwrap() > 0.99);
        assert_eq!(f.fed(), 41);
        assert_eq!(f.fed() - f.suppressed(), emitted + 1);
    }

    #[test]
    fn clock_going_backwards_does_not_advance() {
        let mut f = SampleFeed::new(60.0, 0.002);
        f.feed(0.0, 10_000);
        // 回拨到 5 000：dt 当 0 → 滤波停在 0.0 → 幅度不够，这一拍也不发射。
        assert_eq!(f.feed(1.0, 5_000), None, "回拨那拍不该发射");
        assert_eq!(f.value(), Some(0.0), "回拨不该推进滤波");
        assert_eq!(f.last_ms(), Some(10_000), "last_ms 不该被回拨带走");
        // 回到 20 000：dt 应是 10 s（相对 10 000），不是 15 s。
        let before = f.value().unwrap();
        f.feed(1.0, 20_000);
        let after = f.value().unwrap();
        let alpha = 10.0 / 70.0;
        let expected = before + (1.0 - before) * alpha;
        assert!(
            (after - expected).abs() < 1e-12,
            "after={after} expected={expected}"
        );
    }

    #[test]
    fn first_frame_ignores_now_zero() {
        // 首帧 now_ms=0 也要落 last_ms，否则下一拍的 dt 会把 0 当"没喂过"。
        let mut f = SampleFeed::new(60.0, 0.0);
        f.feed(0.4, 0);
        assert_eq!(f.last_ms(), Some(0));
        f.feed(0.4, 10_000);
        assert_eq!(f.last_ms(), Some(10_000));
    }

    #[test]
    fn from_config_reads_both_keys() {
        let mut cfg = Config::default();
        cfg.appearance.light_filter_tau_s = 5.0;
        cfg.appearance.emit_delta = 0.25;
        let f = SampleFeed::from_config(&cfg);
        assert_eq!(f.tau_s(), 5.0);
        assert_eq!(f.emit_delta(), 0.25);
    }

    #[test]
    fn tau_from_config_changes_response() {
        let mut slow = Config::default();
        slow.appearance.light_filter_tau_s = 600.0;
        let mut fast = Config::default();
        fast.appearance.light_filter_tau_s = 1.0;
        let mut a = SampleFeed::from_config(&slow);
        let mut b = SampleFeed::from_config(&fast);
        a.feed(0.0, 0);
        b.feed(0.0, 0);
        // 同一段时长：τ 大的走得更少。
        for i in 1..=6u64 {
            a.feed(1.0, i * 10_000);
            b.feed(1.0, i * 10_000);
        }
        assert!(b.value().unwrap() > a.value().unwrap());
        assert!(b.value().unwrap() > 0.99);
        assert!(a.value().unwrap() < 0.2);
    }

    #[test]
    fn out_of_range_params_fall_back_to_defaults() {
        let f = SampleFeed::new(f64::NAN, -1.0);
        assert_eq!(f.tau_s(), DEFAULT_TAU_S);
        assert_eq!(f.emit_delta(), DEFAULT_EMIT_DELTA);
        let f = SampleFeed::new(0.0, 2.0);
        assert_eq!(f.tau_s(), DEFAULT_TAU_S);
        assert_eq!(f.emit_delta(), DEFAULT_EMIT_DELTA);
    }

    #[test]
    fn retune_is_noop_when_params_unchanged() {
        let mut f = SampleFeed::new(60.0, 0.002);
        f.feed(0.0, 0);
        f.feed(0.9, 10_000);
        let before = f.value().unwrap();
        assert!(!f.retune(60.0, 0.002), "参数没变不该重建");
        assert_eq!(f.value(), Some(before), "滤波进度该原样保留");
    }

    #[test]
    fn retune_keeps_value_and_resets_suppression() {
        let mut f = SampleFeed::new(60.0, 0.002);
        f.feed(0.0, 0);
        f.feed(0.9, 10_000);
        let before = f.value().unwrap();
        assert!(f.retune(1.0, 0.002), "τ 变了要重建");
        assert_eq!(f.value(), Some(before), "重建不该让亮度跳变");
        // 新滤波器从当前值起算：微小变化仍被抑制（基准 = 当前值）。
        assert_eq!(f.feed(before + 0.0005, 20_000), None);
        // 换参数后再喂一大步就该放行。
        assert!(f.feed(0.0, 30_000).is_some());
    }

    #[test]
    fn summary_shape() {
        let mut f = SampleFeed::new(60.0, 0.002);
        assert!(f.summary().contains("L=-"), "没喂过时亮度写 -");
        f.feed(0.48213, 1_000);
        assert_eq!(f.summary(), "τ=60s δ=0.002 fed=1 suppressed=0 L=0.4821");
    }
}
