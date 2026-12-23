# 版本记录

产品版本只有一处真源：`Cargo.toml` → `[workspace.package] version`。发布时 CI 从这个字段取版本号（`ci.yml` 的 `Resolve version from Cargo.toml` 步骤），不读别的地方。

两个容易认错的"版本"：

- `design/tokens.json` 里的 `"version": "1.0.0"` 是**视觉底座 schema 版本**（tokens 文件格式的版本），不是产品版本。
- `apps/settings/src-tauri/Cargo.toml` 的 `0.0.1` 是设置台前端壳自己的版本线，不进产品版本。

## 台账

| 产品版本 | tag 指向 | 在 main 上 | GitHub Release | 备注 |
|---|---|---|---|---|
| **0.0.6** | `c5f81e15` | 是 | Pre-release，`isled-v0.0.6-win64.zip` 566,158 B + `SHA256SUMS.txt` 702 B（tag 流水线 `run 50453137459` 全绿） | 当前开发版，内容见下 |
| 0.0.5 | `98c3889c` | **否**（与 main diverged：落后 8、领先 133） | Pre-release，`IsleDesk-v0.0.5-win64.zip` 908,323 B | 整屏叠层试验版：四个表面画在同一张全屏图上，无窗口句柄、点不动。用户判定"假的"。这批代码**不在** main 上，之后被三条红线取代 |
| 0.0.4 | `46faea01` | 是 | Pre-release，488,015 B | 合并前最后一个产品版本号；此后 43 个 PR 合入 main 都没再动过这个字段 |
| 0.0.3 | `1f9f0597` | 是 | Release（**"Latest" 指针挂在这里**），419,207 B | |
| 0.0.2 | `0bcc4ab5` | 是 | Pre-release，378,705 B | |
| 0.0.1 | `e9cf955a` | 是 | Pre-release，312,956 B | 第一个可运行 alpha |

"Latest" 指针仍停在 0.0.3 的原因不是漏改，而是 CI 发布步骤写死 `prerelease: true`（`ci.yml` → `Publish GitHub Release`），预发布版永远不会被 GitHub 选为 Latest。要挪指针就得把某个版本发成非预发布，这是发布口径的决定，等维护者定。

## 0.0.6（2026-12-19）

版本号从 `0.0.4` 一次跳到 `0.0.6`，跳过 `0.0.5`：`0.0.5` 这个号已经被那个整屏叠层试验版占用并发了包，不能复用同一个号指向完全不同的代码。

**相对 0.0.4 的主要变化**（PR #42–#51，均已合入 main）：

- **六个里程碑全部落地**（#20–#41）：Dock / 灵动岛 / 顶栏 / 台前调度四个表面各自独立 `WS_POPUP` 分层窗口，能点、能命中测试、能各自带一块真玻璃（DComp）；真图标抽取（与系统图标 Pearson r ≥ 0.97）；`crates/isle-kernel` 一进程多表面。
- **顶栏系统读数**（#47 及其中第十七～二十一批）：CPU / 内存 / 电量 / 音量 / 亮度 / 蓝牙六枚挂件上屏（蓝牙枚有意留空位，理由是 `Off` 态取不到公开口径）；每秒一次采样同步。
- **几何与多屏**（#38、#39）：Dock 外壳几何改由实际屏幕尺寸 + DPI 算出，40 DIP 紧凑几何收进 `isle_core::dock` 单一入口。
- **`too_many_arguments` 清零**（#43、#44、#45）：设置台控件改收 `Host` / `Place`，岛绘制改收 `Painter`，文本改收 `TextStyle`，玻璃验台改收 `Img` / `ImgMut` 视图。
- **依赖表修正**（#46）：五个表面 crate 的 `isle-core` 迁进 `cfg(windows)` 依赖表。
- **亮度取数缓存**（#51）：新增物理显示器句柄表缓存，每秒 5 次系统调用降到 1 次。
- **验收台 `verify-rig`**（#50）：A–D 四条验收判据固化成程序，判定逻辑收成纯函数 + 19 条单测。

**本版本已验证到什么程度**（只写做过的事）：

- Linux 纯逻辑测试：`cargo test --workspace` **377 条**全绿（本机实测；重演链上的 370 少了 7 条，来自 #51 亮度缓存新增的单测）。
- 格式与静态检查：`cargo fmt --check`、`cargo clippy -D warnings`（host 与 gnu 双目标）全绿；`x86_64-pc-windows-msvc` 目标 `cargo check --workspace` 通过。
- Windows：CI 在 `windows-latest` 上编译并**实跑**自检（建窗、玻璃、Dock 悬停、岛展开、右键菜单、缩略图等），合并后 `run 50451930692` 双绿。

**本版本没验的部分**（不要当成已完成）：

- 真实桌面上的观感（A–D 判据、浅玻璃白字对比度、七枚挂件是否过密）一次都没在真机看过。
- `verify-rig` 从未在 Windows 上跑过一次（它现在是纯函数 + 单测，未接过真窗口）。
- `read_cpu_times` / `read_memory` / `read_brightness` / `read_bluetooth` 没有一次真实读数被人工核对过。
- 亮度缓存"是否真不掉帧"未测；≥6 h soak 未挂。

## 未发版（0.0.6 之后）

`Cargo.toml` 仍是 `0.0.6`，`ci.yml` 的 `VERSION` 与 `tools/package.ps1` 的默认值跟随；这一段没有 tag、没有 Release 资产，也**没有在真机上验收过**。列在这里是为了让"下一版要写什么"有据可查，不代表已发布。

**第一百零八批（本地完成，未推）**：2026-12-22，本地分支 `agent-round108`（基线 `2880e70`，即第一百零七批台账）：悬停见证收进 `tools/qa/pixscan.psm1` —— 内部 C# 类型换 `PixDiff2`，`Scan` 多一个比较模式参数（`ModeSum` 通道和式 / `ModeChannel` 逐通道），`Compare-Bgra` 暴露 `-Mode Sum|Channel`（默认 `Sum`，`dock-probe.ps1` 的口径不动），新增 `Measure-BgraLuma`（BT.709 权重、两轴隔点、Mean 取 2 位小数）；`probe-hover.ps1` 加 `Get-BgraBuffer`，`Shot` 抓完一次 `LockBits` + `Marshal.Copy` 拷成 BGRA 缓冲，差分割从「PS 双层循环 + 每像素两次 `GetPixel`」改成 `Compare-Bgra -Mode Channel -Threshold 6`，`Luma()` 换成 `Measure-BgraLuma -Step 2`，打印格式与判绿阈值 `3.0` 一处未动。`pixscan_test.ps1` 补 20 条断言、48 → 68，其中一条在随机 40×30 缓冲上把 C# 逐通道扫描与纯 PS 双层循环逐像素对拍（`diff=587 vs 587`、行列直方图逐一相等）。**验证到哪一步**：本机 pwsh 7.4.6 跑出 `68 passed, 0 failed, 68 total`；五个脚本解析 0 错误；`CI=1` + 桩 exe 下 `dock-smoke.ps1` 仍 SKIP、RC=0；1020×136 逐通道扫描首调 53.1 ms / 热态 4.69 ms，亮度 `-Step 2` 热态 1.07 ms（34,680 个取样点），同口径纯 PS 循环 1001 ms 且差异数一致。**没验到什么**：Linux 上跑不了 GDI+，旧 `GetPixel` 路径的单帧成本只有推断值；`probe-hover.ps1` 的 `CopyFromScreen` / `LockBits` / `SetCursorPos` 真机一次没跑；这批还没推、没过 CI。无 tag、无 Release 资产，产品版本仍是 `0.0.6`。

