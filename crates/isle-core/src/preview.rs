//! 预览 / 诊断用的纯函数：当前亮度、下一次切换时刻。
//!
//! `--diagnose` 用它回答"下次什么时候变"，测试也用它锁住行为。

use isle_appearance::{luminance_from_altitude, solar_position, MinOfDay, ScheduleMode, Theme};

use crate::config::{Config, ScheduleKind};

/// 一次即将发生的主题切换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitchPoint {
    pub at_unix: i64,
    pub to: Theme,
}

/// 当前时刻的亮度快照。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LuminanceSnapshot {
    pub luminance: f64,
    pub altitude_deg: Option<f64>,
    pub azimuth_deg: Option<f64>,
}

/// 本地时区偏移（分钟，东为正）把 unix 秒换算成"本地当日分钟数"。
pub fn local_minute_of_day(at_unix: i64, local_offset_min: i32) -> MinOfDay {
    let local = at_unix + i64::from(local_offset_min) * 60;
    let secs = local.rem_euclid(86_400);
    MinOfDay::new((secs / 60) as u32)
}

/// 计算给定时刻的亮度。太阳模式缺经纬度时返回 `None`。
pub fn luminance_at(
    cfg: &Config,
    at_unix: i64,
    local_offset_min: i32,
) -> Option<LuminanceSnapshot> {
    match effective_mode(cfg) {
        ScheduleKind::Solar => {
            if !cfg.appearance.has_location() {
                return None;
            }
            let pos = solar_position(cfg.appearance.lat, cfg.appearance.lon, at_unix);
            Some(LuminanceSnapshot {
                luminance: luminance_from_altitude(pos.altitude_deg),
                altitude_deg: Some(pos.altitude_deg),
                azimuth_deg: Some(pos.azimuth_deg),
            })
        }
        ScheduleKind::Fixed => {
            let now = local_minute_of_day(at_unix, local_offset_min);
            let l = ScheduleMode::fixed_luminance(
                now,
                cfg.schedule.light_at_parsed(),
                cfg.schedule.dark_at_parsed(),
            );
            Some(LuminanceSnapshot {
                luminance: l,
                altitude_deg: None,
                azimuth_deg: None,
            })
        }
    }
}

/// 实际生效的模式：太阳模式但没经纬度时回退到固定时刻。
pub fn effective_mode(cfg: &Config) -> ScheduleKind {
    match cfg.schedule.mode {
        ScheduleKind::Solar if cfg.appearance.has_location() => ScheduleKind::Solar,
        ScheduleKind::Solar => ScheduleKind::Fixed,
        other => other,
    }
}

