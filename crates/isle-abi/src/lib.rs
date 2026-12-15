//! IsleDesk 对外 C ABI 层（`isle-abi`）。
//!
//! 这是 Rust 侧唯一的 FFI 出口：把会话状态、亮度、材质、停靠边等能力以
//! 不透明整数句柄 + 纯数值错误码的形式暴露给 CTools / Tako / Go / Python
//! 等外部宿主，不在导出签名里出现任何 Rust 类型（`String` / `Vec` / `Arc` /
//! `Result` 一律不出现在 `extern "C"` 签名中）。
//!
//! ## 契约口径
//!
//! - ABI 契约版本与 crate 版本同号：`0.1.0`，编码为 `(major << 16) | (minor << 8) | patch`。
//! - 句柄从 `1` 开始单调递增，`0` 永远表示“无句柄”；句柄号一经 shutdown 永不复用。
//! - 每个导出函数整体包在 `catch_unwind` 里，panic 一律转成错误码，**绝不允许
//!   unwind 穿过 FFI 边界**，进程必须保持存活。
//! - v0.1.0 的 `Session` 是不可变的：材质 / 边 / 可见性 / 亮度在 `start` 时定死，
//!   setter 与事件推送留给 v0.2。
//!
//! ## 依赖边界
//!
//! 本 crate 只依赖 `isle-appearance`（纯逻辑亮度映射）+ `serde` + `serde_json`，
//! **禁止**依赖 `isle-win32` / `windows-sys`，保证在 Linux CI 上可编译、可跑测试。

#![deny(unsafe_op_in_unsafe_fn)]

use std::cell::Cell;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde::Deserialize;

/// ABI 契约主版本（对应 C 头文件 `ISLEDESK_VERSION_MAJOR`）。
pub const ABI_VERSION_MAJOR: u32 = 0;
/// ABI 契约次版本（对应 `ISLEDESK_VERSION_MINOR`）。
pub const ABI_VERSION_MINOR: u32 = 1;
/// ABI 契约补丁版本（对应 `ISLEDESK_VERSION_PATCH`）。
pub const ABI_VERSION_PATCH: u32 = 0;
/// 编码后的 ABI 版本号：`(major << 16) | (minor << 8) | patch`，当前为 `0x000100`。
pub const ABI_VERSION: u32 =
    (ABI_VERSION_MAJOR << 16) | (ABI_VERSION_MINOR << 8) | ABI_VERSION_PATCH;

// ---- 状态码 / 错误码（`int32_t`，绝不用字符串返回）----

/// 成功。
pub const ISLEDESK_OK: i32 = 0;
/// 必需指针为 NULL（v0.1.0 无必填 out 参数，保留给 v0.2）。
pub const ISLEDESK_E_NULL_POINTER: i32 = -1;
/// `config_json` 不是合法 UTF-8。
pub const ISLEDESK_E_INVALID_UTF8: i32 = -2;
/// `config_json` 长度 > 1 MiB（1048576 字节）。
pub const ISLEDESK_E_CONFIG_TOO_LARGE: i32 = -3;
/// JSON 语法错误。
pub const ISLEDESK_E_INVALID_JSON: i32 = -4;
/// JSON 合法但字段值非法（未知材质名、不支持的停靠边、altitude 非数 / 越界等）。
pub const ISLEDESK_E_INVALID_CONFIG: i32 = -5;
/// 句柄为 0、从未存在、或已 shutdown。
pub const ISLEDESK_E_INVALID_HANDLE: i32 = -6;
/// `what` 不在已定义枚举内。
pub const ISLEDESK_E_INVALID_QUERY: i32 = -7;
/// Rust 侧 panic 已被 `catch_unwind` 捕获（进程必须活着）。
pub const ISLEDESK_E_PANIC: i32 = -8;
/// 其它内部错误（如句柄表锁中毒）。
pub const ISLEDESK_E_INTERNAL: i32 = -9;

// ---- `isledesk_query_state` 的 `what` 枚举 ----

