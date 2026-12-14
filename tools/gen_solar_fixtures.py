#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
生成太阳位置交叉验证夹具（PSA 算法）。

背景
----
`crates/isle-appearance/src/solar.rs` 采用 NOAA 简化算法。本脚本用**另一套独立
算法**——PSA（Plataforma Solar de Almería / Blanco-Muriel et al. 2001,
"Computing the solar vector", Solar Energy 70(5):431-441）——重新计算同一批
时刻的太阳高度角与方位角，写入 `tests/fixtures/solar.csv`，供 Rust 测试做
外部对照，避免"自己跟自己对"。

算法口径（角度单位：度；方位角：正北 0°、顺时针，正南 180°）
----------------------------------------------------------
- 儒略日  jd = unix / 86400 + 2440587.5
- 已过儒略日 n = jd - 2451545.0
- 平黄经  L = 280.459 + 0.98564736·n
- 平近点角 g = 357.529 + 0.98560028·n
- 黄经    q = L + 1.915·sin(g) + 0.020·sin(2g)
- 黄赤交角 e = 23.439 - 0.00000036·n
- 赤经    RA = atan2(cos e·sin q, cos q) / 15，归一到 [0, 24) 小时
- 赤纬    dec = asin(sin e·sin q)
- 格林尼治恒星时 GMST = 18.697374558 + 24.06570982441908·n（小时，mod 24）
- 地方恒星时 LST = GMST + lon/15（mod 24）
- 时角    H = 15·(LST - RA)，归一到 [-180, 180)
- 高度角 alt = asin(sin lat·sin dec + cos lat·cos dec·cos H)
- 方位角 az = atan2(-sin H, tan dec·cos lat - sin lat·cos H)，归一到 [0, 360)

公式中的 atan2(E, N) 即 ENU 东北坐标系方位角：分子为东分量、分母为北分量，
与 NOAA 实现同一套约定（正午北半球太阳在南侧 180°，南半球在北侧 0°/360°）。

运行
----
仅依赖 Python3 标准库（datetime / math / csv），无网络访问：

    python3 tools/gen_solar_fixtures.py

输出 `tests/fixtures/solar.csv`，表头：
`lat,lon,unix,altitude_deg,azimuth_deg`（浮点保留 4 位小数）。
"""

from __future__ import annotations

import csv
import math
from datetime import datetime, timezone
from pathlib import Path

# ---- 网格（务必覆盖极端纬度与经度）---------------------------------------

LATITUDES = [0.0, 23.44, 39.9, -33.9, 55.0, 64.1, -64.1]
LONGITUDES = [0.0, 116.4, -122.4, 151.2]

DATES = [
    "2026-01-01",
    "2026-02-15",
    "2026-03-20",
    "2026-04-10",
    "2026-06-21",
    "2026-07-04",
    "2026-09-23",
    "2026-10-15",
    "2026-12-21",
    "2026-12-31",
]

TIMES = [
    (0, 0),
    (3, 30),
    (6, 0),
    (9, 15),
    (12, 0),
    (15, 45),
    (18, 0),
    (21, 30),
]

# ---- PSA 算法 -------------------------------------------------------------

def solar_psa(lat_deg: float, lon_deg: float, unix_secs: int) -> tuple[float, float]:
    """返回 (高度角 deg, 方位角 deg)，方位角正北 0°、顺时针、[0, 360)。"""
    jd = unix_secs / 86400.0 + 2440587.5
    n = jd - 2451545.0

    # 平黄经 / 平近点角
    L = 280.459 + 0.98564736 * n
    g = 357.529 + 0.98560028 * n

    # 视黄经（度）
    q = L + 1.915 * math.sin(math.radians(g)) + 0.020 * math.sin(math.radians(2.0 * g))

    # 黄赤交角（度）
    e = 23.439 - 0.00000036 * n

    # 赤经（小时，归一到 [0, 24)）
    ra_hours = (
        math.degrees(
            math.atan2(
                math.cos(math.radians(e)) * math.sin(math.radians(q)),
                math.cos(math.radians(q)),
            )
        )
        / 15.0
    )
    ra_hours %= 24.0

    # 赤纬（度）
    dec = math.degrees(math.asin(math.sin(math.radians(e)) * math.sin(math.radians(q))))

    # 地方恒星时（小时）→ 时角（度）
    gmst = 18.697374558 + 24.06570982441908 * n
    lst = (gmst + lon_deg / 15.0) % 24.0
    H = 15.0 * (lst - ra_hours)
    H = ((H + 180.0) % 360.0) - 180.0  # 归一到 [-180, 180)

    # 高度角
    alt = math.degrees(
        math.asin(
            math.sin(math.radians(lat_deg)) * math.sin(math.radians(dec))
            + math.cos(math.radians(lat_deg))
            * math.cos(math.radians(dec))
            * math.cos(math.radians(H))
        )
    )

    # 方位角：atan2(东分量, 北分量)，归一到 [0, 360)
    az = math.degrees(
        math.atan2(
            -math.sin(math.radians(H)),
            math.tan(math.radians(dec)) * math.cos(math.radians(lat_deg))
            - math.sin(math.radians(lat_deg)) * math.cos(math.radians(H)),
        )
    )
    az %= 360.0

    return alt, az


def _unix(date_str: str, hour: int, minute: int) -> int:
    dt = datetime.strptime(date_str, "%Y-%m-%d").replace(
        hour=hour, minute=minute, tzinfo=timezone.utc
    )
    return int(dt.timestamp())


def generate(csv_path: Path) -> int:
    """生成夹具 CSV，返回行数。"""
    rows: list[tuple[float, float, int, float, float]] = []
    for date_str in DATES:
        for hour, minute in TIMES:
            unix = _unix(date_str, hour, minute)
            for lat in LATITUDES:
                for lon in LONGITUDES:
                    alt, az = solar_psa(lat, lon, unix)
                    rows.append((lat, lon, unix, alt, az))

    csv_path.parent.mkdir(parents=True, exist_ok=True)
    with csv_path.open("w", newline="", encoding="utf-8") as f:
        writer = csv.writer(f)
        writer.writerow(["lat", "lon", "unix", "altitude_deg", "azimuth_deg"])
        for lat, lon, unix, alt, az in rows:
            writer.writerow(
                [
                    f"{lat:.4f}",
                    f"{lon:.4f}",
                    unix,
                    f"{alt:.4f}",
                    f"{az:.4f}",
                ]
            )
    return len(rows)


def main() -> None:
    # 脚本位于 <repo>/tools/，夹具输出到 <repo>/tests/fixtures/
    repo_root = Path(__file__).resolve().parent.parent
    csv_path = repo_root / "tests" / "fixtures" / "solar.csv"
    count = generate(csv_path)
    print(f"wrote {count} rows -> {csv_path}")


if __name__ == "__main__":
    main()
