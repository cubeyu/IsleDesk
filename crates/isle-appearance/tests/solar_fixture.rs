//! 太阳位置夹具交叉验证（PSA / Blanco-Muriel 2001 外部对照）。
//!
//! # 目的
//!
//! `src/solar.rs` 用 NOAA 简化算法；本测试不做"自己跟自己对"，而是用一套**独立
//! 实现**——PSA（Plataforma Solar de Almería，Blanco-Muriel et al. 2001,
//! "Computing the solar vector"）——重新计算同一批时刻的太阳位置，夹具由
//! `tools/gen_solar_fixtures.py` 生成 `tests/fixtures/solar.csv`，测试运行时读取该文件；
//! 夹具不入库（约 100 KB），缺文件时本组测试跳过，由 CI 先跑生成器再校验。
//!
//! 容差口径对齐开发文档 §4.2.2（与 NOAA 对照表角度误差 ≤ 0.5°）：
//! - 高度角：`|Δaltitude| ≤ 0.5°`，全量 2240 行逐行校验。
//! - 方位角：仅在高度角 ∈ (5°, 85°) 时校验 `|Δazimuth| ≤ 1.5°`；接近天顶或
//!   地平线时方位角本身不稳定，跳过。
//!
//! # 实测最大偏差（对本仓库 `src/solar.rs` 跑全量 2240 行夹具统计）
//!
//! 数值来自 `cargo test --offline -p isle-appearance --test solar_fixture -- --nocapture`
//! 的 `max_alt` / `max_az` 输出（稳定高度带 5°–85° 内共校验 984 行方位角）：
//!
//! - 高度角最大偏差：**0.0100°**（最差行：2026-09-23 06:00Z，lat 23.44，lon 0，
//!   PSA 1.698° vs 实现 1.688°），阈值 0.5°。
//! - 方位角最大偏差：**0.0316°**（最差行：2026-04-10 12:00Z，lat 0，lon 0，
//!   PSA 2.307° vs 实现 2.276°，高度角 81.94°），阈值 1.5°。
//!
//! 解析不引入 csv 第三方依赖，手写 split。

use isle_appearance::solar_position;

/// 夹具路径：`<repo>/tests/fixtures/solar.csv`（由 `tools/gen_solar_fixtures.py` 生成）。
const FIXTURE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/solar.csv"
);

/// 夹具行数：7 纬度 × 4 经度 × 10 日期 × 8 时刻 = 2240。
const EXPECTED_ROWS: usize = 2240;

/// 2026-03-20T12:00:00Z（春分，赤道本初子午线正午行）。
const MAR_EQUINOX_NOON: i64 = 1_774_008_000;
/// 2026-09-23T12:00:00Z（秋分，赤道本初子午线正午行）。
const SEP_EQUINOX_NOON: i64 = 1_790_164_800;
/// 2026-12-21T00:00:00Z（冬至当日起，含端点）。
const WINTER_SOLSTICE_START: i64 = 1_797_811_200;
/// 2026-12-22T00:00:00Z（冬至当日止，不含端点）。
const WINTER_SOLSTICE_END: i64 = 1_797_897_600;

struct Row {
    lat: f64,
    lon: f64,
    unix: i64,
    alt_fixture: f64,
    az_fixture: f64,
}

/// 读取夹具文本。夹具不入库（2240 行、约 130 KB），由
/// `python3 tools/gen_solar_fixtures.py` 确定性重生成；缺文件时本组测试直接跳过，
/// 只在 stderr 提示一行，保证干净 clone 上 `cargo test` 不会红。
fn load_fixture() -> Option<String> {
    match std::fs::read_to_string(FIXTURE_PATH) {
        Ok(text) => Some(text),
        Err(err) => {
            eprintln!(
                "skip solar fixture: 读取 {FIXTURE_PATH} 失败（{err}）；先运行 python3 tools/gen_solar_fixtures.py"
            );
            None
        }
    }
}