/// 查询当前亮度标量，千分比整数 `0..=1000`（1000 = 最亮 / 夜）。
pub const ISLEDESK_QUERY_LUMINANCE: u32 = 1;
/// 查询材质枚举：1=liquid-glass，2=acrylic，3=neumorph，4=pixel。
pub const ISLEDESK_QUERY_MATERIAL: u32 = 2;
/// 查询停靠边：1=bottom，2=top，3=left，4=right。
pub const ISLEDESK_QUERY_DOCK_EDGE: u32 = 3;
/// 查询可见性：0=不显示，1=显示。
pub const ISLEDESK_QUERY_VISIBLE: u32 = 4;

/// `config_json` 长度上限：1 MiB。
const CONFIG_MAX_BYTES: usize = 1_048_576;

/// 一次 IsleDesk 会话的不可变快照（v0.1.0 启动时定死，后续不支持改写）。
struct Session {
    /// 材质枚举值（1..=4）。
    material: u32,
    /// 停靠边枚举值（v0.1.0 仅 1=bottom）。
    edge: u32,
    /// 是否显示：0=不显示，1=显示。
    visible: u32,
    /// 亮度千分比整数，`0..=1000`。
    luminance: i64,
}

/// 全局句柄表：句柄号 → 会话 `Arc`。
///
/// `query` 时先在锁内 `Arc::clone`，出锁后再读状态，避免长时间持锁并与
/// `shutdown` 相互阻塞。
static SESSIONS: LazyLock<Mutex<std::collections::HashMap<u64, Arc<Session>>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

/// 句柄发号器：从 `1` 开始单调递增，`0` 永不分配，已发放的号永不复用。
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

// 线程局部的“上一次 `start` 失败错误码”（errno 风格）。
// `start` 成功后清零为 `ISLEDESK_OK`；`start` panic 时写 `ISLEDESK_E_PANIC`。
//
// `#[allow]` 不是偷懒：初值本来就已经写成 `const { Cell::new(..) }` 了，
// 但 clippy 1.97 的 `missing_const_for_thread_local` 仍会对这个形态误报
// （检查器没识别 const 块），开 -D warnings 会直接红。留注释说明，等上游修。
// 注意属性要挂在宏内部的 static 上：挂在外层会被判 unused attribute。
thread_local! {
    #[allow(clippy::missing_const_for_thread_local)]
    static LAST_ERROR: Cell<i32> = const { Cell::new(ISLEDESK_OK) };
}

fn set_last_error(code: i32) {
    LAST_ERROR.with(|cell| cell.set(code));
}

/// FFI 边界保护：把整个函数体包进 `catch_unwind`，panic 不允许穿出边界。
///
/// 捕获到 panic 时写入线程局部 `ISLEDESK_E_PANIC`，并返回调用方给定的
/// `fallback` 数值。`AssertUnwindSafe` 用于放行闭包对局部状态的捕获。
fn guard<T, F>(fallback: T, f: F) -> T
where
    F: FnOnce() -> T + std::panic::UnwindSafe,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            set_last_error(ISLEDESK_E_PANIC);
            fallback
        }
    }
}

/// 解析材质名到枚举值。
///
/// 接受既有别名 `"liquid_glass"`、`"liquid-glaze"`；其它名字返回
/// `ISLEDESK_E_INVALID_CONFIG`。
fn parse_material(name: Option<&str>) -> Result<u32, i32> {
    match name {
        None | Some("liquid-glass") | Some("liquid_glass") | Some("liquid-glaze") => Ok(1),
        Some("acrylic") => Ok(2),
        Some("neumorph") => Ok(3),
        Some("pixel") => Ok(4),
        Some(_) => Err(ISLEDESK_E_INVALID_CONFIG),
    }
}

/// 解析停靠边。v0.1.0 只实现 `bottom`，其余边一律拒绝，不静默回退。
fn parse_edge(position: Option<&str>) -> Result<u32, i32> {
    match position {
        None | Some("bottom") => Ok(1),
        Some(_) => Err(ISLEDESK_E_INVALID_CONFIG),
    }
}

