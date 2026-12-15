# 附录 F：守护进程对照（Muelle `guard.rs` vs `isled-guard`）

> English summary: Both projects keep a watchdog outside the shell process that restores the native taskbar when the shell dies. Muelle reuses its own binary behind `--guard` / `--guard-launch` and detects liveness by ping; IsleDesk ships a separate `isled-guard.exe` that watches a heartbeat file and the child's exit code. The table records where each is stronger so the gaps can be closed deliberately.

来源：`crafter-station/Muelle`（MIT，Copyright (c) 2026 Muelle contributors）`apps/dock/src/guard.rs`（723 行）、根 `Cargo.toml` 的 `[profile.release]`。本仓库对端为 `bins/isled-guard/src/guard.rs` + `crates/isle-core/src/takeover.rs`（`Heartbeat` / `Ledger`）。

## 一句话结论

同一套思路（**守护在主进程之外，只依赖持久化证据，不依赖主进程内存**），但两者的"证据"不同：Muelle 走**进程内 ping + 窗口消息超时**，我们走**磁盘心跳文件 + 子进程退出码**。我们的做法在"主进程被 Task Manager 杀掉"和"主进程卡死但没退出"两种情况下都能兜住，Muelle 在后者上更细（区分 restore 与 replace）。

## 逐项对照

| 维度 | Muelle | IsleDesk（现状） | 判断 |
|---|---|---|---|
| 守护形态 | 同一个 `muelle.exe` 加 `--guard`；`--guard-launch` 中继进程立刻退出，**切断父子进程树**（issue #169） | 独立可执行 `isled-guard.exe` | 我们更简单；但**缺 breakaway**：从任务管理器"结束任务"杀 isled 时守护可能被一起带走 |
| 存活判定 | 事件 + `SendMessageTimeoutW(WM_…, SMTO_ABORTIFHUNG, 250 ms)`，5 s 一次 | `isled.heartbeat` 文件（主进程 500 ms 写一次），250 ms 轮询 + 3 次 miss 判死（≈1.5 s） | 我们判死更快（1.5 s vs 20 s），代价是文件 IO；Muelle 能区分"没响应"与"已退出" |
| 判死后动作 | 4 次 miss → **restore**；12 次 miss（≈1 分钟）→ **replace**（先 `WM_CLOSE` 1 s，再 `TerminateProcess`）——挂死的 dock 会攥着 topmost 窗口、AppBar 占位和低层鼠标钩子 | 心跳过期 / 子进程非 0 退出 → **restore + 清账本 + 删心跳**，不替换主进程 | 我们缺"hung 而不退"这条：任务栏会还原，但卡死的 isled 仍占着 AppBar 与 topmost |
| 还原所需信息 | 主进程在内存与共享状态里；守护重新查 `Shell_TrayWnd` | 只读 `%APPDATA%\IsleDesk\takeover.json`（`hidden` / `pre_hide_rect` / 原矩形 / ex_style / z_above） | 我们这条**更硬**：账本落盘后才允许 hide，进程整个消失也能还原 |
| 句柄变更 | 每次还原前重新 `FindWindowW`，不缓存 | `restore_and_clear` 比对 `ledger.taskbar_hwnd` 与当前句柄，不一致 → 旧条目作废 → 重新探针 → 已在屏上只清账本 | 等价 |
| 关机 / 注销 | 判 `SM_SHUTTINGDOWN`，系统正在关机就**不还原**（减少关机卡顿） | 无此判断 | **待补**：关机时可能白跑一次 `SetWindowPos` |
| 调试器在场 | `CheckRemoteDebuggerPresent` → 有调试器时不强杀（便于排查） | 无 | 可选 |
| 手动兜底 | `--restore` 类恢复请求走替换实例 | `restore-taskbar.cmd` + `isled-guard.exe --restore-only` | 等价 |
| 退出码语义 | 靠进程树与事件，不对外承诺退出码 | 0 正常 / 2 异常还原 / 4 运行时错误（可脚本判定） | 我们更利于自动化 |
| 崩溃即中止 | `[profile.release] panic = "abort"` + `lto` + `codegen-units = 1` + `strip` | release 默认 unwind | **待补**：`panic = "abort"` 让"崩溃 → 立刻 exit → 守护 1.5 s 内还原"这条链更确定，也省体积 |

## 从上表提炼的四条待办（本轮未做，按优先级）

1. `[profile.release] panic = "abort"`：一行改动，把 unwinding 期间的半死状态消掉；
2. 守护自 breakaway（`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`）：防止"结束任务"连坐；
3. 还原前判 `SM_SHUTTINGDOWN`：系统关机时不折腾任务栏；
4. hung-dock 替换策略：心跳连续过期 N 次后先 `WM_CLOSE`、再 `TerminateProcess`，避免卡死进程攥着 AppBar。

## 刻意不跟的地方

- Muelle 的 ping 走窗口消息（要求 dock 有消息循环应答），我们已经用文件心跳覆盖了"进程消失"与"进程卡死"两种，改造成本大于收益；
- Muelle 的 `REPLACE_AGAIN_AFTER`（10 分钟内不重复替换）等策略参数与其产品形态绑定，不照搬。