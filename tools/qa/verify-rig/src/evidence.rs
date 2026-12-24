//! **只取证，不判定。** 这里一个 `Verdict` 都不下 —— 结论全部回 `judge` 的纯函数去算，
//! 这样判定逻辑才能在 Linux 上单测。
//!
//! 四个已知坑（写在这里，免得下次重踩）：
//! 1. `FindWindowW` 对本进程自建窗口类**恒返 0**（类名在进程自己注册的表里，不是全局哈希），
//!    所以找 `IsleDesk*Surface` 一律走 `EnumWindows` + `GetClassNameW`。
//! 2. `SetProcessDPIAware()` 必须在**建任何窗口 / 拿任何 DC 之前**调，否则抓回来的帧是
//!    96 dpi 缩放过的，像素差全错。
//! 3. `SetCursorPos` 到**同一坐标**不产生 `WM_MOUSEMOVE`（系统认定位置没变），要造悬停只能用
//!    `SendMessageW(WM_MOUSEMOVE)` 直投；它进不了 `WM_MOUSELEAVE` 那条路（那是系统按真实
//!    光标位置合成的），所以「移出 → 收回」这一段本 rig 产不出证据，只能判未核实。
//! 4. `PrintWindow` 在 windows-sys 0.101 里被挂在 `Win32::Storage::Xps` feature 下（为了抓帧
//!    去开整个 Xps 模块不合理），这里**手写一条 `user32.dll` 声明**，与第十九批手写 dxva2 同一处理。

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_NO_MORE_FILES, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM,
    RECT,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, EnumWindows, GetClassNameW, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, SendMessageW, SetProcessDPIAware, DI_NORMAL, HICON, WM_MOUSEMOVE,
};

use crate::judge::{self, CaptureFail, PidStop, SystemBattery, WifiLink};
use crate::timing::{Stop, WidthRun};

// windows-sys 0.101 把 PrintWindow 放在 Storage::Xps 下，这里自己声明（见模块文档第 4 条）。
// 返回值是 BOOL：非 0 表示这一次抓帧被目标窗口接受了（不代表帧内容非空）。
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: u32) -> i32;
}

/// 一帧 BGRA（自上而下，每像素 4 字节）。
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

/// 一份进程名单，外加「这趟枚举到底走完没有」。
///
/// `stop` 为 `None` 才表示扫到底了：这时空 `pids` 是真的没有这个进程。
/// 枚举半路断掉时 `pids` 只是半截，不能拿来判「它没在跑」。
pub struct PidScan {
    pub pids: Vec<u32>,
    pub stop: Option<PidStop>,
}

/// 进程快照里所有 `exe` 名字匹配的 PID（大小写不敏感）。
pub fn pids_named(exe: &str) -> PidScan {
    let mut out = Vec::new();
    let mut stop = None;
    unsafe {
        let snap: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return PidScan {
                pids: out,
                stop: Some(PidStop::Snapshot),
            };
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        // 一条都没有也是合法的空名单（`ERROR_NO_MORE_FILES`），只有别的错才算没走起来。
        if ok == 0 && GetLastError() != ERROR_NO_MORE_FILES {
            stop = Some(PidStop::First);
        }
        while ok != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case(exe) {
                out.push(entry.th32ProcessID);
            }
            ok = Process32NextW(snap, &mut entry);
        }
        // 循环正常结束也是 `0`：靠 last error 分清「走到底了」和「走到一半断了」。
        if ok == 0 && stop.is_none() && GetLastError() != ERROR_NO_MORE_FILES {
            stop = Some(PidStop::Next);
        }
        CloseHandle(snap);
    }
    out.sort_unstable();
    out.dedup();
    PidScan { pids: out, stop }
}

struct EnumCtx {
    class: String,
    only_visible: bool,
    out: Vec<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut EnumCtx);
    if ctx.only_visible && IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut buf = [0u16; 256];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n > 0 {
        let name = String::from_utf16_lossy(&buf[..n as usize]);
        if name == ctx.class {
            ctx.out.push(hwnd);
        }
    }
    1
}

