//! IsleDesk C ABI 契约集成测试（契约口径见 `include/isledesk.h` 与 `src/lib.rs` 的 `pub const`）。
//!
//! 本文件从 FFI 边界外部调用 crate 导出的 `pub extern "C"` 函数，逐条钉死契约：
//!
//! 1. 版本解码：`isledesk_version()` = `0x000100`，解码 major/minor/patch = 0/1/0。
//! 2. `start(NULL)` 与 `start("")` 都成功，默认 material=1 / edge=1 / visible=1 / luminance=0。
//! 3. 正常生命周期：start → query 四项 → shutdown；shutdown 后 query 全 `E_INVALID_HANDLE`；
//!    重复 shutdown 返回 `E_INVALID_HANDLE`。
//! 4. `start("{bad")` → 0 且 `last_error()==E_INVALID_JSON`；随后一次成功 start 让 `last_error()` 归零。
//! 5. 非 UTF-8 字节 → `E_INVALID_UTF8`；>1 MiB 输入 → `E_CONFIG_TOO_LARGE`。
//! 6. 未知材质 / `position:"left"` / `altitude_deg: 91.0` → `E_INVALID_CONFIG`。
//! 7. `query(0, 1)` → `E_INVALID_HANDLE`；`query(有效, 999)` → `E_INVALID_QUERY`。
//! 8. 亮度：altitude `-10` → 1000；`+10` → 0；`0` → 500（±1 容差）。
//! 9. 两个会话句柄不同、互不影响；1000 次 start/shutdown 后无句柄复用。
//! 10. 并发：8 线程 × 200 轮 start/query/shutdown 不崩溃；1 线程持续 query 共享句柄 +
//!     1 线程 shutdown，结果只能是 `OK/正数` 或 `E_INVALID_HANDLE`。
//! 11. panic 不漏出 FFI 边界（`test-hooks` feature）：`isledesk_test_panic()` → `E_PANIC`，
//!     进程存活、后续 start 仍可用。
//!
//! 错误码 / 查询枚举常量直接复用 crate 导出的 `pub const`，不在本文件里硬编码数字含义。