**第一百零七批（本地完成，未推）**：2026-12-22，本地分支 `agent-round107`（基线 `cbc9312`，即第一百零六批台账）：差分比较收进 `tools/qa/pixscan.psm1` 的 `Compare-Bgra`（内部 `PixDiff.Scan`，编译过的 C#、纯托管无 GDI），`dock-probe.ps1` 新增 `Get-BgraBuffer`（`LockBits` + `Marshal.Copy` 一次拷整屏），第 2 段「启动 ≤2 s 出像素」与第 4 段差分统计不再逐像素 `GetPixel`，判据条数与阈值不变；口径逐字节对齐旧循环（`|ΔB|+|ΔG|+|ΔR| > 18`、不看 alpha、矩形先裁再数、按 `Stride` 走而不是 `width*4`）。`pixscan_test.ps1` 补 15 条断言、33 → 48。**验证到哪一步**：本机 pwsh 7.4.6 跑出 `48 passed, 0 failed, 48 total`；四脚本解析 0 错误；`CI=1` + 桩 exe 下 `dock-smoke.ps1` 仍 SKIP、RC=0；1020×136 差分热态 step1 2.1–3.7 ms / step2 0.8 ms（首调含 JIT 44–46 ms），同采样点纯 PowerShell 循环 156 ms，整屏 14.1 MB 拷贝热态 3.8–4.6 ms。**没验到什么**：Linux 上跑不了 GDI+，旧 `GetPixel` 路径的单帧成本只有推断值；`Get-BgraBuffer` 与 `dock-probe.ps1` 的判据分支真机一次没跑；这批还没推、没过 CI。无 tag、无 Release 资产，产品版本仍是 `0.0.6`。

**第一百零六批（本地完成，未推）**：2026-12-22，本地分支 `agent-round106`（基线 `d8eeb026`）：位图判据抽成 `tools/qa/pixscan.psm1`（`Read-BmpHeader` / `Measure-BmpAlpha` / `Measure-BmpSurface` / `Measure-IconCells` / `New-Bmp32` + `Test-PanelBand` / `Test-IconColumns` / `Test-IndicatorRow`），`dock-probe.ps1` 与 `dock-smoke.ps1` 的三处手写 BMP 算式改成调模块，判据条数不变；新增 `tools/qa/pixscan_test.ps1` 33 条断言并接进 CI linux job。**验证到哪一步**：本机 pwsh 7.4.6 跑出 `33 passed, 0 failed, 33 total`；四个脚本解析 0 错误；`CI=1` + 桩 exe 下 `dock-smoke.ps1` 仍 SKIP、RC=0。**没验到什么**：两个脚本的判据分支只在交互桌面上走到，真机一次没跑；这批还没推、没过 CI。

**第一百零五批已合入 main**：2026-12-22 提交 `361ff44d`（parents `ec080bb5`，tree `79ca7e08`，4 文件，+270/−8；本地分支提交 `c88e613`），清单 `merge-batch64/one.json` 67,485 B，CI run `51027499898` **第一次尝试**四 job 全绿（Linux / Windows 编译 + 实跑门禁 / 结果回写；Release 打包 skipped），回写提交 `23e58b6e`。本批修 `tools/qa/dock-smoke.ps1` 的日志读法：第 4 段原来用 `Get-Content -Tail 60` 数 `[quit]` 与 `present ok`，三个坑都在读法侧 —— `present ok` 只在第 1–3 帧写（落日志开头，会话一长就掉出尾巴）、轮转失败时当前文件还含上一轮的行（整段扫描会数进本轮）、`--quit` 后固定 sleep 300 ms 正好压在 teardown join 帧线程的竞态上。新增 `tools/qa/logscan.psm1`（`Get-SessionLog` 读整份并切到最后一条「日志策略：保留」之后 / `Measure-LogLine` 不截尾 / `Wait-SessionLog` 最多等 5 s、100 ms 轮询 teardown 末行 `[quit] 内核窗口已销毁，退出` / 读错上抛），`dock-smoke.ps1` 改成整份计数 + 有界等待、判据 detail 带「等了多久 / 本次会话几行 / 锚点是否定位到 / 读盘报错」、锚点没定位到就判红；新增 `tools/qa/logscan_test.ps1` 19 条断言（含「旧 `-Tail 60` 在同一份 302 行日志上数到 0 条」这条负控）并接进 CI linux job。已验证：vm 上 pwsh 7.4.6 与 CI ubuntu job 都 `19 passed, 0 failed, 19 total`（run `51027499898` 的 `Log scan helper self-check` success）；三脚本 PowerShell 解析器 0 错误；Linux 上 `CI=1` + 桩 exe 走 SKIP `exit 0`。没验到：`dock-smoke.ps1` 的判据分支只在交互桌面上走到，**真机一次没跑**；锚点逻辑只在 fixture 上验过；`probe-hover.ps1:128` 的 `-Tail 40` 是显示用途、未动。本批无 tag、无 Release 资产，产品版本仍是 `0.0.6`。

**第一百零四批已合入 main**：2026-12-22 提交 `6199e9fa`（parents `d1d9f38a`，tree `073aeb9f`，3 文件；本地分支提交 `ab2f1cd`），清单 `merge-batch62/one.json` 103,311 B，CI run `51017093645` **第一次尝试**四 job 全绿（Linux / Windows 编译 + 实跑门禁 / 结果回写；Release 打包 skipped），回写提交 `0e8e88db` 后 `.ci/status.md` 记的就是该 run 的真结论。本批修「Windows CI 上 dock 自检偶发红」：失败原文显示窗口几何、可见性、在任务栏之上全部成立，只有「日志里没有 `present ok`」判红；真相在判据侧 —— `present ok` 是 `present()`（`UpdateLayeredWindow`，本身就定窗口位置与尺寸）返回之后才写盘、写在第 1–3 帧，旧 `log_tail_after` 只读一次、把基线之后的文本只留最后 200 行、读盘失败返回空当「没有」，而 `log_rotate::rotate()` 每次启动都改名让基线几乎必然越界。改成新增 `crates/isle-core/src/present_log.rs`（不按行数截断的 `Tally::scan`、基线越界退回整段的 `after`、读错上抛的 `read_after`、可注入 `sleep` 的 `wait_until`，18 条单测）+ `check_dock_live_window` 最多等 3 s / 100 ms 轮询，判红 detail 报「等了多久 / 读到几行 / 读盘报错 / 首条 err」。实测：`cargo test --workspace` 1010 条（原 992，+18）；预演闸 `--gate` 五步全绿 `real 2m0.307s`；Windows job `157507505058` 判据读到 `app=85c44dd1（1 条 ok，等 0 ms）`、`18 passed, 0 failed` / `19 passed, 0 failed`。仍缺：这次「等 0 ms」说明等待分支在真机上没被走到，偶发概率是否真降为 0 只能靠后续 CI 采样；`tools/qa/dock-smoke.ps1:319` 的 `Get-Content -Tail 60` 是同一个「尾巴太短」隐患、本批未改；本批无 tag、无 Release 资产、真机一次没验。

**第一百零三批已合入 main**：2026-12-22 提交 `d4c3f3d8`（parents `2bbb49a`，tree `92bc01b1`，3 文件），清单 `merge-batch60/one.json` 79,952 B，CI run `51005285813` 四 job 全绿（Linux / Windows 编译 + 实跑门禁 / 结果回写；Release 打包 skipped），回写提交 `43209a40` 后 `.ci/status.md` 记的就是该 run 的真结论。本批把「带删除的清单只能验不能推」补上：`apply-merges.ps1`（只在 VIBEBOOK，未入库）认 `dels`，逐条转成同一棵树里 `sha: null`，dry-run 打「删 N 项」，另加 422 原样重试一次与 `-Repo` 测试口；预演闸那条删除互锁保留（删除不可逆），但判红理由从「脚本不会删」改成「只在探测仓验过、没在 main 上真推过」，两处断言文案同步。实测：探测仓 `cubeyu/isled-dels-probe` 上真删一条落成 `a68f6d47`，递归树里被删路径真没了、新增的在了、没动的还在；422 用不存在的第二父提交造出来，重试一次后按原文抛错、main 不动。`make_manifest_chain.sh` `10 pass / 0 fail`、`manifest_preview_negctl.sh` `30 pass / 0 fail`。仍缺：main 上至今没推过一次删除；并发撞车窗口没造；`apply-merges.ps1` 的 diff 不入库；多步清单带删除未真推；本批无 tag、无 Release 资产、真机一次没验。

