//! 太阳位置计算（NOAA 简化算法）。
//!
//! 输入：纬度、经度（东经正）、UTC 时刻。
//! 输出：高度角 `h`（度）、方位角（度，正北为 0，顺时针）、赤纬、时差。
//!
//! 精度对标：与 NOAA Solar Calculator / 独立实现对照，误差 ≤ 0.5°（见
//! `tests/solar_fixture.rs` + `tests/fixtures/solar.csv`）。

/// 太阳位置结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolarPosition {
    /// 高度角，度。地平线以下为负。
    pub altitude_deg: f64,
    /// 方位角，度，正北 0°、正东 90°、正南 180°、正西 270°。
    pub azimuth_deg: f64,
    /// 赤纬，度。
    pub declination_deg: f64,
    /// 时差（equation of time），分钟。
    pub equation_of_time_min: f64,
}

const DEG: f64 = std::f64::consts::PI / 180.0;

fn sin_d(x: f64) -> f64 {
    (x * DEG).sin()
}

fn cos_d(x: f64) -> f64 {
    (x * DEG).cos()
}

fn tan_d(x: f64) -> f64 {
    (x * DEG).tan()
}

fn asin_d(x: f64) -> f64 {
    x.clamp(-1.0, 1.0).asin() / DEG
}

fn acos_d(x: f64) -> f64 {
    x.clamp(-1.0, 1.0).acos() / DEG
}

/// 把角度归一化到 [0, 360)。
pub fn norm360(deg: f64) -> f64 {
    let mut v = deg % 360.0;
    if v < 0.0 {
        v += 360.0;
    }
    v
}

/// Unix 秒 → 儒略日（Julian Day）。
pub fn julian_day(unix_seconds: i64, sub_second: f64) -> f64 {
    (unix_seconds as f64 + sub_second) / 86400.0 + 2_440_587.5
}

/// UTC 当日已过的分钟数（0.0..1440.0）。
fn utc_minutes_of_day(unix_seconds: i64) -> f64 {
    let secs = unix_seconds.rem_euclid(86_400) as f64;
    secs / 60.0
}

/// 计算给定经纬度与 UTC 时刻的太阳位置。
///
/// `lat_deg` ∈ [-90, 90]，`lon_deg` ∈ [-180, 180]（东经为正）。
pub fn solar_position(lat_deg: f64, lon_deg: f64, unix_seconds: i64) -> SolarPosition {
    let jd = julian_day(unix_seconds, 0.0);
    solar_position_jd(lat_deg, lon_deg, jd, utc_minutes_of_day(unix_seconds))
}