use std::ffi::{c_char, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use isledesk::{
    ABI_VERSION, ISLEDESK_E_CONFIG_TOO_LARGE, ISLEDESK_E_INVALID_CONFIG, ISLEDESK_E_INVALID_HANDLE,
    ISLEDESK_E_INVALID_JSON, ISLEDESK_E_INVALID_QUERY, ISLEDESK_E_INVALID_UTF8, ISLEDESK_OK,
    ISLEDESK_QUERY_DOCK_EDGE, ISLEDESK_QUERY_LUMINANCE, ISLEDESK_QUERY_MATERIAL,
    ISLEDESK_QUERY_VISIBLE,
};

/// 查询失败返回 `i64` 形式的错误码；错误码常量本身是 `i32`，比较时统一转 `i64`。
const E_INVALID_HANDLE_I64: i64 = ISLEDESK_E_INVALID_HANDLE as i64;
const E_INVALID_QUERY_I64: i64 = ISLEDESK_E_INVALID_QUERY as i64;

extern "C" {
    fn isledesk_version() -> u32;
    fn isledesk_start(config_json: *const c_char) -> u64;
    fn isledesk_query_state(handle: u64, what: u32) -> i64;
    fn isledesk_shutdown(handle: u64) -> i32;
    fn isledesk_last_error() -> i32;
    /// 仅 `test-hooks` feature 下存在：故意 panic，验证 `catch_unwind` 把 panic 拦在 FFI 边界内。
    #[cfg(feature = "test-hooks")]
    fn isledesk_test_panic() -> i32;
}

/// 构造 NUL 结尾的 C 串。测试字面量不含内嵌 NUL，`expect` 只防构造失误，不掩盖业务断言。
fn cstr(text: &str) -> CString {
    CString::new(text).expect("测试用例串不含内嵌 NUL")
}

/// 契约 §7.1：版本号 = `(major << 16) | (minor << 8) | patch` = `0x000100`。
#[test]
fn version_decode_matches_contract() {
    let v = unsafe { isledesk_version() };

    assert_eq!(v, ABI_VERSION, "导出版本号应等于 crate 导出的 ABI_VERSION");
    assert_eq!(v, 0x000100, "ABI 契约版本必须是 0x000100");
    assert_eq!(v >> 16, 0, "major = 0");
    assert_eq!((v >> 8) & 0xff, 1, "minor = 1");
    assert_eq!(v & 0xff, 0, "patch = 0");
}

/// 契约 §7.2：`start(NULL)` 与 `start("")` 都走默认配置，不算错误。
///
/// 默认口径：material=1（liquid-glass）、edge=1（bottom）、visible=1、luminance=0
/// （材质/边/可见性枚举数值见头文件 `ISLEDESK_MATERIAL_*` / `ISLEDESK_EDGE_*`）。
#[test]
fn start_null_and_empty_fall_back_to_defaults() {
    let null_handle = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(null_handle, 0, "start(NULL) 必须返回非零句柄");

    let empty = cstr("");
    let empty_handle = unsafe { isledesk_start(empty.as_ptr()) };
    assert_ne!(empty_handle, 0, "start(\"\") 必须返回非零句柄");

    for handle in [null_handle, empty_handle] {
        let material = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_MATERIAL) };
        let edge = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_DOCK_EDGE) };
        let visible = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_VISIBLE) };
        let luminance = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_LUMINANCE) };

        assert_eq!(material, 1, "默认 material = liquid-glass(1)");
        assert_eq!(edge, 1, "默认 edge = bottom(1)");
        assert_eq!(visible, 1, "默认 visible = 1");
        assert_eq!(luminance, 0, "默认 luminance = 0");
    }

    assert_eq!(unsafe { isledesk_shutdown(null_handle) }, ISLEDESK_OK);
    assert_eq!(unsafe { isledesk_shutdown(empty_handle) }, ISLEDESK_OK);
}