**第一百零二批已合入 main**：2026-12-22 提交 `742fc7b1`（parents `123928ce`，tree `1d3eed7`，3 文件）+ `2d7dbe4f`（parents `577ccd9d`，tree `2363e406`，1 文件），清单 `merge-batch57/one.json` 43,397 B、`merge-batch58/one.json` 26,598 B。本批把「CI 结果回写」从「签出事件 SHA → 本地 commit → `git pull --rebase` → push」改成按当前 blob sha 的 API 写入：新增 `tools/qa/ci_status_write.sh`（内容一样就跳过 / 不一样带这个 sha 写 / 409 重读重试 3 次 / 用尽返 1），`ci.yml` 的 report job 改调它；顺带把 `release != success` 从判红条件里摘掉（非 tag 的 push 上 release 恒为 `skipped`，导致每次全绿也去抓日志，把一句 `log-failed unavailable` 提交进了 main），两个 job 都绿时往 `.ci/last-error.log` 写一句固定的无失败说明。负控 11 组 30 条 `30 pass / 0 fail`，已接进 CI 文档 job 并在 run `50995052915` 真跑过。实测：run `50995052915` 四 job 全绿，并把 `.ci/status.md` 从 `windows=failure` 改成 success（`13a2b580`）；run `50995776492` 四 job 全绿，`.ci/status.md`（`723c7cbf`）与 `.ci/last-error.log`（`bb9f268a`）都与该 run 相符。预演闸 `--gate` `real 3m12.020s` 五步全绿。仍缺：真 `PUT` 只经 CI 跑过两次、并发两笔同时写未验、本批无 tag 无 Release 资产、真机一次没验。

**第一百零一批已合入 main**：2026-12-22 提交 `4bf01029`（parents `5b864d20`，tree `bbf41bde`，5 文件），清单 `merge-batch55/one.json` 预演 `--gate` 五步全绿 `real 3m15.291s`，CI run `50985302252`。本批抽 `step_of(prev, …)`、文件内容改从 `git cat-file blob <branch>:<path>` 取、加 `--chain`（每步 `parents` 写 `base_main`，`base_tree` 取上一步分支的树）、相邻分支非后代直接拒；新增 `tools/qa/make_manifest_chain.sh` 自检 10 条并接进 CI 文档 job。自检 `10 pass / 0 fail`；两步清单（第二步删掉第一步加的文件）过 `--allow-dels --gate` 五步全绿 1m57s。CI 首次真跑该自检（Linux job 成功）；同 run 首次尝试 Windows `Selftest (no-tray)` 在 dock 真机窗口判据上偶发红（`present ok 0 条`、`17 passed, 1 failed`），重跑后四 job 全绿。`.ci/status.md` 因此停在首次的 `windows=failure`：重跑时回写 job 的纠正提交被 `git pull --rebase` 当 `patch contents already upstream` 丢掉，机制未定位，列为下一批要修。`apply-merges.ps1` 认不认 `dels` 仍未核，多步清单仍未在真推上走过。

**第一百批已合入 main**：2026-12-22 提交 `0c4e9476`（parents `34bb9ebb`，tree `82aa013b`，4 文件），CI run `50968153028` 四 job 全绿（Linux / Windows 编译 + 实跑门禁 / 结果回写），回写 `640cebe4`；只动 `tools/qa/manifest_preview.py` 与它的负控脚本，没动 Rust，也没有 tag。

**第九十二～九十八批已合入 main**：2026-12-22 经 `merge-batch51/both.json` 一次提交 `8c617d9a`（parents `3f2c1ba6`，tree `441fd8bd`）落 main，CI run `50957784571` 四 job 全绿（Linux / Windows 编译 + 实跑门禁 / 结果回写；Release 打包 skipped），回写后 main `3c01b44`。下面各条此前标注的「只在本地、未进 main」自本日起不成立；**仍无 tag、无 Release 资产，Windows 运行期行为一次没在真桌面验过**。

**IPC 数据面**（第四十～六十六批，均已合入 main）

- `crates/isle-ipc`：信封（14 字节头 + payload + 尾 crc32，`MAGIC = "ISLD"`）、服务端/客户端会话、`link`/`inbox` 出站队列（4 MiB 背压）、14 条回环测试。
- 管道 IO：`isle-core::pipe_io`（错误码归口）+ `isle-win32::pipe`（阻塞后端）→ `pipe_async`（重叠 IO，含"同步完成也点亮事件"的清理）→ `pipe_driver`（`Transport`）。
- 总装：`ipc_host`（16 个动作）+ `ipc_driver::serve` + `WriteGate`（写侧背压）。

**内核与设置台**（第五十二～五十七批）

- `KernelResponder`：五类请求、五个稳定错误码、`Seats` / `Health` 答复体；`LiveResponder` 把"落实之后的表面开关"回灌进答复。
- `KernelIpc`：内核第一次真 `CreateNamedPipeW`、起线程、可停。
- 设置台侧：`api` 答复封套、`settings_client`（2 s 超时 + 重试一次）、`settings_link`（`FILE_FLAG_OVERLAPPED` 真连接）。设置台壳（`apps/settings`）**仍未接**这三个口。

**配置**

- `config::store`：先自检往返、内容没变不碰盘、先备份再原子替换、不 fsync。
- **内核接上落盘**（第七十一批）：`ApplyConfig` 先写盘再记账，写不下去回码 `5` 且不推 `config_rev`；`KernelIpc` 用 `paths::config_path()`。落盘只保证"存住、下次启动生效"——内核自己不读 `config.toml`，`Kernel::reload` 只重读 `components.toml`，同一次运行内的热生效未接。
- **写者互斥**（第七十二批）：`config::store` 一进门取进程内 `STORE_GATE`，把「读盘比对 → 备份 → 写 `<文件名>.tmp` → `rename`」整段串起来。托盘 `persist` 与内核 `ApplyConfig` 是同一进程里的两个写者、共用同一个 `.tmp` 名，不加闸时后一笔的 `rename` 会搬走前一笔写进去的字节（前一笔返回 `Written`、盘上是对方那份，后一笔报 `NotFound`）。跨进程不互斥，靠 `bins/isled/src/app.rs:266` 的单实例锁。新增并发单测（2×200 笔），删闸负控实测红。

**外观调度**

- **采样周期接线**（第七十三批）：`appearance.sample_period_s` 以前只是存在、被校验、被序列化，产品的调度周期是 `bins/isled/src/app.rs` 里写死的 `const TICK_MS = 10_000` —— 设置里改它对行为零影响。现在 `Config::tick_ms()`（`×1000` 四舍五入、夹 1 s–1 h、NaN/≤0 回 10 s）决定 `SetTimer` 周期，`on_reload` 对同一个 `TIMER_ID` 再 `SetTimer` 一次即替换，热重载顺带生效。当时 `light_filter_tau_s` / `emit_delta` 仍无运行期读取者，判定「不硬接 IIR」，登记进 §5 待裁定。
- **两个滤波键接上**（第七十九批）：上面那句「不硬接」改判。`isle-core::appearance_feed::SampleFeed` 把 `LowPass` 接到产品路径：原始亮度（`preview::luminance_at`）先过一阶 IIR（τ = `light_filter_tau_s`），`|ΔL| < emit_delta` 的帧**不返回任何值**、这一拍不判主题。三个口径钉在单测里：`dt` 取两次喂入的时刻差（不是「上次发射到现在」）；时钟回拨按 `dt = 0` 且不把 `last_ms` 往回拨（否则回拨一次后滤波等于冻住）；抑制掉的帧不喂调度器（把抑制值当「没变」再喂，等于把去抖做两遍）。`retune` 在参数没变时不碰状态——`on_reload` 每轮都调它，无脑重建会把滤波进度清零。离线仿真（24 h、10 s 一拍、τ=60、δ=0.002、阈值 0.5、去抖 8000 ms）：喂调度器的次数 8640 → 601，切换次数与末态不变（2 次、Dark），两次切换各滞后 60 s = τ。代价就是这一个 τ：默认 60 s 让太阳模式下的切换比原来晚约一分钟，觉得慢把 τ 调小即可——这条以前调了也没用。

**日志轮转**