/// `dock` 段的可选字段；缺失沿用默认值，未知字段忽略（前向兼容）。
#[derive(Deserialize)]
struct DockConfig {
    enabled: Option<bool>,
    position: Option<String>,
    material: Option<String>,
}

/// `appearance` 段的可选字段。
#[derive(Deserialize)]
struct AppearanceConfig {
    altitude_deg: Option<f64>,
}

/// 对外配置 JSON 的反序列化模型；顶层必须是 object。
#[derive(Deserialize)]
struct AbiConfig {
    dock: Option<DockConfig>,
    appearance: Option<AppearanceConfig>,
}

/// 把 C 侧传入的 JSON 配置解析为会话快照。
///
/// 错误口径按顺序：UTF-8 非法 → `E_INVALID_UTF8`；超长 → `E_CONFIG_TOO_LARGE`；
/// JSON 语法错 → `E_INVALID_JSON`；schema / 字段值非法 → `E_INVALID_CONFIG`。
fn build_session(config_json: *const c_char) -> Result<Session, i32> {
    let text = if config_json.is_null() {
        String::new()
    } else {
        // SAFETY：调用方传入的指针在本次调用期间有效；按 CStr 读取 NUL 结尾串，
        // 先检查字节长度再做 UTF-8 转换。
        let cstr = unsafe { CStr::from_ptr(config_json) };
        let bytes = cstr.to_bytes();
        if bytes.len() > CONFIG_MAX_BYTES {
            return Err(ISLEDESK_E_CONFIG_TOO_LARGE);
        }
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => return Err(ISLEDESK_E_INVALID_UTF8),
        }
    };

    if text.is_empty() {
        // NULL / 空串 → 默认配置，不算错误。
        return Ok(default_session());
    }

    let config: AbiConfig = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(err) => {
            // 语法错归 E_INVALID_JSON；类型 / 结构不匹配归 E_INVALID_CONFIG。
            return Err(if err.is_syntax() {
                ISLEDESK_E_INVALID_JSON
            } else {
                ISLEDESK_E_INVALID_CONFIG
            });
        }
    };

    let dock = config.dock.as_ref();
    let appearance = config.appearance.as_ref();

    let enabled = dock.and_then(|d| d.enabled).unwrap_or(true);
    let material = parse_material(dock.and_then(|d| d.material.as_deref()))?;
    let edge = parse_edge(dock.and_then(|d| d.position.as_deref()))?;

    // 亮度口径：只有显式给了 `altitude_deg` 才按曲线算；没给就是“白天”，记 0。
    // 这样 `start("")`、`start("{}")`、`start("{\"dock\":{}}")` 三者在亮度上等价，
    // 不会出现“配置里只写了 dock，亮度却从 0 变成 500”的口径漂移。
    let luminance = match appearance.and_then(|a| a.altitude_deg) {
        Some(altitude) => {
            if !altitude.is_finite() || !(-90.0..=90.0).contains(&altitude) {
                return Err(ISLEDESK_E_INVALID_CONFIG);
            }
            // 亮度必须复用 isle-appearance 的纯逻辑映射，禁止在本 crate 内重写公式。
            ((isle_appearance::luminance_from_altitude(altitude) * 1000.0).round() as i64)
                .clamp(0, 1000)
        }
        None => 0,
    };

    Ok(Session {
        material,
        edge,
        visible: u32::from(enabled),
        luminance,
    })
}

/// 默认会话：liquid-glass / bottom / 显示 / 亮度 0（“没给外观信息就按白天算”）。
///
/// 契约 §7 测试 2 明确默认配置亮度为 0；仅在显式传入 `altitude_deg` 时才按
/// `isle-appearance` 的曲线计算千分比亮度。
fn default_session() -> Session {
    Session {
        material: 1,
        edge: 1,
        visible: 1,
        luminance: 0,
    }
}