/// 一次按类名扫描的结果：找到哪些窗口，以及**枚举本身有没有走完**。
///
/// `complete == false` 时 `found` 不完整：`EnumWindows` 返回 0。回调一进一返都是 1，
/// 我们从不主动喊停，所以返回 0 只可能是枚举自己失败（会话切换 / 桌面正在拆）。
/// 这种时候空 `found` 与「一个窗口都没有」同形，必须靠这个位分开。
pub struct ClassScan {
    pub found: Vec<HWND>,
    pub complete: bool,
}

/// 按窗口类名找窗口（`IsleDeskBarSurface` 之类）。走 `EnumWindows`，理由见模块文档第 1 条。
pub fn windows_of_class(class: &str) -> ClassScan {
    let mut ctx = EnumCtx {
        class: class.to_string(),
        only_visible: true,
        out: Vec::new(),
    };
    let ok = unsafe { EnumWindows(Some(enum_cb), &mut ctx as *mut EnumCtx as LPARAM) };
    ClassScan {
        found: ctx.out,
        complete: ok != 0,
    }
}

/// 窗口所属进程 PID。
///
/// # Safety
/// `hwnd` 必须是本桌面上的活窗口（跨进程也可）；调用方负责它在调用期间不被销毁。
pub unsafe fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

/// 窗口矩形的宽（像素）。拿不到返回 `None`。
///
/// # Safety
/// 同 [`window_pid`]。
pub unsafe fn window_width(hwnd: HWND) -> Option<i32> {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetWindowRect(hwnd, &mut rc) };
    if ok == 0 {
        return None;
    }
    Some(rc.right - rc.left)
}

/// 往窗口投一个 `WM_MOUSEMOVE`（窗口坐标系里的 `x` / `y`）。用来造悬停，理由见模块文档第 3 条。
///
/// # Safety
/// 同 [`window_pid`]。这条会真的往目标窗口的窗口过程里塞消息，只在批准的隔离桌面用。
pub unsafe fn mouse_move(hwnd: HWND, x: i32, y: i32) {
    let lparam = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
    unsafe {
        SendMessageW(hwnd, WM_MOUSEMOVE, 0, lparam as isize);
    }
}

/// 抓一帧：`PrintWindow(hwnd, hdc, 2)`（`PW_RENDERFULLCONTENT`）。
///
/// 失败交 [`CaptureFail`] 而不是 `None`：六条失败路径在真机上指向完全不同的下一步（见
/// `CaptureFail` 的各个变体）。**其中一条特别要紧**：`PrintWindow` 说成功、`GetDIBits` 也给了
/// 满行数，但整幅全是 0 —— 那是 `CaptureFail::Blank`，不是一帧「没动的画面」。
///
/// # Safety
/// 同 [`window_pid`]。
pub unsafe fn capture(hwnd: HWND) -> Result<Frame, CaptureFail> {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return Err(CaptureFail::Rect);
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if w <= 0 || h <= 0 {
            return Err(CaptureFail::Size);
        }
        let screen: HDC = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return Err(CaptureFail::Dc);
        }
        let mem: HDC = CreateCompatibleDC(screen);
        let bmp: HBITMAP = CreateCompatibleBitmap(screen, w, h);
        let old: HGDIOBJ = SelectObject(mem, bmp as HGDIOBJ);
        let painted = PrintWindow(hwnd, mem, 2);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // 负高度 = 自上而下，省一次翻转
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = 0; // BI_RGB
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = if painted != 0 {
            GetDIBits(
                mem,
                bmp,
                0,
                h as u32,
                buf.as_mut_ptr() as *mut c_void,
                &mut bi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        if painted == 0 {
            return Err(CaptureFail::Paint);
        }
        if lines <= 0 {
            return Err(CaptureFail::Lines);
        }
        if judge::all_zero(&buf) {
            return Err(CaptureFail::Blank);
        }
        Ok(Frame {
            width: w,
            height: h,
            bgra: buf,
        })
    }
}