- **`advanced.log_retention_count` 接上**（第七十四批）：`log()` 一直往同一个 `isled.log` 里 append、从不轮转，而这个键从第六十批起只是存盘、校验、序列化——用户开几个月就是几百 MB 的单文件。新增 `isle-core::log_rotate`，按文档 07 那套**份数**口径在**启动时、本次第一条日志落盘之前**轮转（上次的日志 → `.1`，`.1` → `.2`，超出份数删掉；份数含当前这份，夹 1–20）。三个边界是有意的：空文件不占份数（崩溃留下的 0 字节文件不该把真日志挤掉）；份数调小时盘上多余的老文件一并清（只调大时守约等于没守约）；轮转失败只写警告、不挡启动。
- **单份上限接上**（第七十五批）：文档同表那条「单日志大小上限 MB」是 `advanced.log_max_size_mb`（默认 10，范围 2–50，生效方式同为「重启内核」）。它是**单份**上限，所以在**下一条日志落盘之前**判：当前这份长度到顶，就先按份数轮转一次，让新的一行从空文件开始（`log_rotate::rotate_if_large` 与 `cap_bytes`，后者夹 2–50 MB）。判满只看文件长度、不做逐行长度预测；每写一行多一次 `metadata`，日志只记状态变化，开销可接受但真机没量过。`app.rs` 把份数与上限在启动时落进两个 `Atomic`，`log()` 在 `open` 之前判满先切、切分失败照常写（`log()` 里不能再调 `log()` 会递归）。
- **两个上限键的分工**：`0` 一律由 `repair` 回默认（不是「关掉」），越界值留给消费侧夹——和 `log_retention_count` 同一套。
- **同批审计出的事实**：`appearance.location_mode` 也没有运行期消费者——产品只读 `lat` / `lon`，`auto` 与 `manual` 行为一致，定位根本没实现（登记 `docs/进度.md` §5 待裁定）。

**读数与落盘日志**

- `readout`：顶栏三读数（内存 / 电量 / 音量）落盘（`ISLED_READOUT_LOG`）。
- `media_log` / `transport_log`：媒体态与传输指令落盘（`ISLED_MEDIA_LOG` / `ISLED_TRANSPORT_LOG`），给 A–D ① ② 的判定当输入。
- **③ 的见证接上**（第八十五批）：`hover_log` 把岛**自己看见**的指针进出写成 `t=<绝对 ms>\te=<enter|leave>`（`ISLED_HOVER_LOG`，未设不写），写入点是 `hovering` 由假变真与 `WM_MOUSELEAVE` 两处。③ 的「快速划过不展开」「短暂划出不收起」缺见证只能判未核实 —— 这一批补的是证人，采集器仍未写。
- **`system_media` 接上**（第七十七批）：`media_log` 记的是**屏上**那一侧，系统那一侧（GSMTC 说在放什么）原先只能现场读 —— 于是 ① 的判定只能钉在 Windows 桌面上。新增 `isle-core::system_media`（`Snapshot` 七键行 `t` / `state` / `pos` / `dur` / `title` / `artist` / `album`，严校验，坏一条就整行作废），`isled.exe --dump-media <路径>` 拍一次快照落一行（不建窗口、不碰配置、读完就退出）。`verify-rig check m --media-system <路径>` 因此与 `t` / `h` 同档：任何平台读两份文本就能判 ①。
- **`system_readout` 接上**（第七十八批）：④ 的屏上那一侧（`readout`）早就在盘上，系统那一侧（电量 / 音量 / 无线 / 内存）却只能现场读 —— 于是 ④ 与 ① 一样被钉在桌面上。新增 `isle-core::system_readout`（`Snapshot` 五键行 `t` / `power` / `volume` / `wifi` / `mem`，严校验、坏一条整行作废），`isled.exe --dump-readout <路径>` 拍一次就写一行（不建窗口、不碰配置、读完即退）。两个词表各多留一态：`Power::{NoBattery, Percent, Unknown}` 与 `Wifi::{NoAdapter, Down, Up, Unknown}` —— 产品的显示三态把「没有无线网卡」与「枚举失败」并成 `—`，而 ④ 的判据要求台式机画 `—`、有网卡但没 up 才画「断」，所以 `isle-win32::sysstat` 的适配器探测由私有提为公开（`wireless_adapters`，显示路径行为不变）。`verify-rig check d --readout-system <路径>` 因此与 `t` / `h` 同档：任何平台读两份文本就能判 ④。
- **时间口径修正（同批）**：`media_log_verdict` 原先取「文件里最后一条完整行」。离线下 `now` 是快照的拍摄时刻，媒体日志在拍完之后还在写心跳 —— 取最后一行等于拿**更晚**的屏去比**更早**的系统值，换一次歌就误判 FAIL。改为 `last_at_or_before`：只认 `t <= 快照时刻` 的最后一条；全都更晚时判未核实并写明「两边不是同一时刻」。现场读的那条路两边钟同源（都是 `GetTickCount64`），取不到更晚的行，因此两条路共用一份判定，没有第二套缩进。

**验收台 `verify-rig`**

- 八项判定：`a` `b` `c`（要真桌面）、`d`（给了 `--readout-system` 快照就只读日志、与 `t` / `h` 同档；没给时现场读电量 / 音量 / 无线 / 内存，要批准开关）、`t` `h`（只读日志，Linux 上可跑）、`m`（给了 `--media-system` 快照就只读日志；没给时仍现场读 GSMTC）、`all`（含 `a/b/c`，仍要桌面）。
- `report` 报表层脱出 Windows 门控；`transport`（② 的真控制判据：只认状态词变化 / 曲目两行变化 / 进度退回 ≥ 5 pp）；`timing`（③ 的四段时序：展开 / 收回 / 划过 / 划出，划过与划出必须有 `enter|leave` 见证）。
- 预算改成按 `tokens::motion` 派生（展开 600 ms、收回 520 ms）——旧值 500 / 400 没把 200 / 120 ms 门槛算进去，健康产品会被判 FAIL。
- **① 的覆盖面判定**（第八十二批）：`check m` 原先只看「快照时刻之前最后一拍」，而 ① 的判据要「暂停 / 切歌 / 直播流」三种情形都出现过 —— 只放一首歌循环时最后一拍当然对得上，旧口径直接 PASS，等于把没测的三样一起判过了。新增 `media::Coverage` / `coverage_of` / `coverage_verdict`：三种情形全从落盘行的形状认（`state=paused` / 出现过两首不同曲目 / 有曲目但没画进度条，后者即 `media::ratio` 对 `duration <= 0` 返回 `None` 的那条路），「未在播放」两个占位词不算曲目；缺一项即判 `UNVERIFIED` 并点名。`report::check_media_against` 里单拍红就是红、单拍绿而覆盖没跑全留「未核实」，证据同时打「① 对账」与「① 覆盖」两行。
- **② 的三枚按钮覆盖面**（第八十三批）：`check t` 原先只看**最后一条被接受**的指令 —— 只按播放暂停、它真停了，上一首 / 下一首一次没测也跟着判 PASS，而 ② 的判据问的是「三枚传输按钮」。新增 `transport::{CmdTally, Coverage, coverage_of, coverage_verdict}`：三手各记 attempts / accepted / reacted / silent / short / no_base，每条被接受的指令各用它自己那一刻前的读数当基线；某手被接受、观察窗走完、一个字没动判 `FAIL`，三手都有过反应才 `PASS`，缺哪手点名判 `UNVERIFIED`。`report::check_transport` 里单拍红就是红、单拍绿而三手没跑全留「未核实」，证据多打「② 覆盖」与「② 覆盖判定」两行。同批修掉一处：观察窗之外的换歌原先被算成本次反应（扫的是点后所有行、不设上限），现收窄到 `t + REACTION_MS`。
- **③ 见证的跨端测试**（第八十五批）：把 `hover_log` 写出的行按「采集器做绝对→相对换算」的约定喂进 `timing::tracks`，断言 sweep 判通过 —— 产品侧写、判定侧读的 `t=` / `e=` 形状不再只是口头一致。
- **清单生成器能出多步链了**（第一百零一批）：第一百批的「`base_tree` 串成链」只在负控里手造 JSON，生成器只产单步。本批加 `--chain`，每步 `parents` 一律写 `base_main`、`base_tree` 取上一步分支的树，文件内容改从 `git cat-file blob` 取（造链在临时 worktree 里，分支不签出在本机工作树），相邻分支非后代直接拒。配套 `make_manifest_chain.sh` 自检 10 条（含三种改坏法、倒序、单步回归），接进 CI 文档 job；两步清单过 `--allow-dels --gate` 五步全绿。仍缺：真推一次。
- **多步清单里第 1 步起的删除也有了底稿核**（第一百批）：第九十六批的删除只核第 0 步（底稿是 `base_main` 的树，本机一定有），第 i>0 步的底稿要等落树才存在，那一路只核了形状 —— 两步清单里「第 1 步删一个上一步树里根本没有的路径」拿到 `RC=0` 并打「树 2 步复算一致」，「删的是那一份但 `sha` 写成 `f`×40」也是 `RC=0`。`check_dels_against` 改成带 `where` 状语的一支，新增 `check_chain` 让 `base_tree` 必须串成链，落树循环里把上一步的 `got` 串成 `prev_tree`；负控 26 → 30（正向两步 / 删上一步没有的 / sha 不对 / 链断），整轮 30 pass / 0 fail。`apply-merges.ps1` 仍不认 `dels`，带删除的清单照旧只能验不能推。