/// 同上，但直接给儒略日与 UTC 当日分钟数（测试与复用用）。
pub fn solar_position_jd(lat_deg: f64, lon_deg: f64, jd: f64, utc_minutes: f64) -> SolarPosition {
    let t = (jd - 2451545.0) / 36525.0;

    // 几何平黄经
    let l0 = norm360(280.46646 + t * (36000.76983 + t * 0.0003032));
    // 平近点角
    let m = 357.52911 + t * (35999.05029 - 0.0001537 * t);
    // 地球轨道偏心率
    let e = 0.016_708_634 - t * (0.000_042_037 + 0.000_000_126_7 * t);

    // 中心差
    let c = sin_d(m) * (1.914602 - t * (0.004817 + 0.000014 * t))
        + sin_d(2.0 * m) * (0.019993 - 0.000101 * t)
        + sin_d(3.0 * m) * 0.000289;

    let true_long = l0 + c;
    let omega = 125.04 - 1934.136 * t;
    // 视黄经
    let lambda = true_long - 0.00569 - 0.00478 * sin_d(omega);

    // 平黄赤交角
    let obliq0 =
        23.0 + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let obliq = obliq0 + 0.00256 * cos_d(omega);

    let declination_deg = asin_d(sin_d(obliq) * sin_d(lambda));

    // 时差（分钟）
    let y = tan_d(obliq / 2.0).powi(2);
    let equation_of_time_min = 4.0
        * (y * sin_d(2.0 * l0) - 2.0 * e * sin_d(m) + 4.0 * e * y * sin_d(m) * cos_d(2.0 * l0)
            - 0.5 * y * y * sin_d(4.0 * l0)
            - 1.25 * e * e * sin_d(2.0 * m))
        / DEG;

    // 真太阳时（分钟）→ 时角（度，正午为 0，上午为负）
    let mut true_solar_min = (utc_minutes + equation_of_time_min + 4.0 * lon_deg) % 1440.0;
    if true_solar_min < 0.0 {
        true_solar_min += 1440.0;
    }
    let hour_angle = true_solar_min / 4.0 - 180.0;

    let cos_zenith = sin_d(lat_deg) * sin_d(declination_deg)
        + cos_d(lat_deg) * cos_d(declination_deg) * cos_d(hour_angle);
    let zenith = acos_d(cos_zenith);
    let altitude_deg = 90.0 - zenith;

    // 方位角（NOAA 表公式）
    let denom = cos_d(lat_deg) * sin_d(zenith);
    let azimuth_deg = if denom.abs() < 1e-12 {
        // 极点或天顶退化为无定义，按正午/午夜方向给值
        if lat_deg >= 0.0 {
            180.0
        } else {
            0.0
        }
    } else {
        let ratio = (sin_d(lat_deg) * cos_d(zenith) - sin_d(declination_deg)) / denom;
        let base = acos_d(ratio);
        if hour_angle > 0.0 {
            norm360(base + 180.0)
        } else {
            norm360(540.0 - base)
        }
    };

    SolarPosition {
        altitude_deg,
        azimuth_deg,
        declination_deg,
        equation_of_time_min,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm360_wraps() {
        assert!((norm360(-10.0) - 350.0).abs() < 1e-9);
        assert!((norm360(370.0) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn julian_day_epoch_anchor() {
        // 2000-01-01T12:00:00Z == JD 2451545.0
        let unix = 946_728_000; // 2000-01-01T12:00:00Z
        assert!((julian_day(unix, 0.0) - 2451545.0).abs() < 1e-6);
    }

    #[test]
    fn declination_extremes() {
        // 夏至 ≈ +23.44°，冬至 ≈ -23.44°
        let summer = solar_position_jd(0.0, 0.0, julian_day(1_782_014_400, 0.0), 720.0);
        assert!(
            (summer.declination_deg - 23.44).abs() < 0.3,
            "decl={}",
            summer.declination_deg
        );
        let winter = solar_position_jd(0.0, 0.0, julian_day(1_797_854_400, 0.0), 720.0);
        assert!(
            (winter.declination_deg + 23.44).abs() < 0.3,
            "decl={}",
            winter.declination_deg
        );
    }

    #[test]
    fn equator_equinox_noon_is_overhead() {
        // 2026-03-20T12:00:00Z，赤道本初子午线，太阳接近天顶
        let pos = solar_position(0.0, 0.0, 1_774_008_000);
        assert!(pos.altitude_deg > 88.0, "altitude={}", pos.altitude_deg);
    }

    #[test]
    fn beijing_summer_solstice_noon_altitude() {
        // 北京 39.9N 116.4E，2026-06-21 真太阳时正午（≈04:15Z）
        let pos = solar_position(39.9, 116.4, 1_782_014_400 + 15 * 60);
        let expected = 90.0 - (39.9 - pos.declination_deg);
        assert!(
            (pos.altitude_deg - expected).abs() < 0.6,
            "altitude={} expected≈{}",
            pos.altitude_deg,
            expected
        );
        // 正午前后太阳在南侧
        assert!(
            (pos.azimuth_deg - 180.0).abs() < 4.0,
            "azimuth={}",
            pos.azimuth_deg
        );
    }

    #[test]
    fn night_is_below_horizon() {
        // 北京 2026-12-21T16:00:00Z = 次日 00:00 CST
        let pos = solar_position(39.9, 116.4, 1_797_868_800);
        assert!(pos.altitude_deg < -20.0, "altitude={}", pos.altitude_deg);
    }

    #[test]
    fn morning_afternoon_symmetry() {
        // 同一天，正午前后 2 小时高度角应接近对称
        // 北京 2026-06-21 真太阳时正午约 04:15Z（时差 + 经度修正后）
        let noon = 1_782_014_400i64 + 15 * 60;
        let before = solar_position(39.9, 116.4, noon - 7200);
        let after = solar_position(39.9, 116.4, noon + 7200);
        assert!(
            (before.altitude_deg - after.altitude_deg).abs() < 0.6,
            "before={} after={}",
            before.altitude_deg,
            after.altitude_deg
        );
    }

    #[test]
    fn azimuth_afternoon_is_west() {
        let noon = 1_782_014_400i64;
        let afternoon = solar_position(39.9, 116.4, noon + 10_800);
        assert!(
            afternoon.azimuth_deg > 180.0 && afternoon.azimuth_deg < 300.0,
            "azimuth={}",
            afternoon.azimuth_deg
        );
    }

    #[test]
    fn equation_of_time_range() {
        // 时差全年在 ±17 分钟内
        let mut t = 1_767_225_600i64; // 2026-01-01
        for _ in 0..365 {
            let pos = solar_position(0.0, 0.0, t);
            assert!(
                pos.equation_of_time_min.abs() < 17.0,
                "eot={} at {}",
                pos.equation_of_time_min,
                t
            );
            t += 86_400;
        }
    }
}