/// 抓一帧，最多试 `tries` 次，每次间隔 120 ms。返回 `(结果, 实际用了几次)`。
///
/// 空白帧 / 0 行是第一次真跑最可能挂的地方：窗口刚起来还没进第一次 `WM_PAINT`，
/// `PrintWindow` 会「成功」但内容全 0，`GetDIBits` 也可能回 0。重试次数要如实报出去，
/// 不许把「试了 5 次才拿到」写成「一次拿到」；全试完也没拿到时，交最后一次失败的原因。
///
/// # Safety
/// 同 [`window_pid`]。
pub unsafe fn capture_stable(hwnd: HWND, tries: u32) -> (Result<Frame, CaptureFail>, u32) {
    let mut attempt = 0;
    let mut last = CaptureFail::Rect; // 占位：`tries` 为 0 时不会进循环，调用方一律给 5
    while attempt < tries {
        attempt += 1;
        match unsafe { capture(hwnd) } {
            Ok(f) => return (Ok(f), attempt),
            Err(fail) => last = fail,
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    (Err(last), attempt)
}

/// 按 `interval_ms` 一拍采窗口宽，采 `samples` 次（给时序判定用）。
///
/// 交的是 [`WidthRun`]：**采到几拍、为什么停**都带回去，判定那一步（`timing::run_guard`）
/// 才分得清「岛没展开」和「窗口在采样中途没了」。原来这里直接 `break` 掉、只交 `Vec`，
/// 断流的短序列看起来跟「岛一直没动」一模一样。
///
/// # Safety
/// 同 [`window_pid`]。采集中窗口被销毁时 `GetWindowRect` 会失败，这里记 `Stop::WindowGone` 收手。
pub unsafe fn sample_widths(hwnd: HWND, samples: u32, interval_ms: u64) -> WidthRun {
    let mut out = Vec::with_capacity(samples as usize);
    let mut stop = None;
    let start = std::time::Instant::now();
    for _ in 0..samples {
        let ms = start.elapsed().as_millis() as u32;
        match unsafe { window_width(hwnd) } {
            Some(w) if w > 0 => out.push((ms, w as u32)),
            Some(_) => {
                stop = Some(Stop::NotSized);
                break;
            }
            None => {
                stop = Some(Stop::WindowGone);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(interval_ms));
    }
    WidthRun::new(out, samples, stop)
}

/// 一次「等窗口出现」的结果：等到了没有，等了几轮，其中几轮**根本没看清**。
///
/// `blind` 数的是 `EnumWindows` 没走完的轮数。那些轮里桌面上有什么是不知道的，
/// 不能当成「这一轮没有这个窗口」—— 每轮都瞎的 3 秒，与每轮都看清了确实没有的 3 秒，
/// 交回 `hwnd: None` 是一样的，只有这个数能把两者分开。
pub struct WaitWindow {
    /// 等到了就是这个句柄，等满超时也没有就是 `None`。
    pub hwnd: Option<HWND>,
    /// 一共枚举了几轮（每轮之间隔 80 ms）。
    pub rounds: u32,
    /// 其中枚举本身没走完的轮数。
    pub blind: u32,
}

/// 等某个窗口类出现，最多 `timeout_ms` 毫秒。
///
/// 第一次真跑最可能坏在这：`isled` 建窗口是异步的，rig 一起手就 `EnumWindows` 必然扑空。
/// 但「扑空」有两种：看清了确实还没有（正常，继续等），和枚举自己失败（没看清）。
/// 后者不能当成产品没起来 —— 所以这里把 `blind` 一并交出去，由判定层分开说。
pub fn wait_for_window(class: &str, timeout_ms: u64) -> WaitWindow {
    let start = std::time::Instant::now();
    let mut rounds = 0u32;
    let mut blind = 0u32;
    while start.elapsed().as_millis() < timeout_ms as u128 {
        rounds += 1;
        let scan = windows_of_class(class);
        if let Some(hwnd) = scan.found.into_iter().next() {
            return WaitWindow {
                hwnd: Some(hwnd),
                rounds,
                blind,
            };
        }
        if !scan.complete {
            blind += 1;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    WaitWindow {
        hwnd: None,
        rounds,
        blind,
    }
}

/// 在建窗口 / 拿 DC 之前调一次（模块文档第 2 条）。
pub fn dpi_aware() {
    unsafe {
        SetProcessDPIAware();
    }
}

/// 系统 dpi（主监视器）。
///
/// **必须在 [`dpi_aware`] 之后调**：进程还是 dpi-unaware 时 `GetDpiForSystem` 一律回 96，
/// 真机 144 会被读成 96 —— 这正是 `apps.rs` 里记的「诊断说 96、实际是 144」那个坑。
///
/// 读不到（返回 0）交 `None`：判定侧 [`crate::timing::dpi_guard`] 会把「读不到」与「不是 144」
/// 分开说，都不许当成「尺子对」。
pub fn system_dpi() -> Option<u32> {
    let d = unsafe { GetDpiForSystem() };
    (d > 0).then_some(d)
}

// ---------------------------------------------------------------------------
// 采集口：帧裁切 / 灰度 / 真图标 / 系统读数（第五十八批判定的「量具」）
// ---------------------------------------------------------------------------

impl Frame {
    /// 从帧里裁一块（左上为原点，仍是 BGRA）。越界或宽高非正返回 `None`。
    ///
    /// 实现在 `judge::crop_bgra` —— 纯字节运算放那边才能在 Linux 上单测。
    pub fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Option<Frame> {
        let bgra = judge::crop_bgra(&self.bgra, self.width, self.height, x, y, w, h)?;
        Some(Frame {
            width: w,
            height: h,
            bgra,
        })
    }

    /// 整帧转灰度（`width × height` 字节），可直接喂 judge 的图标 / 缩略图判定。
    pub fn gray(&self) -> Vec<u8> {
        judge::bgra_to_gray(&self.bgra)
    }
}

/// 建一块 32 位自上而下 DIB、交给 `paint` 画、再取回像素。
///
/// **底是黑的**（新建位图全 0）。图标比对只要形状与明暗，不做透明合成 —— 这条偏差记在这里：
/// 真机上若图标 `r` 差一点没过，先回来对这一点，别去调 `ICON_MIN_R`。
unsafe fn grab_dib(w: i32, h: i32, paint: impl FnOnce(HDC)) -> Option<Frame> {
    unsafe {
        let screen: HDC = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let mem: HDC = CreateCompatibleDC(screen);
        let bmp: HBITMAP = CreateCompatibleBitmap(screen, w, h);
        let old: HGDIOBJ = SelectObject(mem, bmp as HGDIOBJ);
        paint(mem);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // 负高度 = 自上而下
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = 0; // BI_RGB
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            buf.as_mut_ptr() as *mut c_void,
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        if lines <= 0 {
            return None;
        }
        Some(Frame {
            width: w,
            height: h,
            bgra: buf,
        })
    }
}

/// 用 shell 取一个文件的真图标，栅格化成 `w × h` 灰度（`w * h` 字节）。
///
/// 路径：`SHGetFileInfoW(SHGFI_ICON)` 拿 `HICON` → `DrawIconEx(DI_NORMAL)` 画进 `w × h` 的
/// DIB（它自己会缩放）→ `GetDIBits` → 灰度。
///
/// 两个取舍写明白：
/// 1. **不用 `ExtractIconEx`**：它对 exe 里非第 0 号图标组会返空，而 Dock 上那几枚正是非主组。
/// 2. `SHGFI_LARGEICON` 的值就是 0，**不能写进或式里**（clippy 会判 `identity_op`）；大图标是默认行为。
///
/// 拿不到（路径不存在、shell 还没起来、`DrawIconEx` 失败）返回 `None`，判定侧会写「未核实」。
pub fn file_icon_gray(path: &str, w: i32, h: i32) -> Option<Vec<u8>> {
    if w <= 0 || h <= 0 || path.is_empty() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        let ok = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON,
        );
        if ok == 0 || info.hIcon.is_null() {
            return None;
        }
        let icon: HICON = info.hIcon;
        let frame = grab_dib(w, h, |hdc| {
            DrawIconEx(hdc, 0, 0, icon, w, h, 0, std::ptr::null_mut(), DI_NORMAL);
        });
        // HICON 必须还回去：`SHGetFileInfoW` 把它交给我们了，不 `DestroyIcon` 就每调一次漏一个。
        DestroyIcon(icon);
        frame.map(|f| f.gray())
    }
}

/// 进程内单调毫秒，与顶栏 `now_ms()` 是同一个计数器（`GetTickCount64`）。
///
/// 读数行的 `t=` 就是它写的，年龄=此刻−行里的值；用别的时钟（`SystemTime`）算会差出开机时长。
pub fn now_ms() -> u64 {
    isle_win32::glass::monotonic_ms()
}

/// 系统主音量（0–100），Core Audio 端点音量。
///
/// 一次性读法（每次重建端点）：D 项一轮只读一次，不需要 [`isle_win32::sysstat::VolumeMeter`]
/// 那个缓存版；静音时**照读数值**，静音该画 `—` 是 `SystemTexts` 那边的降级规则，这里如实给数。
pub fn volume_percent() -> Option<u8> {
    isle_win32::sysstat::volume_percent()
}

/// `GetSystemPowerStatus`：本机有没有电池、电量几格。
///
/// 三种「拿不到」要分开，别糊成一个：
/// - 调用失败 → `None`（判定写「未核实」）；
/// - `BatteryFlag = 128`（没有系统电池）→ `Some(NoBattery)`，**这不是 0%**；
/// - `BatteryLifePercent = 255`（未知）→ `None`，不许当 0% 用。
pub fn power_status() -> Option<SystemBattery> {
    const BATTERY_FLAG_NO_BATTERY: u8 = 128;
    const BATTERY_PERCENT_UNKNOWN: u8 = 255;
    unsafe {
        let mut st: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut st) == 0 {
            return None;
        }
        if st.BatteryFlag == BATTERY_FLAG_NO_BATTERY {
            return Some(SystemBattery::NoBattery);
        }
        if st.BatteryLifePercent == BATTERY_PERCENT_UNKNOWN {
            return None;
        }
        Some(SystemBattery::Percent(st.BatteryLifePercent))
    }
}

/// `GetAdaptersAddresses` 里 `IF_TYPE_IEEE80211`（71）的适配器与 `OperStatus`。
///
/// 判「有没有无线适配器」而不是「有没有网」—— 后者与 Wi-Fi 那一枚画的 `—` / 「断」不是一回事
/// （台式机一个无线适配器都没有，应画 `—`）。
///
/// 三个实现坑：
/// 1. **两次调用是固定套路**：第一次返回 `ERROR_BUFFER_OVERFLOW`（111）并把所需字节数写进
///    `size`，第二次才取到数据。只调一次必然拿到空。
/// 2. **缓冲区按 `u64` 分配**：`IP_ADAPTER_ADDRESSES_LH` 是 8 字节对齐的，
///    用 `Vec<u8>` 再强转成结构指针是未对齐读（UB）。这里用 `Vec<u64>` 保证对齐。
/// 3. `IF_TYPE_IEEE80211 = 71`、`IfOperStatusUp = 1` 直接写字面量：为了拿这两个常量去开
///    `Win32_NetworkManagement_Ndis` 整个 feature 不值，值本身在 IP Helper 与 Ndis 文档里都是定死的。
pub fn wifi_link() -> Option<WifiLink> {
    const ERROR_BUFFER_OVERFLOW_CODE: u32 = 111;
    const AF_UNSPEC: u32 = 0;
    const IF_TYPE_IEEE80211: u32 = 71;
    const IF_OPER_STATUS_UP: i32 = 1;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = vec![0; size as usize / 8 + 1];
    let mut code: u32 = 0;
    for _ in 0..3 {
        size = size.max(16 * 1024);
        buf = vec![0; size as usize / 8 + 1];
        code = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if code != ERROR_BUFFER_OVERFLOW_CODE {
            break;
        }
        // 溢出时 `size` 已被写成所需字节数，下一轮按它重分配。
    }
    if code != 0 {
        return None;
    }

    let mut any_wifi = false;
    let mut any_up = false;
    let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // 链表以 `Next` 为空结束；这里不设条数上限，链长由系统数据决定，读不到长度上限。
    while !cur.is_null() {
        let a = unsafe { &*cur };
        if a.IfType == IF_TYPE_IEEE80211 {
            any_wifi = true;
            if a.OperStatus == IF_OPER_STATUS_UP {
                any_up = true;
            }
        }
        cur = a.Next;
    }
    Some(if !any_wifi {
        WifiLink::NoWirelessAdapter
    } else if any_up {
        WifiLink::Up
    } else {
        WifiLink::Down
    })
}