- **预演闸五步的判红分支补负控**（第九十八批）：`--gate` 那五步（fmt / host clippy / test / msvc clippy / msvc check）是每批推送前最后一道闸，而第 13 条只证明「有一步真红了会返 4」：**哪一步红**、**五步是否都跑了**、**argv 有没有被改掉**（`-- -D warnings` 掉了，闸就从「查警告」退化成「查编译」）三件都没被负控走过，第八十四批加 msvc 两步时也没补。造法是垫片：门禁 prepend 的 `$HOME/.cargo/bin` 换成一个临时 HOME，里面放 `rustup` 与 `cargo` 两份假货 —— `cargo` 按 `FAKE_CARGO_FAIL` 红指定那一步、把每次 `$*` 记进 `FAKE_CARGO_LOG`、按 `--target x86_64-pc-windows-msvc` 区分宿主与 msvc 两步，不编译因此秒级。新增第 22–26 条：只 `test` 红（点名必须正好是 `test`）/ 五步全红（五个名字都得在）/ argv 逐字（五次调用与计划 `diff` 为空）/ 没有 cargo（必须 `gate(缺 cargo)`，且不许说「清单文件读不到」）/ 只 `msvc-check` 红（前两条区分不出宿主与 msvc，只有这条能）。**造的过程照出一处真缺陷**：`cargo` 不在时 `subprocess.run` 抛 `FileNotFoundError`、不走退出码，异常穿到 `main` 的兜底被报成「清单文件读不到：[Errno 2] … 'cargo'」rc **2** —— 清单是对的，人却照着去查清单；修法是新增 `cargo_installed(env)`（按 `gate_env` 那份 PATH 找，与五次调用看同一处），`run_gate` 一进门先查、不在就 `return ["gate(缺 cargo)"]`，修后同一条命令 rc **4** 并点名。同批把第 15 条的假 HOME 补上 cargo 垫片 —— 它只管「缺 rustup」一件事。负控 21 → **26 pass / 0 fail**（`real 0m44.7s`）。盖不到：垫片不编译，证明的是判红与点名，不是那棵树编得过（后者是第 13 条与每批真 `--gate` 的事）；假 HOME 只换 `~/.cargo/bin`，`RUSTUP_HOME` / `CARGO_HOME` 未隔离，「目标装了但装坏」仍验不到。

- **分段对账的容差能调了，报表自己报「本趟见证最大偏差」**（第九十七批）：`drill` 的对账表把「几何该看见的进出」与「产品见证里真写的行」按时间配成对，尺子是写死的 50 ms（沿用 `cursor::DEFAULT_SKEW_MS`），来源只有 Linux 假探针与构造见证。真机上产品那一侧由消息驱动，比 25 ms 采样网格晚半拍到一拍是常态 —— 50 ms 够不够没人知道，而表头原先也不写这张表按哪把尺量的：给小了整张表天天「差」（人就不看了），给大了「对齐」不再说明什么，读者还无从判断是哪种。现在 `drill --tol <ms>`，区间 1…1000、默认 50（0 等于要求两拍落在同一毫秒；1000 已到段间沉降 `SEG_GAP_MS = 1500` 那一档，配出来的对齐不再有意义），越界与非数字都 rc 9 并把两端理由与沉降值一起打出来；`Recon` 多一个 `tol_ms` 写进表头，表尾补「容差只影响配对、不改时刻」；新增 `Recon::widest()`（对齐的段里最大的 `max_skew_ms`）与表尾那一行「本趟见证最大偏差 N ms」—— 这是「容差该定多少」手上唯一能拿到的实测值，一段都没对上时它不写，不让 0 ms 冒充「很准」。容差只交给 `cursor::cross_check` 定配对，几何期望与见证行的时刻一条不改（单测逐项比对过两侧 `expected` / `seen` / 段窗口）。默认值本身没动：拿到真机数据前改默认值等于用猜测替换猜测。Linux 分支（不产拍也不产表）也把「分段对账会用容差 N ms」打进那句话，开关在云主机上就能看见生效。

- **清单能表达「删文件」了**（第九十六批）：清单原先只有 `files`（加 / 改，带内容）。删掉的文件在分支上没有 blob，`make_manifest.py` 按 `diff --name-only` 取路径后到分支上 `ls-tree`，第一步就 assert 掉 —— 删除写不进清单，预演闸也没有可验的对象；以前没暴露，是因为每一批都只加改。现在 step 里多一支 `dels: [{path, mode, sha}]`，`sha` 是 base 里被删掉的那个 blob（Git Data API 删文件靠在 `POST /git/trees` 里给该 path 一条 `sha: null`，所以清单只记「原本是哪一份」，不记内容）；生成侧改 `diff --name-status --no-renames`，A/M/T 进 `files`、D 进 `dels`。生成器原先只在 `isle-push/` 下、没版本化，而 `dels` 的语义就在它里面 —— 正本搬进 `tools/qa/make_manifest.py`（`REPO` 由 `__file__` 推、`ISLE_REPO` 可覆盖），`isle-push/` 留一份 `runpy` 薄壳指向正本。预演闸四件事：结构（path 合法、同一步内不重复、与 `files` 不重叠、mode 白名单、sha 40 位）、base 底稿（要删的东西在 base 树里必须真有、且 mode + sha 就是清单说的那一份 —— 对不上只有两种来源：清单看的是另一棵 base，或生成之后那个文件又改过）、落树后必须真没了、整树复算照旧。**带删除的清单默认判红**：`apply-merges.ps1` 只按 `files` 建树，不认 `dels` 就静默成「什么都没删」，推上去的树跟这里验过的差一条删除 —— 而这道闸存在的理由正是掐这个；只验不推要显式加 `--allow-dels`，这是临时互锁，PS1 学会 `dels` 之后该撤掉。负控 15 → 21 条：16 清单说删而目标树里还留着它 / 17 删 base 里没有的 / 18 删的不是那一份 / 19 同一路径既写又删 / 20 带删除默认不放行 / 21 正向「真删一条、树也对，必须绿」（只有红没有绿，删除表达可能根本不会绿）。**造负控的过程里照出本轮自己的一处缺陷**：`apply_step` 里 `for path, _mode, _sha in dels` 解的是清单里的 dict，迭代拿到的是键名，`path` 成了字面量 `"path"`，`work / "path"` 不存在、`if dst.exists()` 恒假，一条删除静默不落 —— 第 16 条该红没红（`rc=0` + `OK 7 文件 / 删 1`）、第 21 条该绿没绿（`多 README.md`）一起把它照出来；修法是把 `check_dels` 核过的元组当参数传进 `apply_step`，与 `files` 同一口径。