/// 返回 ABI 契约版本号，编码为 `(major << 16) | (minor << 8) | patch`。
#[no_mangle]
pub extern "C" fn isledesk_version() -> u32 {
    guard(0, || ABI_VERSION)
}

/// 启动一次会话。
///
/// `config_json` 为 NULL 或空串时使用默认配置。成功返回不透明句柄（≥1）；
/// 失败返回 `0`，具体错误码通过 `isledesk_last_error()` 读取。
#[no_mangle]
pub extern "C" fn isledesk_start(config_json: *const c_char) -> u64 {
    guard(0, || {
        let session = match build_session(config_json) {
            Ok(s) => s,
            Err(code) => {
                set_last_error(code);
                return 0;
            }
        };

        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        let mut table = match SESSIONS.lock() {
            Ok(t) => t,
            Err(_) => {
                set_last_error(ISLEDESK_E_INTERNAL);
                return 0;
            }
        };
        table.insert(handle, Arc::new(session));
        set_last_error(ISLEDESK_OK);
        handle
    })
}

/// 查询会话状态。成功返回 `>= 0` 的值；失败返回负错误码。
///
/// 句柄检查先于 `what` 检查：`query(0, 999)` 返回 `E_INVALID_HANDLE`。
#[no_mangle]
pub extern "C" fn isledesk_query_state(handle: u64, what: u32) -> i64 {
    guard(ISLEDESK_E_PANIC as i64, || {
        if handle == 0 {
            return ISLEDESK_E_INVALID_HANDLE as i64;
        }

        // 锁内只做 Arc::clone，出锁后再读状态。
        let session = {
            let table = match SESSIONS.lock() {
                Ok(t) => t,
                Err(_) => return ISLEDESK_E_INTERNAL as i64,
            };
            match table.get(&handle) {
                Some(arc) => Arc::clone(arc),
                None => return ISLEDESK_E_INVALID_HANDLE as i64,
            }
        };

        match what {
            ISLEDESK_QUERY_LUMINANCE => session.luminance,
            ISLEDESK_QUERY_MATERIAL => session.material as i64,
            ISLEDESK_QUERY_DOCK_EDGE => session.edge as i64,
            ISLEDESK_QUERY_VISIBLE => session.visible as i64,
            _ => ISLEDESK_E_INVALID_QUERY as i64,
        }
    })
}

/// 关闭会话。第一次返回 `OK`；重复 shutdown 返回 `E_INVALID_HANDLE`；句柄号永不复用。
#[no_mangle]
pub extern "C" fn isledesk_shutdown(handle: u64) -> i32 {
    guard(ISLEDESK_E_PANIC, || {
        if handle == 0 {
            return ISLEDESK_E_INVALID_HANDLE;
        }
        let mut table = match SESSIONS.lock() {
            Ok(t) => t,
            Err(_) => return ISLEDESK_E_INTERNAL,
        };
        match table.remove(&handle) {
            Some(_) => ISLEDESK_OK,
            None => ISLEDESK_E_INVALID_HANDLE,
        }
    })
}

/// errno 风格辅助导出：返回当前线程上一次 `start` 失败的错误码；成功 start 后清零。
#[no_mangle]
pub extern "C" fn isledesk_last_error() -> i32 {
    guard(ISLEDESK_E_PANIC, || LAST_ERROR.with(|cell| cell.get()))
}