/// 契约 §7.2 补充：`""`、`"{}"`、`{"dock":{}}` 三种等价写法必须解析出同一份默认会话。
///
/// 这条是给"亮度口径"兜底的：配置里只写了 `dock` 段、没写 `appearance`，亮度不能
/// 从默认的 0 漂成 500（altitude 0° 的曲线值），否则调用方会看到"改了个显示开关，
/// 亮度跟着变"的诡异行为。
#[test]
fn empty_config_forms_are_equivalent() {
    let forms = ["", "{}", r#"{"dock":{}}"#];
    for form in forms {
        let c = cstr(form);
        let handle = unsafe { isledesk_start(c.as_ptr()) };
        assert_ne!(handle, 0, "配置 {form:?} 必须启动成功");

        for (what, expected) in [
            (ISLEDESK_QUERY_MATERIAL, 1),
            (ISLEDESK_QUERY_DOCK_EDGE, 1),
            (ISLEDESK_QUERY_VISIBLE, 1),
            (ISLEDESK_QUERY_LUMINANCE, 0),
        ] {
            let got = unsafe { isledesk_query_state(handle, what) };
            assert_eq!(got, expected, "配置 {form:?} 的查询项 {what}");
        }

        assert_eq!(unsafe { isledesk_shutdown(handle) }, ISLEDESK_OK);
    }
}

/// 契约 §7.3：start → query 四项 → shutdown；shutdown 后 query 全 `E_INVALID_HANDLE`；
/// 重复 shutdown 也返回 `E_INVALID_HANDLE`。
#[test]
fn lifecycle_query_shutdown_and_handle_invalidation() {
    let handle = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(handle, 0);

    let what = [
        ISLEDESK_QUERY_LUMINANCE,
        ISLEDESK_QUERY_MATERIAL,
        ISLEDESK_QUERY_DOCK_EDGE,
        ISLEDESK_QUERY_VISIBLE,
    ];
    for w in what {
        let q = unsafe { isledesk_query_state(handle, w) };
        assert!(q >= 0, "新会话查询 {w} 必须成功，实际 {q}");
    }

    assert_eq!(unsafe { isledesk_shutdown(handle) }, ISLEDESK_OK);

    // shutdown 之后：句柄失效，四项查询全部返回 E_INVALID_HANDLE。
    for w in what {
        let q = unsafe { isledesk_query_state(handle, w) };
        assert_eq!(q, E_INVALID_HANDLE_I64, "shutdown 后查询 {w}");
    }

    // 幂等但不静默：第二次起 shutdown 返回 E_INVALID_HANDLE。
    assert_eq!(
        unsafe { isledesk_shutdown(handle) },
        ISLEDESK_E_INVALID_HANDLE
    );
}

/// 契约 §7.4：坏 JSON → start 返回 0 且 `last_error()==E_INVALID_JSON`；
/// 随后一次成功 start 必须把 `last_error()` 清零为 `OK`。
#[test]
fn invalid_json_start_fails_and_last_error_clears_on_success() {
    let bad = cstr("{bad");
    let handle = unsafe { isledesk_start(bad.as_ptr()) };
    assert_eq!(handle, 0, "语法错误的 JSON 必须返回 0");
    assert_eq!(unsafe { isledesk_last_error() }, ISLEDESK_E_INVALID_JSON);

    let ok = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(ok, 0, "成功 start 必须返回非零句柄");
    assert_eq!(
        unsafe { isledesk_last_error() },
        ISLEDESK_OK,
        "成功 start 后 last_error 应清零"
    );
    assert_eq!(unsafe { isledesk_shutdown(ok) }, ISLEDESK_OK);
}

/// 契约 §7.5：非 UTF-8 字节 → `E_INVALID_UTF8`；>1 MiB 输入 → `E_CONFIG_TOO_LARGE`。
///
/// 超长输入内容不是 JSON，但长度门禁必须先于 JSON 解析触发，因此期望 `E_CONFIG_TOO_LARGE`。
#[test]
fn non_utf8_and_oversize_inputs_rejected() {
    // 非 UTF-8：字节 [0xff, 0xfe]，无内嵌 NUL，CString 可直接包装。
    let non_utf8 = CString::new(vec![0xffu8, 0xfe]).expect("字节序列不含 NUL");
    let handle = unsafe { isledesk_start(non_utf8.as_ptr()) };
    assert_eq!(handle, 0);
    assert_eq!(unsafe { isledesk_last_error() }, ISLEDESK_E_INVALID_UTF8);

    // > 1 MiB：1024*1024+1 = 1048577 字节，超过 1048576 上限。
    let large = cstr(&"a".repeat(1024 * 1024 + 1));
    let handle = unsafe { isledesk_start(large.as_ptr()) };
    assert_eq!(handle, 0);
    assert_eq!(
        unsafe { isledesk_last_error() },
        ISLEDESK_E_CONFIG_TOO_LARGE
    );
}

/// 契约 §7.6：JSON 合法但字段值非法 → `E_INVALID_CONFIG`。
///
/// - 未知材质名 `"chrome"`；
/// - 不支持的停靠边 `position:"left"`（v0.1.0 只实现 bottom）；
/// - `altitude_deg: 91.0` 越出 `[-90.0, 90.0]`。
#[test]
fn invalid_config_values_rejected() {
    let cases = [
        r#"{"dock":{"material":"chrome"}}"#,
        r#"{"dock":{"position":"left"}}"#,
        r#"{"appearance":{"altitude_deg":91.0}}"#,
    ];
    for json in cases {
        let c = cstr(json);
        let handle = unsafe { isledesk_start(c.as_ptr()) };
        assert_eq!(handle, 0, "配置 {json} 必须被拒绝");
        assert_eq!(
            unsafe { isledesk_last_error() },
            ISLEDESK_E_INVALID_CONFIG,
            "配置 {json}"
        );
    }
}

/// 契约 §7.7：句柄检查先于 `what` 检查。
///
/// - `query(0, 1)` → `E_INVALID_HANDLE`；
/// - `query(有效, 999)` → `E_INVALID_QUERY`。
#[test]
fn invalid_handle_and_unknown_query_distinguished() {
    let bad_handle = unsafe { isledesk_query_state(0, ISLEDESK_QUERY_LUMINANCE) };
    assert_eq!(bad_handle, E_INVALID_HANDLE_I64);

    let handle = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(handle, 0);
    let unknown_query = unsafe { isledesk_query_state(handle, 999) };
    assert_eq!(unknown_query, E_INVALID_QUERY_I64);

    assert_eq!(unsafe { isledesk_shutdown(handle) }, ISLEDESK_OK);
}

/// 契约 §7.8：亮度映射复用 `isle-appearance::luminance_from_altitude`。
///
/// - altitude `-10`（≤ -6°）→ 1000（最亮/夜）；
/// - altitude `+10`（≥ +6°）→ 0；
/// - altitude `0` → 500（±1 容差）。
#[test]
fn luminance_follows_altitude_curve() {
    let cases: [(&str, i64); 3] = [
        (r#"{"appearance":{"altitude_deg":-10.0}}"#, 1000),
        (r#"{"appearance":{"altitude_deg":10.0}}"#, 0),
        (r#"{"appearance":{"altitude_deg":0.0}}"#, 500),
    ];
    for (json, expected) in cases {
        let c = cstr(json);
        let handle = unsafe { isledesk_start(c.as_ptr()) };
        assert_ne!(handle, 0, "配置 {json} 必须启动成功");

        let luminance = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_LUMINANCE) };
        if expected == 500 {
            assert!(
                (luminance - expected).abs() <= 1,
                "altitude 0 亮度：{luminance} 期望 {expected}（±1）"
            );
        } else {
            assert_eq!(luminance, expected, "配置 {json} 的亮度");
        }

        assert_eq!(unsafe { isledesk_shutdown(handle) }, ISLEDESK_OK);
    }
}

/// 契约 §7.9：两个会话句柄不同、互不影响；1000 次 start/shutdown 后无句柄复用。
#[test]
fn two_sessions_independent_and_handles_not_reused() {
    let first = unsafe { isledesk_start(std::ptr::null()) };
    let second = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(first, 0);
    assert_ne!(second, 0);
    assert_ne!(first, second, "并存的两个会话必须拿到不同句柄");

    // 两个会话互不影响：关闭 first 之后 second 仍可查询。
    assert!(unsafe { isledesk_query_state(first, ISLEDESK_QUERY_VISIBLE) } >= 0);
    assert!(unsafe { isledesk_query_state(second, ISLEDESK_QUERY_VISIBLE) } >= 0);
    assert_eq!(unsafe { isledesk_shutdown(first) }, ISLEDESK_OK);
    assert!(
        unsafe { isledesk_query_state(second, ISLEDESK_QUERY_VISIBLE) } >= 0,
        "first 关闭不得影响 second"
    );
    assert_eq!(unsafe { isledesk_shutdown(second) }, ISLEDESK_OK);

    // 1000 轮 start/shutdown：句柄号只增不复用，历史号集合里不能再出现。
    let mut seen = std::collections::HashSet::new();
    let mut previous = 0u64;
    for _ in 0..1000 {
        let handle = unsafe { isledesk_start(std::ptr::null()) };
        assert_ne!(handle, 0, "每轮 start 必须返回非零句柄");
        assert!(
            !seen.contains(&handle),
            "句柄 {handle} 在 shutdown 后被复用"
        );
        seen.insert(handle);
        assert!(handle > previous, "句柄号必须单调递增");
        previous = handle;
        assert_eq!(unsafe { isledesk_shutdown(handle) }, ISLEDESK_OK);
    }
}

/// 契约 §7.10：并发竞争。
///
/// - 8 线程 × 200 轮 start/query/shutdown，不崩溃；查询结果只能是 `OK/正数` 或 `E_INVALID_HANDLE`。
/// - 1 线程持续 query 共享句柄 + 1 线程 shutdown：读到的要么是完整会话，要么是
///   `E_INVALID_HANDLE`，不允许半初始化状态或崩溃。
#[test]
fn concurrent_sessions_and_query_shutdown_race() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 200;

    let barrier = Arc::new(Barrier::new(THREADS));
    let mut workers = Vec::new();
    for _ in 0..THREADS {
        let barrier = Arc::clone(&barrier);
        workers.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..ROUNDS {
                let handle = unsafe { isledesk_start(std::ptr::null()) };
                if handle == 0 {
                    continue;
                }
                let q = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_VISIBLE) };
                assert!(
                    q >= 0 || q == E_INVALID_HANDLE_I64,
                    "并发查询结果只能是 OK/正数 或 E_INVALID_HANDLE，实际 {q}"
                );
                let _ = unsafe { isledesk_shutdown(handle) };
            }
        }));
    }
    for worker in workers {
        worker.join().expect("并发 worker 线程 panic 了");
    }

    // 共享句柄竞争：reader 持续查询，closer 关闭一次；结果只允许成功值或 E_INVALID_HANDLE。
    let shared = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(shared, 0);

    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = Arc::clone(&stop);
    let reader = thread::spawn(move || {
        let mut bad = Vec::new();
        while !reader_stop.load(Ordering::Relaxed) {
            let q = unsafe { isledesk_query_state(shared, ISLEDESK_QUERY_LUMINANCE) };
            if !(q >= 0 || q == E_INVALID_HANDLE_I64) {
                bad.push(q);
            }
        }
        bad
    });

    // 短暂等待 reader 进入循环后再关闭，保证 query 与 shutdown 真正竞争。
    thread::sleep(std::time::Duration::from_millis(5));
    let close = unsafe { isledesk_shutdown(shared) };
    assert!(
        close == ISLEDESK_OK || close == ISLEDESK_E_INVALID_HANDLE,
        "shutdown 返回 {close}"
    );
    stop.store(true, Ordering::Relaxed);

    let bad = reader.join().expect("reader 线程 panic 了");
    assert!(
        bad.is_empty(),
        "reader 读到了非 OK/正数、非 E_INVALID_HANDLE 的结果：{bad:?}"
    );
}

/// 契约 §7.11：panic 不漏出 FFI 边界。
///
/// 仅在 `test-hooks` feature 下编译运行：调用 `isledesk_test_panic()` → 返回 `E_PANIC`，
/// `last_error()==E_PANIC`；随后再 start 一次证明进程仍然健康、可继续服务。
#[cfg(feature = "test-hooks")]
#[test]
fn panic_is_caught_at_ffi_boundary() {
    use isledesk::ISLEDESK_E_PANIC;

    let code = unsafe { isledesk_test_panic() };
    assert_eq!(
        code, ISLEDESK_E_PANIC,
        "被捕获的 panic 必须转成 E_PANIC(-8)"
    );
    assert_eq!(unsafe { isledesk_last_error() }, ISLEDESK_E_PANIC);

    // 进程仍健康：fresh 会话能启动并回答查询。
    let handle = unsafe { isledesk_start(std::ptr::null()) };
    assert_ne!(handle, 0, "panic 被捕获后后续 start 仍必须可用");
    let visible = unsafe { isledesk_query_state(handle, ISLEDESK_QUERY_VISIBLE) };
    assert!(visible >= 0);
    assert_eq!(unsafe { isledesk_shutdown(handle) }, ISLEDESK_OK);
}