- **预演闸的两条「环境不全」判红补负控**（第九十五批）：`--gate` 里的 msvc 两步在目标没装 / 没有 rustup 时按名判红（`msvc(目标未装)` / `msvc(缺 rustup)`），自第八十四批起这两条分支一次没被负控覆盖过 —— 造不出来就等于「环境不全」这句话是纸面的，真机上碰到只能看见一片红，分不清是自己写坏了还是机器缺东西。造法是换工具链：门禁子进程 PATH 前面挂 `$HOME/.cargo/bin`，把 `HOME` 指到临时目录，换掉的正是五步会用的那一套。第 14 条假 `rustup` 只报 `x86_64-unknown-linux-gnu`（要求 rc=4 且点名 `msvc(目标未装)`），第 15 条假 HOME 的 `.cargo/bin` 空着、PATH 里所有 `.cargo/bin` 擦掉（要求 rc=4 且点名 `msvc(缺 rustup)`，并不许出现「清单文件读不到」）。**造的过程里两处都真红了，但红的名不对**：① `rustup` 根本不在时 `subprocess.run` 抛 `FileNotFoundError`、不走退出码，异常穿到 `main` 的 `except FileNotFoundError` 兜底，报成「清单文件读不到：'rustup'」rc 2 ——「缺 rustup」这条分支永远走不到，人看见的是「清单坏了」，会去查清单；② 探测那次不带 `env`，看的是调用者 PATH，而 cargo 五步看 `run_gate` 里挂过 `~/.cargo/bin` 的那份，两边不是一个 rustup，探测结论管不住真正跑的两步。修法：`msvc_target_installed` 自己接住 `OSError` 返 `None`；抽出 `gate_env(target_dir)` 一处算，探测与五步共用。负控 13 → 15 条，全量 15 pass / 0 fail。
- **③ 的演练产物收进一个证据目录**（第九十四批）：`drill` 一趟四份产物各写一个路径（外加 `--script-out`），真机跑完拷回来得靠人记哪份是哪份；出口是空文件时还被静默跳过，「少一个文件」与「本来就不产这个」长得一样。给 `--evidence-dir` 就全进这一个目录、按固定名字摆好：`script.txt`（这一趟真跑的那份脚本，人手写或现场生成都算）/ `beats.txt` / `windows.txt` / `timing.txt` / `report.txt`（`Drill::report()` 全文，含分段对账）/ `index.txt`（件数、各自字节与说明、缺件原因）。该有而没有的单列 `missing` 并写清原因，一件不缺写「缺件：无」；清单最后写，中途失败（盘满、没权限）时目录里只有少文件，不会留一份「说全都有」的清单。与三个出口二选一：同时给 rc 9，`--script-out` 与目录重复也给 rc 9 —— 同一份产物写两处，拷回来就分不清哪份是这一趟的。Linux 上不产拍 / 窗口 / 采样 / 报表、也就不写清单（写满「缺件」只会骗人），但目录与 `script.txt` 真写，先把「目录可写 + 脚本正文」这一手验掉。
- **③ 的分段对账**（第九十三批）：`check h` 只回答「这一趟过不过」，回答不了「差在哪一段」—— ③ 的四段里有一段没对上，判据给的都是同一句「未核实」，人在真机边上分不清是展开没进来、收回没出去、短暂划出那一下没采到，还是岛压根没收到。`drill` 在回读自检之后多打一张分段对账表：每段三样 —— 几何按段序推出来的进出（绝对毫秒）、见证落在这段窗口里的行（右开，与 `compose` 同一套边界，同一行不会被两段各算一次）、两边按 50 ms 容差配对（与 `cursor --product-hover` 同一个默认值）；「对齐」报对数与最大偏差，「差」把几何几条、见证几条、缺哪一条列全，合计一句「N 段里几对齐几差」。同批把**段首状态**从上一段带过来：`cursor` 新增 `crossings_from`（段首状态由外面给）与 `end_inside`（一段走完在不在岛内），孤立口径 `crossings` 原样不动 —— 上一段把指针留在岛心时，这一段的 `enter@段首` 产品那边没有发生转换、一行都不会写，按孤立口径算会凭空多一条，表上「第一段就对不上」，真正差的那一段反而被淹。第一段的状态无从得知，按「开跑前指针不在岛上」起算并把这条假设写进表头；没给 `--rect`时明说「跳过」及原因，不留空表让人误以为四段都对上。判定仍只有 `check h` 一份，这张表不进退出码。
- **③ 的演练不再要求手写脚本**（第九十二批）：上一批把「矩形 + 段名 → 脚本」做成了 `script`，可 `drill` 仍强要 `--script` —— 真机上得先跑一条命令生成文件、再跑一条命令吃它，中间多一个要人管路径的文件；`--script` 与 `--rect`/`--segs` 同时挂在命令行上时更说不清「真跑的是哪一份」，证据会挂错脚本。`drill` 的脚本来源改成二选一：给了 `--script` 走原路，没给就按 `--rect` + `--segs`（+ `--base` / `--park`）现场生成，走的是同一个 `script::generate`，不复制算术。新增 `drill::Origin`（`Text` / `Rect`）与 `resolve`，`Resolved` 带回生成的那份正文；`--script-out` 把它写下来 —— 真机出了问题，人得能拿回当初跑的脚本。两支混用（`--script` 配 `--segs` / `--base` / `--park` / `--script-out`）一律 rc 9 当场拒，不静默挑一方；`base=0`、段名重复 / 不认识、rect 三个数则照 `script` 的原话退回，不顺手修。`--rect` 在两处都用得上（推坐标、清场时把指针挪到岛外），所以现场生成那一路天然带着清场条件，不会出现「脚本有了、清场跳过」。
- **③ 的路径脚本生成器**（第九十一批）：③ 的入口一直是一份手写脚本 —— `cursor` 要 `seg/base/t/x/y` 五个键、`collect` 要 `base=` 非零、`drill` 要段名认得且段间在绝对刻度上不重叠，而「岛在哪个像素、静息宽多少、下一段的 `base` 从哪个数起」全要人算。算错不报错：脚本语法全对，跑出来只是「宽度没怎么变」，判据给未核实 —— 与产品缺陷在证据上分不开。新增 `verify_rig::script`（`Geometry` / `Park` / `points` / `paths` / `Script` / `generate`，16 条单测）与 CLI `verify-rig script --rect x,y,w,h [--segs …] [--base 1000] [--park left|right] [--out …]`：坐标只由矩形推（岛心 `(x+w/2, y+h/2)`，停车点 x±240；左边出屏自动换右边，硬要 `left` 而左边出屏直接报错，不悄悄改边）；时刻只由段长推（每段 `t=0` 起、段间 1500 ms 沉降；展开 800 / 收回 1700 / 划过 80 / 短暂划出 40 —— 各留出不卡在门槛上的余量）；生成即自检，正文过不了 `parse_paths` + `collect::plan` 就报错不出货。默认段序 `expand → collapse → sweep → blip`（`sweep` 要静息态所以排在 `collapse` 之后，`blip` 自己前半段就在展开）。同批改掉一处口径：收回段原先「进场 100 ms 就离岛」，几何算出岛压根没展开（段内只停 29 ms < 悬停门槛 200），宽度始终 192，「收回到 192」是没东西可收的假绿；现在先停 800 ms 再走，单测钉住「离岛时刻 ≥ 展开预算」。
- **③ 的一键演练**（第八十九批）：采集器只做到「采完落两个文件」，后面 `compose` → 读见证 → `check h` 还得人串三遍命令，而每个环节失败在产物上都一样：一句「未核实」—— 真机上分不清是光标没动、见证没写、窗口写错，还是岛没收回去。新增 `verify_rig::drill`（`rebase` / `Inputs` / `run` / `Stage` / `State` / `Note` / `Drill` / `settle` / `readback`，13 条单测）与 CLI `verify-rig drill --script … --hover-log … --beats-out … --windows-out … --timing-out … [--rect …] [--period 25] [--lead 1500] {批准开关}`：① `rebase` 把脚本里会过期的绝对 `base=` 整体平移到「现在 + `--lead`」，段间隔一个不改（手写绝对毫秒注定在切桌面的那几分钟里过期）；② 调同一批的 `collect::plan` / `run` 采集，口径不复制；③ 采完把指针挪到岛体下方（`--rect` 下缘 + 40 px）、等 800 ms 量一次静息宽，回到 192 才算收干净 —— **采集中止也走这一步**，中止不等于桌面干净；④ 回读自检：拍数 = 时间表、时刻单调、窗口与编表一致，读不回去说明采集器自己有 bug；⑤ 见证按 `[from, to)` 过滤并报 enter / leave 行数，零行明说「判官会判未核实」；⑥ 合成后交 `check h` 同一套判定打表，不另立口径。阶段三态 `过` / `跳过` / `不过`，失败与跳过分开记账，报表末行点明卡在哪一步、桌面被留在什么状态。同批修掉一处：缺 `base=` 的段会被 `rebase` 顺手「修」成「从 target 起」，等于把「没写」当「零点」—— 多段脚本里那个 0 会把段间隔算错几千毫秒、声明的窗口跟着错，而错误方向看不出来；守门挪进 `rebase` 直接拒并点名段名。
- **③ 采集器的本体**（第八十八批）：判定层、见证、换算、几何对账都在，缺的一直是「谁去动光标」—— 没有代码按 25 ms 量宽、也没有 `WM_MOUSELEAVE` 的来源。新增 `verify_rig::collect`（`plan` / `Probe` / `run` / `render_beats` / `render_windows`，13 条单测）与 CLI `verify-rig collect --script … --beats-out … --windows-out … --period 25 {批准开关}`：脚本路径与周期编成绝对刻度动作表（`Move` / `Sample`，同一毫秒先挪再采，移动取脚本拐点 ∪ 采样网格、位置取与 `crossings` 同一份折线插值），用可注入的 `Probe`（挪 / 量 / 读钟）执行，落宽度拍与段窗口两份文本 —— 正是 `compose` 与 `check h` 的输入。`t=` 取真钟不取计划表；某动作迟到超过两拍（50 ms）中止且一个文件都不写，`Summary` 报最大迟到与迟到动作数。`DesktopProbe`（`#[cfg(windows)]`）`SetCursorPos` + `GetWindowRect` + `GetTickCount64`，CLI 先 `dpi_aware()`（不声明 DPI 感知，`SetCursorPos` 拿到的是缩放过的虚拟坐标）。同批修掉 `parse_paths` 按 `t` 判段重叠：每段各带 `base`，两段都从 `t=0` 起是正常写法，旧口径会把这种脚本判成重叠，改按 `base+t` 的绝对刻度。
- **③ 采集器的指针那一半**（第八十七批）：③ 的判断层、见证、换算都齐了，缺的是「谁去动光标」—— 没有脚本能驱动真光标并按 25 ms 量宽，`WM_MOUSELEAVE` 又造不出来。新增 `verify_rig::cursor`（`parse_paths` / `Rect` / `crossings` / `product_relative` / `cross_check`，19 条单测）与 CLI `verify-rig cursor --script … --rect … [--product-hover …] [--tol 50]`：脚本化的指针路径按岛体矩形逐毫秒算成「按几何该看见哪几个 enter / leave」，再与产品 `ISLED_HOVER_LOG` 对账；对不上判未核实（rc 3），因为「指针没送进窗口」与「岛没收到」在采集器这一层分不出来。几何算出来的行禁止喂 `compose` 合成采样文件 —— 那会把「采集器认为指针进去了」冒充成「岛看见了」。
- **③ 采集器的换算那一半**（第八十六批）：产品与宽度采样器写的都是绝对毫秒，采样文件的 `t=` 是段内相对（u32，机器连开 49 天会溢出），换算原本只能靠人手抄 —— 抄错一个数，`sweep` 会把「快速划过把岛撑开了」判成通过。新增 `verify_rig::compose`（`parse_beats` / `parse_windows` / `compose`）与 CLI `verify-rig compose --beats … --hover-log … --windows … --out …`：三路文本严格解析，窗口左闭右开、重叠报错、倒序照时间重排、段名不许重复；窗口外的拍与见证丢弃并计数，缺见证不补造，不按宽度曲线猜段界。