/// 手写解析 CSV：跳过表头与空行，每行 5 列。
fn parse_fixture() -> Option<Vec<Row>> {
    let fixture = load_fixture()?;
    let mut rows = Vec::with_capacity(EXPECTED_ROWS);
    for (idx, line) in fixture.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if idx == 0 {
            // 表头：lat,lon,unix,altitude_deg,azimuth_deg
            continue;
        }
        let parts: Vec<&str> = line.split(',').collect();
        assert_eq!(parts.len(), 5, "夹具第 {} 行列数不为 5：{line}", idx + 1);
        let lat: f64 = parts[0].parse().expect("lat 解析失败");
        let lon: f64 = parts[1].parse().expect("lon 解析失败");
        let unix: i64 = parts[2].parse().expect("unix 解析失败");
        let alt_fixture: f64 = parts[3].parse().expect("altitude 解析失败");
        let az_fixture: f64 = parts[4].parse().expect("azimuth 解析失败");
        rows.push(Row {
            lat,
            lon,
            unix,
            alt_fixture,
            az_fixture,
        });
    }
    Some(rows)
}

/// 圆周角距离（度），归一到 [0, 180]。
fn azimuth_diff(a: f64, b: f64) -> f64 {
    let mut d = (a - b) % 360.0;
    if d < 0.0 {
        d += 360.0;
    }
    if d > 180.0 {
        d = 360.0 - d;
    }
    d
}

/// 主交叉验证：逐行比对 NOAA 实现与 PSA 夹具。
#[test]
fn fixture_altitude_and_azimuth_match() {
    let Some(rows) = parse_fixture() else {
        return;
    };
    assert_eq!(
        rows.len(),
        EXPECTED_ROWS,
        "夹具行数异常：期望 {}，实际 {}",
        EXPECTED_ROWS,
        rows.len()
    );

    let mut max_alt_diff: f64 = 0.0;
    let mut max_az_diff: f64 = 0.0;
    let mut azimuth_checked: usize = 0;

    for row in &rows {
        let pos = solar_position(row.lat, row.lon, row.unix);

        let alt_diff = (pos.altitude_deg - row.alt_fixture).abs();
        assert!(
            alt_diff <= 0.5,
            "高度角超标 lat={} lon={} unix={} impl={:.4} fixture={:.4} Δalt={:.4}",
            row.lat,
            row.lon,
            row.unix,
            pos.altitude_deg,
            row.alt_fixture,
            alt_diff
        );
        max_alt_diff = max_alt_diff.max(alt_diff);

        // 方位角只在稳定高度带内校验：近天顶 / 地平线方位角不稳定。
        if pos.altitude_deg > 5.0 && pos.altitude_deg < 85.0 {
            let az_diff = azimuth_diff(pos.azimuth_deg, row.az_fixture);
            assert!(
                az_diff <= 1.5,
                "方位角超标 lat={} lon={} unix={} impl={:.4} fixture={:.4} Δaz={:.4} alt={:.4}",
                row.lat,
                row.lon,
                row.unix,
                pos.azimuth_deg,
                row.az_fixture,
                az_diff,
                pos.altitude_deg
            );
            max_az_diff = max_az_diff.max(az_diff);
            azimuth_checked += 1;
        }
    }

    println!(
        "fixture rows={} azimuth_checked={azimuth_checked} max_alt={max_alt_diff:.4} max_az={max_az_diff:.4}",
        rows.len()
    );
    assert!(azimuth_checked > 0, "稳定高度带内没有可校验的方位角样本");
}

