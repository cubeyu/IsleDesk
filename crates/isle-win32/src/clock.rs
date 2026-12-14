//! 时钟：unix 秒 + 本地时区偏移。

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::SystemInformation::GetSystemTime;

/// 当前 unix 秒。
pub fn now_unix() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(_) => 0,
    }
}

/// 本地时区相对 UTC 的偏移（分钟，东为正）。
///
/// 用 `GetLocalTime` 与 `GetSystemTime` 的差值推算，避免依赖 TZ 数据库。
pub fn local_offset_minutes() -> i32 {
    unsafe {
        let mut local: SYSTEMTIME = std::mem::zeroed();
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut local);
        GetSystemTime(&mut utc);

        let local_min = i32::from(local.wHour) * 60 + i32::from(local.wMinute);
        let utc_min = i32::from(utc.wHour) * 60 + i32::from(utc.wMinute);
        let mut diff = local_min - utc_min;
        if diff > 720 {
            diff -= 1440;
        } else if diff < -720 {
            diff += 1440;
        }
        // 跨日修正：本地日期与 UTC 日期不同时，差值需补齐一天
        let day_diff = i32::from(local.wDay) - i32::from(utc.wDay);
        if day_diff > 1 {
            diff += 1440;
        } else if day_diff < -1 {
            diff -= 1440;
        }
        diff
    }
}

/// 本地当日分钟数（0..1439）。
pub fn local_minutes_of_day() -> u32 {
    unsafe {
        let mut local: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut local);
        u32::from(local.wHour) * 60 + u32::from(local.wMinute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_unix_is_recent() {
        // 2026-01-01 之后
        assert!(now_unix() > 1_767_225_600);
    }

    #[test]
    fn offset_is_plausible() {
        let off = local_offset_minutes();
        assert!((-720..=840).contains(&off), "偏移异常：{off}");
    }
}