**这一路修掉的真缺陷**（都有真机或单测依据）

- 重叠 IO 同步完成时完成事件残留，导致下一轮读成"写在等"→ 断言炸（`Op::result` 清事件）。
- 真 Windows 上 `DisconnectNamedPipe` 后客户端 `ReadFile` 给 `233`（`ERROR_PIPE_NOT_CONNECTED`），原码当真错上报 → 归口成 `Closed`。
- `verify-rig` 项名解析只滤选项名不滤选项值，`--transport-log /tmp/x` 把路径当项名 → rc 9。
- 两个时序预算漏算悬停/离开门槛。
- 媒体对账取「媒体日志最后一行」而不是「快照时刻及之前那一行」—— 离线判读时快照之后日志还在写心跳，换一次歌就误判 FAIL。
- 传输对账「点后有没有反应」扫的是点后所有行、不设时间上限 —— 按下 toggle 没反应、两分钟后歌单自己换了一首，旧码把它算成这次点出来的反应，② 于是永远绿（第八十三批收窄到 `t + REACTION_MS`）。
- 无线的显示三态把「一块无线网卡都没有」与「枚举失败」并成 `—`，于是 ④ 那条「台式机写 — 而不是断」的判据在离线判读里根本无法区分（第七十八批把探测入口公开，快照侧分出 `no-adapter`）。

**验证到什么程度**