/// 内部测试钩子：仅在 `test-hooks` feature 下编译。
///
/// 故意 panic，验证同一个 `guard` 能把 panic 转成 `ISLEDESK_E_PANIC` 且进程存活。
#[cfg(feature = "test-hooks")]
#[no_mangle]
pub extern "C" fn isledesk_test_panic() -> i32 {
    guard(ISLEDESK_E_PANIC, || {
        panic!("test-hooks: 主动触发 panic 以验证 FFI 边界保护")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn default_config() -> CString {
        CString::new("").unwrap()
    }

    #[test]
    fn version_encode_decode() {
        assert_eq!(ABI_VERSION, 0x000100);
        assert_eq!(ABI_VERSION >> 16, 0);
        assert_eq!((ABI_VERSION >> 8) & 0xff, 1);
        assert_eq!(ABI_VERSION & 0xff, 0);
        assert_eq!(isledesk_version(), ABI_VERSION);
    }

    #[test]
    fn start_null_and_empty_use_defaults() {
        let h_null = isledesk_start(std::ptr::null());
        assert_ne!(h_null, 0);
        let h_empty = isledesk_start(default_config().as_ptr());
        assert_ne!(h_empty, 0);

        assert_eq!(isledesk_query_state(h_null, ISLEDESK_QUERY_MATERIAL), 1);
        assert_eq!(isledesk_query_state(h_null, ISLEDESK_QUERY_DOCK_EDGE), 1);
        assert_eq!(isledesk_query_state(h_null, ISLEDESK_QUERY_VISIBLE), 1);
        assert_eq!(isledesk_query_state(h_null, ISLEDESK_QUERY_LUMINANCE), 0);

        assert_eq!(isledesk_shutdown(h_null), ISLEDESK_OK);
        assert_eq!(isledesk_shutdown(h_empty), ISLEDESK_OK);
    }

    #[test]
    fn lifecycle_and_double_shutdown() {
        let h = isledesk_start(default_config().as_ptr());
        assert_ne!(h, 0);
        assert_eq!(isledesk_query_state(h, ISLEDESK_QUERY_VISIBLE), 1);
        assert_eq!(isledesk_shutdown(h), ISLEDESK_OK);
        // shutdown 后所有查询都返回 E_INVALID_HANDLE。
        assert_eq!(
            isledesk_query_state(h, ISLEDESK_QUERY_LUMINANCE),
            ISLEDESK_E_INVALID_HANDLE as i64
        );
        assert_eq!(
            isledesk_query_state(h, ISLEDESK_QUERY_MATERIAL),
            ISLEDESK_E_INVALID_HANDLE as i64
        );
        // 重复 shutdown 返回 E_INVALID_HANDLE。
        assert_eq!(isledesk_shutdown(h), ISLEDESK_E_INVALID_HANDLE);
    }

    #[test]
    fn invalid_json_then_success_resets_last_error() {
        let bad = CString::new("{bad").unwrap();
        let h = isledesk_start(bad.as_ptr());
        assert_eq!(h, 0);
        assert_eq!(isledesk_last_error(), ISLEDESK_E_INVALID_JSON);

        let ok = isledesk_start(default_config().as_ptr());
        assert_ne!(ok, 0);
        assert_eq!(isledesk_last_error(), ISLEDESK_OK);
        assert_eq!(isledesk_shutdown(ok), ISLEDESK_OK);
    }

    #[test]
    fn invalid_utf8_rejected() {
        let mut bytes = vec![0xffu8, 0xfe];
        bytes.push(0);
        let ptr = bytes.as_ptr() as *const c_char;
        assert_eq!(isledesk_start(ptr), 0);
        assert_eq!(isledesk_last_error(), ISLEDESK_E_INVALID_UTF8);
    }

    #[test]
    fn oversized_config_rejected() {
        let big = vec![b'a'; CONFIG_MAX_BYTES + 1];
        let c = CString::new(big).unwrap();
        assert_eq!(isledesk_start(c.as_ptr()), 0);
        assert_eq!(isledesk_last_error(), ISLEDESK_E_CONFIG_TOO_LARGE);
    }

    #[test]
    fn invalid_config_fields_rejected() {
        let cases = [
            r#"{"dock":{"material":"chrome"}}"#,
            r#"{"dock":{"position":"left"}}"#,
            r#"{"appearance":{"altitude_deg":91.0}}"#,
            r#"{"appearance":{"altitude_deg":-91.0}}"#,
            r#"{"appearance":{"altitude_deg":"noon"}}"#,
            r#"[1,2,3]"#,
        ];
        for text in cases {
            let c = CString::new(text).unwrap();
            assert_eq!(isledesk_start(c.as_ptr()), 0, "case: {text}");
            assert_eq!(
                isledesk_last_error(),
                ISLEDESK_E_INVALID_CONFIG,
                "case: {text}"
            );
        }
    }

    #[test]
    fn query_handle_and_what_check_order() {
        assert_eq!(
            isledesk_query_state(0, ISLEDESK_QUERY_LUMINANCE),
            ISLEDESK_E_INVALID_HANDLE as i64
        );
        let h = isledesk_start(default_config().as_ptr());
        assert_ne!(h, 0);
        assert_eq!(
            isledesk_query_state(h, 999),
            ISLEDESK_E_INVALID_QUERY as i64
        );
        assert_eq!(isledesk_shutdown(h), ISLEDESK_OK);
    }

    #[test]
    fn luminance_matches_appearance_curve() {
        let cases: [(&str, i64); 3] = [
            (r#"{"appearance":{"altitude_deg":-10.0}}"#, 1000),
            (r#"{"appearance":{"altitude_deg":10.0}}"#, 0),
            (r#"{"appearance":{"altitude_deg":0.0}}"#, 500),
        ];
        for (text, expected) in cases {
            let c = CString::new(text).unwrap();
            let h = isledesk_start(c.as_ptr());
            assert_ne!(h, 0);
            let got = isledesk_query_state(h, ISLEDESK_QUERY_LUMINANCE);
            assert!((got - expected).abs() <= 1, "text: {text} got: {got}");
            assert_eq!(isledesk_shutdown(h), ISLEDESK_OK);
        }
    }

    #[test]
    fn two_sessions_independent_and_handles_not_reused() {
        let h1 = isledesk_start(default_config().as_ptr());
        let h2 = isledesk_start(default_config().as_ptr());
        assert_ne!(h1, h2);

        let mat1 = isledesk_query_state(h1, ISLEDESK_QUERY_MATERIAL);
        let mat2 = isledesk_query_state(h2, ISLEDESK_QUERY_MATERIAL);
        assert_eq!(mat1, mat2);

        assert_eq!(isledesk_shutdown(h1), ISLEDESK_OK);
        // h1 关闭不影响 h2。
        assert_eq!(isledesk_query_state(h2, ISLEDESK_QUERY_VISIBLE), 1);
        assert_eq!(isledesk_shutdown(h2), ISLEDESK_OK);

        // 1000 次 start/shutdown 后句柄号不复用：新句柄始终大于历史最大值。
        let mut max = 0;
        for _ in 0..1000 {
            let h = isledesk_start(default_config().as_ptr());
            assert_ne!(h, 0);
            max = max.max(h);
            assert_eq!(isledesk_shutdown(h), ISLEDESK_OK);
        }
        let h_new = isledesk_start(default_config().as_ptr());
        assert!(h_new > max);
        assert_eq!(isledesk_shutdown(h_new), ISLEDESK_OK);
    }

    #[test]
    fn guard_converts_panic_to_error_code() {
        let code = guard(ISLEDESK_E_PANIC, || panic!("直接喂给 guard 的 panic"));
        assert_eq!(code, ISLEDESK_E_PANIC);
        assert_eq!(isledesk_last_error(), ISLEDESK_E_PANIC);
        // panic 被捕获后进程仍可用：再开一个会话应当成功。
        let h = isledesk_start(default_config().as_ptr());
        assert_ne!(h, 0);
        assert_eq!(isledesk_shutdown(h), ISLEDESK_OK);
    }

    #[cfg(feature = "test-hooks")]
    #[test]
    fn test_hook_panic_does_not_escape() {
        let code = isledesk_test_panic();
        assert_eq!(code, ISLEDESK_E_PANIC);
        // 进程存活，后续 start 仍可用。
        let h = isledesk_start(default_config().as_ptr());
        assert_ne!(h, 0);
        assert_eq!(isledesk_shutdown(h), ISLEDESK_OK);
    }
}
