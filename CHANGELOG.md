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

- Linux：`cargo test --workspace` **972 passed / 0 failed**（34 target；第七十三批 805、第七十四批 813、第七十五批 820、第七十七批 839、第七十八批 862、第七十九批 873、第八十二批 878、第八十三批 886、第八十五批 897、第八十六批 910、第八十七批 929、第八十八批 943、第八十九批 956、第九十一批 972；`verify-rig` 110 → 117 → 126 → 131 → 139 → 140 → 153 → 172 → 186 → 199 → 215，`isled` 7 → 8，`isle-core system_readout` 13，`isle-core appearance_feed` 11）；`cargo fmt --all -- --check` 绿；host clippy 绿。`verify-rig check m` 用构造的媒体/快照两份文件在 Linux 上真跑过七种输入：PASS（满覆盖三行）/ 曲名不符 FAIL / 行龄过期未核实 / 次序反了未核实 / 不给快照退 3 / **单拍对上但覆盖没跑全未核实（rc 3，点名缺暂停、切歌、直播流）** / **满覆盖三行 PASS（rc 0）**。
- `verify-rig check d` 同法在 Linux 上真跑过七种输入：PASS / 电量不符 FAIL / 行龄过期未核实 / 读数行晚于快照未核实 / 快照写 `no-adapter` 而屏上画「连」FAIL / 内存超容差 FAIL / 不给快照退 3（缺批准开关）。
- `verify-rig check t` 同法在 Linux 上真跑过三种输入：三手各按一回且都有反应 PASS（rc 0，`② 覆盖：toggle 按 1 手（接受 1 / 有反应 1）…`）/ 只按 toggle 判未核实（rc 3，点名缺 prev、next）/ 观察窗之后才换歌判 FAIL（rc 4）。
- 推前预演闸（第八十四批起）：`tools/qa/manifest_preview.py --gate` 跑五步 —— fmt / host clippy / test / msvc clippy / msvc check，msvc 目标没装判红、不静默跳过；本批清单在闸里 2m21s 全绿，负控用一处只在 msvc 可见的类型错换来 rc 4。**第九十批补上第十二条之外的那一反面**：`manifest_preview_negctl.sh` 原先 12 条负控全不带 `--gate`，验的都是「清单被改坏了」——「门禁真红了、闸会不会照样返 0」没人验过，而它的后果最重（清单一致，`OK` 念到底）。新增第 13 条：从 base 树挑一个被编译的 `crates/*/src/lib.rs`，追加一行没闭合的括号并重算 blob sha 与目标树，让清单自身完全自洽；先不带 `--gate` 跑（须绿，排除「清单坏了」）再带 `--gate` 跑（须 rc=4 且点名 `gate 红`）。实测 13 条负控 13 pass / 0 fail，整轮 28.9 s（热 target），第 13 条五步全红：fmt 1.4 s / clippy 4.9 s / test 8.6 s / msvc-clippy 4.0 s / msvc-check 3.0 s，`CARGO_TARGET_DIR` 由 `NEGCTL_TARGET_DIR` 指。盖不到的两处写明：`msvc 目标未装` / `缺 rustup` 两个 rc=4 分支无负控；造的是「编译不过」，不是「编译过但测试红」。
- `verify-rig compose` 在 Linux 上真跑过：50 拍 + 6 行见证 + 4 个窗口合成后 `check h` 四段全 PASS（rc 0）；三条负控 —— 划过缺 `leave` 判未核实（rc 3）、划过一拍被撑到 300 px 判 FAIL（rc 4）、`leave` 挪出窗口判未核实且附注记「1 行见证落在窗口之外」。
- `verify-rig collect` 在 Linux 上只能解计划：两段脚本打出「计划：2 段 / 挪光标 26 次 / 采 23 拍 / 5000…9520 绝对毫秒（共 4520 ms）」后报「这一台不是 Windows：没有 SetCursorPos」rc 2；负控五种 —— 缺参数 rc 9、时间倒退 rc 2、缺 `base=` rc 2、周期越界 rc 2、读不到脚本 rc 2。`SetCursorPos` 那一手一次没在真桌面跑过（红线：用户批准前不动光标），Windows 上 `collect` 的迟到量级未核实。
- `verify-rig drill` 在 Linux 上只能干跑到编表：两段脚本打出「计划已解出并校验过（2 段 / 挪光标 26 次 / 采 23 拍 / 1500…6020）」后 rc 2 并点明「Linux 上不读真钟，这两个绝对毫秒只做结构校验」；八条负控 —— 缺参数 rc 9、`--rect 1,2,3` rc 2（「矩形要四个数」）、`--period 2` rc 2（「采样周期 2 ms 越界」）、`--lead abc` rc 9、段只有一个点 rc 2、缺 `base=` rc 2（点名 `expand`，且一次没动光标）、脚本不存在 rc 2、见证文件不存在先告警「当作没有见证」再往下走。尾链在真 CLI 上串通：21 拍（enter@10）→ `compose` 写出采样文本 → `check h` 打出「展开：PASS 判据满足 / 21 拍（t=0…500），见证 [enter@10]」，整体 UNVERIFIED 只因为这一次只有 expand 一段。`SetCursorPos` 那一手与清场 800 ms 的沉降都要真机才能回答。
- `verify-rig cursor` 在 Linux 上真跑过：两段脚本（sweep 0→80 ms、expand 100→540 ms，岛体矩形 `1040,0,192,36`）几何见证 `enter@36 leave@46` / `enter@136`，与构造的产品见证对账全一致（rc 0，`合计：对账一致 3 对（最大偏差 9 ms）`）；四条负控 —— 产品静默判未核实（rc 3，点名「几何该看见 2 条，产品没写」）、矩形给错判未核实（rc 3，点名「产品写了 2 条，几何里没有」）、脚本时间倒退 rc 2、缺参数 rc 9。真跑顺带逮到 `product_relative` 的窗口只到段尾、会把上一段落在 44 ms 的行搬进下一段，已改成 `[段首, 段尾]`。第八十八批把折线插值抽成 `cursor::point_at`（几何与采集器共用一份），19 条旧单测仍按原期望毫秒通过，`crossings` 结果未变。
- Windows 目标：`cargo clippy` / `cargo check --all-targets` 绿（`x86_64-pc-windows-msvc`）；真机跑过的只有 CI 的 `windows-build`（最近一次 `run 50666460206` 双绿，落在 `ed31aac8`）。
- 未验：亮度滤波那条链只在 Linux 仿真里跑过——真机上 `on_tick` 走滤波后的切换时刻、`on_reload` 的 `retune`、τ 调大调小后的实际观感都没取；`--dump-readout` 一次没在 Windows 上跑过（`wireless_adapters` 只是改名公开）；`--dump-media` 一次没在 Windows 上跑过（`snapshot()` 自取 COM apartment 是读代码、没实测），快照与媒体日志的 `t=` 同源也没有真机对过；A–D 四条真机判据一条没跑；日志轮转没在真机上跑过（启动那次按份数排、10 MB 时运行中真切、NTFS 上 `rename` 撞占用的退化路径、每行一次 `metadata` 的开销）（`isled.log.1` 是否真按份数排、NTFS 上 `rename` 撞占用时的降级路径）；`verify-rig` 整体没在 Windows 链接运行过；① 一次真数据没吃过；内核 IPC 线程没在真机起过；`verify-rig collect` / `drill` 的 `SetCursorPos` 那一手一次没在真桌面跑过（批准前不动光标），它们产的拍与窗口喂 `compose` → `check h` 只在假探针单测（加 Linux 尾部 CLI）里串通过；Windows 上的迟到量级、`--lead 1500 ms` 够不够、清场 800 ms 的沉降够不够，都未核实。

## 版本纪律

1. 合进 main 的功能批次，改动 `docs/进度.md` §4 台账；**只有**要发版时才动 `Cargo.toml` 的 `version`，并同步 `ci.yml` 的 `VERSION` 与 `tools/package.ps1` 的默认值（三处必须一致，否则 zip 名与 tag 名会错位）。
2. tag 一律 `v<version>`，且只打在 main 的历史提交上（`v0.0.5` 打在了 main 之外的分叉上，就是它变成孤儿包的原因）。
3. 打 tag 前 main 的 CI 必须双绿；打 tag 后看 Release job 是否真的挂了 zip（`gh release view v<version> --json assets`），不能只看 tag 存在。