- Linux：`cargo test --workspace` **992 passed / 0 failed**（34 target；第七十三批 805、第七十四批 813、第七十五批 820、第七十七批 839、第七十八批 862、第七十九批 873、第八十二批 878、第八十三批 886、第八十五批 897、第八十六批 910、第八十七批 929、第八十八批 943、第八十九批 956、第九十一批 972、第九十二批 978、第九十三批 985、第九十四批 989、第九十七批 992；`verify-rig` 110 → 117 → 126 → 131 → 139 → 140 → 153 → 172 → 186 → 199 → 215 → 221 → 228 → 232 → 235，`isled` 7 → 8，`isle-core system_readout` 13，`isle-core appearance_feed` 11）；`cargo fmt --all -- --check` 绿；host clippy 绿。`verify-rig check m` 用构造的媒体/快照两份文件在 Linux 上真跑过七种输入：PASS（满覆盖三行）/ 曲名不符 FAIL / 行龄过期未核实 / 次序反了未核实 / 不给快照退 3 / **单拍对上但覆盖没跑全未核实（rc 3，点名缺暂停、切歌、直播流）** / **满覆盖三行 PASS（rc 0）**。
- `verify-rig check d` 同法在 Linux 上真跑过七种输入：PASS / 电量不符 FAIL / 行龄过期未核实 / 读数行晚于快照未核实 / 快照写 `no-adapter` 而屏上画「连」FAIL / 内存超容差 FAIL / 不给快照退 3（缺批准开关）。
- `verify-rig check t` 同法在 Linux 上真跑过三种输入：三手各按一回且都有反应 PASS（rc 0，`② 覆盖：toggle 按 1 手（接受 1 / 有反应 1）…`）/ 只按 toggle 判未核实（rc 3，点名缺 prev、next）/ 观察窗之后才换歌判 FAIL（rc 4）。
- 推前预演闸（第八十四批起）：`tools/qa/manifest_preview.py --gate` 跑五步 —— fmt / host clippy / test / msvc clippy / msvc check，msvc 目标没装判红、不静默跳过；本批清单在闸里 2m21s 全绿，负控用一处只在 msvc 可见的类型错换来 rc 4。**第九十批补上第十二条之外的那一反面**：`manifest_preview_negctl.sh` 原先 12 条负控全不带 `--gate`，验的都是「清单被改坏了」——「门禁真红了、闸会不会照样返 0」没人验过，而它的后果最重（清单一致，`OK` 念到底）。新增第 13 条：从 base 树挑一个被编译的 `crates/*/src/lib.rs`，追加一行没闭合的括号并重算 blob sha 与目标树，让清单自身完全自洽；先不带 `--gate` 跑（须绿，排除「清单坏了」）再带 `--gate` 跑（须 rc=4 且点名 `gate 红`）。实测 13 条负控 13 pass / 0 fail，整轮 28.9 s（热 target），第 13 条五步全红：fmt 1.4 s / clippy 4.9 s / test 8.6 s / msvc-clippy 4.0 s / msvc-check 3.0 s，`CARGO_TARGET_DIR` 由 `NEGCTL_TARGET_DIR` 指。当时写明盖不到两处：`msvc 目标未装` / `缺 rustup` 两个 rc=4 分支无负控；造的是「编译不过」，不是「编译过但测试红」。**第九十五批把前一处补上**：假 `HOME` 换工具链造出两个分支（第 14、15 条），同时照出两处真缺陷（缺 rustup 抛 `FileNotFoundError` 被兜成「清单文件读不到」rc 2、探测与 cargo 五步各看一个 rustup），修后全量 **15 pass / 0 fail**；「编译过但测试红」那条仍没造。**第九十六批补上删除表达那一支**：负控 15 → **21 pass / 0 fail**（整轮 38.4 s，基线 `OK 7 文件 / base 3f2c1ba6 / 树 1 步复算一致`），并真造过一份删除清单（本地 fixture 分支加一个临时文件再删掉，`清单 0 文件 / 1 删除`、`落树复算 7824bd5b == 清单 7824bd5b（含删 1）`，7824bd5b 就是 `3f2c1ba` 的树）；`apply-merges.ps1` 侧还没写过 `dels`，带删除的清单目前只能验不能推（未核实）。**第九十八批补上门禁五步的判红分支**：假 `HOME` 里的 cargo 垫片让某一步失败，第 22–26 条验「红的是哪一步 / 五个名字是否都在 / 五次 argv 是否逐字 / 没有 cargo 时是否报 `gate(缺 cargo)` / 只 msvc 那步红时点名对不对」，负控 21 → **26 pass / 0 fail**（整轮 44.7 s）；顺带照出「缺 cargo 被兜成清单文件读不到 rc 2」并修。
- `verify-rig compose` 在 Linux 上真跑过：50 拍 + 6 行见证 + 4 个窗口合成后 `check h` 四段全 PASS（rc 0）；三条负控 —— 划过缺 `leave` 判未核实（rc 3）、划过一拍被撑到 300 px 判 FAIL（rc 4）、`leave` 挪出窗口判未核实且附注记「1 行见证落在窗口之外」。
- `verify-rig collect` 在 Linux 上只能解计划：两段脚本打出「计划：2 段 / 挪光标 26 次 / 采 23 拍 / 5000…9520 绝对毫秒（共 4520 ms）」后报「这一台不是 Windows：没有 SetCursorPos」rc 2；负控五种 —— 缺参数 rc 9、时间倒退 rc 2、缺 `base=` rc 2、周期越界 rc 2、读不到脚本 rc 2。`SetCursorPos` 那一手一次没在真桌面跑过（红线：用户批准前不动光标），Windows 上 `collect` 的迟到量级未核实。
- `verify-rig drill` 在 Linux 上只能干跑到编表：两段脚本打出「计划已解出并校验过（2 段 / 挪光标 26 次 / 采 23 拍 / 1500…6020）」后 rc 2 并点明「Linux 上不读真钟，这两个绝对毫秒只做结构校验」；八条负控 —— 缺参数 rc 9、`--rect 1,2,3` rc 2（「矩形要四个数」）、`--period 2` rc 2（「采样周期 2 ms 越界」）、`--lead abc` rc 9、段只有一个点 rc 2、缺 `base=` rc 2（点名 `expand`，且一次没动光标）、脚本不存在 rc 2、见证文件不存在先告警「当作没有见证」再往下走。尾链在真 CLI 上串通：21 拍（enter@10）→ `compose` 写出采样文本 → `check h` 打出「展开：PASS 判据满足 / 21 拍（t=0…500），见证 [enter@10]」，整体 UNVERIFIED 只因为这一次只有 expand 一段。**第九十二批起 `--script` 可以不给**：`drill --rect 864,0,192,36 --script-out gen.txt` 现场生成 643 B 脚本、打出 4 段 1000…9880（共 8880 ms）、岛心 (960,18)、停车侧 left (624) 与 8 条几何预告，计划「挪光标 183 次 / 采 176 拍」，rc 2 点名「这一台不是 Windows」；与 `script --rect 864,0,192,36 --out s.txt` 的产物 `cmp` **逐字节一致**；九条负控 —— `--script` 与 `--rect` 混用 rc 9、只给 `--segs` 没 `--rect` rc 9、段名不认识 / 重复 rc 2、`--base 0` rc 2、`--park middle` rc 9、rect 三个数 rc 2、`--script` 配 `--script-out` rc 9、脚本不存在 rc 2、见证不存在先告警再跑 rc 2。**第九十三批起报表多一张分段对账表**：`drill` 在回读之后按段序把几何往来与落在这段窗口里的见证配起来，一段一行，「差」的点名到具体哪条 `enter@` / `leave@` 缺了；段首状态从上一段带过来，孤立口径多出来的那条 `enter@段首`不再算进去。Linux 上用假探针把七步整条链跑通（四段 0 对齐 / 4 差，每段都点名），另一条两段用例经一次性 `examples/recon_dump.rs` 打出真表核过格式：`对齐 expand（1000…1800）：1 条全对上，最大偏差 0 ms` / `差   collapse（3300…5000）：几何 1 条 [leave@4129]、见证 0 条 [无]`。这张表在真机上还没打过，50 ms 容差与真机见证延迟是否匹配同样待验。**第九十七批起容差可调**：`drill --tol <ms>`（1…1000，默认仍是 50），表头写明这一趟用的容差，表尾补一行「本趟见证最大偏差 N ms」，Linux 上真跑过 `--tol 80` / `--tol 1`（rc 2，报出「会用容差 N ms」）与四条 CLI 负控（0 / 1001 / 非数字 rc 9，两端都收）；真机第一趟就能拿「最大偏差」跟容差比一比。**第九十四批起产物收进一个 `--evidence-dir`**：固定六件（`script.txt` / `beats.txt` / `windows.txt` / `timing.txt` / `report.txt` / `index.txt` 清单），缺件点名不静默；Linux 真跑只落 `script.txt`（643 B，与 `script --rect … --out` 逐字节一致），四条负控（缺出口 9 / 目录+拍 9 / 目录+`--script-out` 9 / 目录写不了 2）。`SetCursorPos` 那一手、`--script-out` 与 `--evidence-dir` 的真机落盘、清场 800 ms 的沉降都要真机才能回答。
- `verify-rig cursor` 在 Linux 上真跑过：两段脚本（sweep 0→80 ms、expand 100→540 ms，岛体矩形 `1040,0,192,36`）几何见证 `enter@36 leave@46` / `enter@136`，与构造的产品见证对账全一致（rc 0，`合计：对账一致 3 对（最大偏差 9 ms）`）；四条负控 —— 产品静默判未核实（rc 3，点名「几何该看见 2 条，产品没写」）、矩形给错判未核实（rc 3，点名「产品写了 2 条，几何里没有」）、脚本时间倒退 rc 2、缺参数 rc 9。真跑顺带逮到 `product_relative` 的窗口只到段尾、会把上一段落在 44 ms 的行搬进下一段，已改成 `[段首, 段尾]`。第八十八批把折线插值抽成 `cursor::point_at`（几何与采集器共用一份），19 条旧单测仍按原期望毫秒通过，`crossings` 结果未变。
- Windows 目标：`cargo clippy` / `cargo check --all-targets` 绿（`x86_64-pc-windows-msvc`）；真机跑过的只有 CI 的 `windows-build`（最近一次 `run 50666460206` 双绿，落在 `ed31aac8`）。
- 未验：亮度滤波那条链只在 Linux 仿真里跑过——真机上 `on_tick` 走滤波后的切换时刻、`on_reload` 的 `retune`、τ 调大调小后的实际观感都没取；`--dump-readout` 一次没在 Windows 上跑过（`wireless_adapters` 只是改名公开）；`--dump-media` 一次没在 Windows 上跑过（`snapshot()` 自取 COM apartment 是读代码、没实测），快照与媒体日志的 `t=` 同源也没有真机对过；A–D 四条真机判据一条没跑；日志轮转没在真机上跑过（启动那次按份数排、10 MB 时运行中真切、NTFS 上 `rename` 撞占用的退化路径、每行一次 `metadata` 的开销）（`isled.log.1` 是否真按份数排、NTFS 上 `rename` 撞占用时的降级路径）；`verify-rig` 整体没在 Windows 链接运行过；① 一次真数据没吃过；内核 IPC 线程没在真机起过；`verify-rig collect` / `drill` 的 `SetCursorPos` 那一手一次没在真桌面跑过（批准前不动光标），它们产的拍与窗口喂 `compose` → `check h` 只在假探针单测（加 Linux 尾部 CLI）里串通过；Windows 上的迟到量级、`--lead 1500 ms` 够不够、清场 800 ms 的沉降够不够，都未核实。

## 版本纪律

1. 合进 main 的功能批次，改动 `docs/进度.md` §4 台账；**只有**要发版时才动 `Cargo.toml` 的 `version`，并同步 `ci.yml` 的 `VERSION` 与 `tools/package.ps1` 的默认值（三处必须一致，否则 zip 名与 tag 名会错位）。
2. tag 一律 `v<version>`，且只打在 main 的历史提交上（`v0.0.5` 打在了 main 之外的分叉上，就是它变成孤儿包的原因）。
3. 打 tag 前 main 的 CI 必须双绿；打 tag 后看 Release job 是否真的挂了 zip（`gh release view v<version> --json assets`），不能只看 tag 存在。
