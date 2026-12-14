# tests/ — 测试骨架与用例映射

> 本目录只放测试代码与 fixtures；**不含产品代码**。产品 crate 落地后，按 `docs/qa/test-plan.md` 的 L1 单元用例在对应 crate 内补 `#[cfg(test)]` 模块。
> 当前远程 main 尚未入库 `crates/` 与根 `Cargo.toml`，本文件先固定用例编号与映射关系，避免测试与实现脱节。

## 1. 目录约定

| 路径 | 用途 |
| --- | --- |
| `tests/fixtures/` | 外部对照表与损坏样本：太阳历 `solar.csv`、损坏台账样本、配置样本 |
| `tests/` 根 | 未来的集成测试（`tests/*.rs`），对应 L2 集成用例 |

## 2. L1 单元用例 → Rust 测试落点映射

| QA 编号 | 被测纯逻辑 | 未来测试文件（ crate 内 `#[cfg(test)]`） | 文档回指 |
| --- | --- | --- | --- |
| QA-U-001 | 太阳位置算法对照 fixtures | `isle-appearance/src/solar.rs` | §4.2.2 / AC-4.2-01 |
| QA-U-002 ~ 003 | luminance 边界与 smoothstep | `isle-appearance/src/luminance.rs` | §4.2.3 / AC-4.2-02 |
| QA-U-004 ~ 005 | 低通 IIR 与事件抑制 | `isle-appearance/src/lowpass.rs` | §4.2.3 / AC-4.2-03 |
| QA-U-006 | 时间旅行 10 档档位表 | `isle-appearance/src/time_travel.rs` | §7.4.3 |
| QA-U-007 | 夜灯色温映射 | `isle-appearance/src/nightlight.rs` | §4.2.5 / AC-NIT-001 |
| QA-U-008 | 主题阈值与去抖判定 | `isle-appearance/src/theme.rs` | §4.2.5 |
| QA-U-009 | 时钟跳变补偿 | `isle-appearance/src/clock.rs` | FT-4.2-03 / AC-4.2-06 |
| QA-U-010 ~ 021 | 配置范围/互斥/依赖/类型校验 | `isle-core/src/config/validate.rs` | §7.3.4 |
| QA-U-022 ~ 023 | 版本协商与迁移回滚 | `isle-core/src/config/migrate.rs` | §7.3.3 |
| QA-U-024 ~ 035 | 台账序列化、身份五项、损坏自愈 | `isle-journal/src/` | §4.3 |
| QA-U-036 ~ 041 | 优先级排序与 Floating 降级 | `isle-appbar/src/arbiter.rs` | §4.4 |
| QA-U-042 ~ 046 | 热键冲突、队列、重挂状态 | `isle-hotkey/src/broker.rs` | §4.5 |

## 3. fixtures 待补样本

- `tests/fixtures/solar.csv`：列 `lat,lon,iso8601,altitude_deg,azimuth_deg`；高度角偏差 ≤ 0.5°（§4.2.2）。
- `tests/fixtures/journal-truncated.jsonl`：末行半截断（`truncated_tail`）。
- `tests/fixtures/journal-crc-mismatch.jsonl`：一行 CRC 不符（`crc_mismatch`）。
- `tests/fixtures/config-bad.toml`：类型不符 / 越界样本，覆盖 §7.3.4 错误码。

## 4. 运行口径（产品 crate 入库后）

- 单元：`cargo test --workspace --all-targets`（CI 现有门禁，见 `.github/workflows/ci.yml`）。
- 静态：`cargo fmt --check`、`cargo clippy -- -D warnings`。
- QA 脚本自检：`pwsh ./tools/qa/ci-run.ps1`（不依赖真机，见 `docs/qa/ci-integration.md`）。