/// 当前亮度对应的主题。
pub fn theme_for_luminance(luminance: f64, threshold: f64) -> Theme {
    if luminance >= threshold {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// 计算下一次自动切换的时刻（不考虑暂停与去抖）。
///
/// - 固定时刻模式：直接给出下一个窗口边界。
/// - 太阳模式：按分钟扫描最多 48 小时，找阈值穿越点。
pub fn next_switch(cfg: &Config, at_unix: i64, local_offset_min: i32) -> Option<SwitchPoint> {
    let current = theme_for_luminance(
        luminance_at(cfg, at_unix, local_offset_min)?.luminance,
        cfg.schedule.threshold,
    );

    match effective_mode(cfg) {
        ScheduleKind::Fixed => {
            let light = cfg.schedule.light_at_parsed();
            let dark = cfg.schedule.dark_at_parsed();
            let now = local_minute_of_day(at_unix, local_offset_min);
            let target = if now.in_window(light, dark) {
                dark
            } else {
                light
            };
            let at = next_boundary_unix(at_unix, local_offset_min, target);
            Some(SwitchPoint {
                at_unix: at,
                to: current.toggled(),
            })
        }
        ScheduleKind::Solar => {
            let threshold = cfg.schedule.threshold;
            // 先按分钟粗扫，命中后再向前回退 60 s 取更近的界
            let step = 60i64;
            let mut t = at_unix;
            for _ in 0..(48 * 60) {
                t += step;
                let snap = luminance_at(cfg, t, local_offset_min)?;
                let theme = theme_for_luminance(snap.luminance, threshold);
                if theme != current {
                    return Some(SwitchPoint {
                        at_unix: t,
                        to: theme,
                    });
                }
            }
            None
        }
    }
}

fn next_boundary_unix(at_unix: i64, offset_min: i32, target: MinOfDay) -> i64 {
    let offset_secs = i64::from(offset_min) * 60;
    let local = at_unix + offset_secs;
    let day_start = local - local.rem_euclid(86_400);
    let mut boundary = day_start + i64::from(target.minutes()) * 60;
    if boundary <= local {
        boundary += 86_400;
    }
    boundary - offset_secs
}

/// 把 unix 秒格式化成 `YYYY-MM-DD HH:MM`（本地时间），给 `--diagnose` 用。
pub fn format_local(at_unix: i64, offset_min: i32) -> String {
    let local = at_unix + i64::from(offset_min) * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// Howard Hinnant 的 days → (y, m, d) 算法。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ScheduleKind};

    fn fixed_cfg(light: &str, dark: &str) -> Config {
        let mut cfg = Config::default();
        cfg.schedule.mode = ScheduleKind::Fixed;
        cfg.schedule.light_at = light.to_string();
        cfg.schedule.dark_at = dark.to_string();
        cfg
    }

    #[test]
    fn local_minutes_wrap() {
        // 2026-01-01T00:00:00Z，UTC+8 → 08:00
        assert_eq!(local_minute_of_day(1_767_225_600, 480).minutes(), 480);
        // 同刻 UTC → 00:00
        assert_eq!(local_minute_of_day(1_767_225_600, 0).minutes(), 0);
    }

    #[test]
    fn fixed_mode_luminance_and_switch() {
        let cfg = fixed_cfg("07:00", "19:00");
        // 本地 12:00
        let noon = 1_767_225_600 + 12 * 3600;
        let snap = luminance_at(&cfg, noon, 0).unwrap();
        assert_eq!(snap.luminance, 0.0);
        let next = next_switch(&cfg, noon, 0).unwrap();
        assert_eq!(next.to, Theme::Dark);
        assert_eq!(format_local(next.at_unix, 0), "2026-01-01 19:00");
    }

    #[test]
    fn fixed_mode_rolls_to_next_morning() {
        let cfg = fixed_cfg("07:00", "19:00");
        let evening = 1_767_225_600 + 21 * 3600; // 21:00
        let next = next_switch(&cfg, evening, 0).unwrap();
        assert_eq!(next.to, Theme::Light);
        assert_eq!(format_local(next.at_unix, 0), "2026-01-02 07:00");
    }

    #[test]
    fn fixed_mode_with_offset() {
        let cfg = fixed_cfg("07:00", "19:00");
        // UTC 04:00 + 480min = 12:00 本地
        let t = 1_767_225_600 + 4 * 3600;
        let next = next_switch(&cfg, t, 480).unwrap();
        assert_eq!(format_local(next.at_unix, 480), "2026-01-01 19:00");
    }

    #[test]
    fn solar_mode_without_location_falls_back_to_fixed() {
        let mut cfg = Config::default();
        cfg.schedule.mode = ScheduleKind::Solar;
        // 没有经纬度 → 生效模式回退固定时刻，仍然能算亮度
        assert_eq!(effective_mode(&cfg), ScheduleKind::Fixed);
        let snap = luminance_at(&cfg, 1_767_225_600, 0).expect("回退后应可计算");
        assert_eq!(snap.luminance, 1.0, "UTC 00:00 不在 07:00-19:00 窗口内");
        assert!(snap.altitude_deg.is_none());
    }

    #[test]
    fn default_mode_is_fixed() {
        let cfg = Config::default();
        assert_eq!(cfg.schedule.mode, ScheduleKind::Fixed);
        assert_eq!(effective_mode(&cfg), ScheduleKind::Fixed);
    }

    #[test]
    fn solar_mode_finds_dusk_crossing() {
        let mut cfg = Config::default();
        cfg.schedule.mode = ScheduleKind::Solar;
        cfg.appearance.lat = 39.9;
        cfg.appearance.lon = 116.4;
        assert_eq!(effective_mode(&cfg), ScheduleKind::Solar);

        // 2026-06-21 12:00 CST = 04:00Z，白天
        let noon = 1_782_014_400;
        let next = next_switch(&cfg, noon, 480).unwrap();
        assert_eq!(next.to, Theme::Dark);
        let hour = (next.at_unix - 1_782_014_400) as f64 / 3600.0;
        assert!(
            (7.0..10.0).contains(&hour),
            "日落应落在中午后 7–10 小时，实际 {hour:.2}h"
        );
    }

    #[test]
    fn solar_mode_finds_dawn_crossing() {
        let mut cfg = Config::default();
        cfg.schedule.mode = ScheduleKind::Solar;
        cfg.appearance.lat = 39.9;
        cfg.appearance.lon = 116.4;
        // 2026-06-21 23:00 CST = 15:00Z
        let night = 1_782_014_400 + 11 * 3600;
        let next = next_switch(&cfg, night, 480).unwrap();
        assert_eq!(next.to, Theme::Light);
        let hour = (next.at_unix - night) as f64 / 3600.0;
        assert!(
            (5.0..9.0).contains(&hour),
            "日出应落在 5–9 小时后，实际 {hour:.2}h"
        );
    }

    #[test]
    fn format_local_known_date() {
        assert_eq!(format_local(1_767_225_600, 0), "2026-01-01 00:00");
        assert_eq!(format_local(1_767_225_600, 480), "2026-01-01 08:00");
        // 闰年 2 月 29 日
        assert_eq!(format_local(1_709_164_800, 0), "2024-02-29 00:00");
    }
}