/// 正交断言 1：赤道春分 / 秋分 12:00Z 附近，太阳接近天顶（高度角 > 85°）。
#[test]
fn equator_equinox_noon_is_near_overhead() {
    let Some(rows) = parse_fixture() else {
        return;
    };
    let mut checked: usize = 0;

    for row in &rows {
        if row.lat != 0.0 || row.lon != 0.0 {
            continue;
        }
        if row.unix != MAR_EQUINOX_NOON && row.unix != SEP_EQUINOX_NOON {
            continue;
        }
        let pos = solar_position(row.lat, row.lon, row.unix);
        assert!(
            pos.altitude_deg > 85.0,
            "赤道正午未近天顶 unix={} alt={:.4}",
            row.unix,
            pos.altitude_deg
        );
        checked += 1;
    }

    assert_eq!(checked, 2, "春分 / 秋分正午行各应有 1 条，实际 {checked}");
}

/// 正交断言 2：冬至（2026-12-21）所有纬度赤纬 ≈ -23.44°（容差 0.3°）。
#[test]
fn winter_solstice_declination_is_minus_tropic() {
    let Some(rows) = parse_fixture() else {
        return;
    };
    let mut checked: usize = 0;

    for row in &rows {
        if row.unix < WINTER_SOLSTICE_START || row.unix >= WINTER_SOLSTICE_END {
            continue;
        }
        let pos = solar_position(row.lat, row.lon, row.unix);
        let decl_diff = (pos.declination_deg - (-23.44)).abs();
        assert!(
            decl_diff <= 0.3,
            "冬至赤纬超标 lat={} lon={} unix={} decl={:.4} Δ={:.4}",
            row.lat,
            row.lon,
            row.unix,
            pos.declination_deg,
            decl_diff
        );
        checked += 1;
    }

    assert!(checked > 0, "夹具中没有冬至当日样本");
}

/// 正交断言 3：地方太阳正午 ±5 分钟内，北半球中纬度太阳在南侧（方位 ≈ 180°），
/// 南半球在北侧（方位 ≈ 0°/360°），容差 3°。
///
/// 真太阳时（分钟）= UTC 分钟 + 时差 + 经度修正（4 分钟/度），与实现内部口径一致。
/// 稳定方位角带取高度角 10°–70°：近天顶方位角无定义，近地平线方位角噪声大，
/// 这些行跳过。
#[test]
fn noon_azimuth_points_north_south() {
    let Some(rows) = parse_fixture() else {
        return;
    };
    let mut north_checked: usize = 0;
    let mut south_checked: usize = 0;

    for row in &rows {
        let pos = solar_position(row.lat, row.lon, row.unix);

        let utc_min = (row.unix.rem_euclid(86_400)) as f64 / 60.0;
        let tst = (utc_min + pos.equation_of_time_min + 4.0 * row.lon).rem_euclid(1440.0);
        let noon_offset = (tst - 720.0).abs().min(1440.0 - (tst - 720.0).abs());
        if noon_offset > 5.0 {
            continue;
        }
        if !(pos.altitude_deg > 10.0 && pos.altitude_deg < 70.0) {
            continue;
        }

        if row.lat >= 30.0 {
            // 北半球中纬度：正午太阳在正南，方位 ≈ 180°。
            let az_diff = azimuth_diff(pos.azimuth_deg, 180.0);
            assert!(
                az_diff <= 3.0,
                "北半球正午方位偏南超标 lat={} lon={} unix={} alt={:.2} az={:.4} Δ={:.4}",
                row.lat,
                row.lon,
                row.unix,
                pos.altitude_deg,
                pos.azimuth_deg,
                az_diff
            );
            north_checked += 1;
        } else if row.lat <= -30.0 {
            // 南半球：正午太阳在正北，方位 ≈ 0°/360°。
            let az_diff = pos.azimuth_deg.min(360.0 - pos.azimuth_deg);
            assert!(
                az_diff <= 3.0,
                "南半球正午方位偏北超标 lat={} lon={} unix={} alt={:.2} az={:.4} Δ={:.4}",
                row.lat,
                row.lon,
                row.unix,
                pos.altitude_deg,
                pos.azimuth_deg,
                az_diff
            );
            south_checked += 1;
        }
    }

    assert!(north_checked > 0, "夹具中没有合格的北半球正午样本");
    assert!(south_checked > 0, "夹具中没有合格的南半球正午样本");
}
