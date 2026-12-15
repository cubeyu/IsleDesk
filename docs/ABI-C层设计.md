# IsleDesk C ABI 层设计

> 范围：`crates/isle-abi`（`[lib] name = "isledesk"`，`crate-type = ["cdylib", "staticlib", "rlib"]`）。
> 本文所有数字、枚举值、阈值只以 `crates/isle-abi/include/isledesk.h` 与 `crates/isle-abi/src/lib.rs` 里的 `pub const` 为准；两者与本文对不上就是缺陷，评审按缺陷处理，本文不另立口径。
> 读者：CTools（Rust + Tauri）、Tako 以及未来的 Go / Python 调用方，同时给本仓库维护者看边界与取舍。

## 1. 为什么要 C ABI

### 1.1 调用方现实

IsleDesk 本体是 Rust + Win32 原生 Dock（无 WebView、无 Go、无 C++）。对外开放能力时，第一批要接的是：

- **CTools**：Rust + Tauri 应用，需要在同一个进程内链接 Dock 的状态与配置能力，做美化工具侧的联动；
- **Tako**：Mac 风格复刻工具，同样是 Rust 侧集成；
- **Go / Python 调用方**：脚本、后台进程、其他语言写的小工具，未来可能通过动态库或静态库接入。

这些调用方与本层之间隔着不同的工具链、不同的语言运行时，有的还跑在不同编译器版本上。选型必须按"跨语言、跨编译器、跨版本都站得住"的标准来，而不是按 Rust 内部写起来顺手来。

### 1.2 Rust ABI 为什么不能直接导出

直接把 Rust 的 `pub fn` 挂成 `extern "C"` 看起来省事，但 Rust 类型本身**没有稳定的 C 布局**，跨边界会踩以下硬问题：

- **Rust ABI 不稳定**。`extern "Rust"` 调用约定随编译器版本调整，struct/enum 布局、enum discriminant 都没有冻结承诺；换一个 `rustc` 小版本就可能变。`extern "C"` 只固定了调用约定，并没有把 `Vec`、`String`、`Result`、`Option` 变成 C 布局。
- **集合类型没有 C 布局**。`Vec<T>` 是三指针堆结构、`String` 是 `Vec<u8>` 加容量、`Result<T,E>` / `Option<T>` 的判别位位置由编译器决定。把它们的指针或长度对直接交出去，调用方按自己理解的布局读，就是野指针。
- **panic 跨边界是未定义行为**。Rust panic 默认走 unwind；一旦 unwinding 穿过 FFI 边界进入 C/C++/Go 栈，行为是 UB，轻则栈损坏、重则直接终止进程。不能假设调用方愿意链接一个会 unwind 的动态库。
- **生命周期与释放责任模糊**。Rust 堆内存由 global allocator 管理；把内部 `&str`、`&[u8]` 指给调用方，谁释放、用哪套分配器释放，立刻变成扯皮。

### 1.3 三条路的取舍

| 路线 | 做法 | 优点 | 问题 | v0.1.0 结论 |
| --- | --- | --- | --- | --- |
| 导出 Rust ABI | cdylib 暴露 Rust 类型与 `extern "Rust"`，调用方也用 Rust | 内部复用最直接，类型可以全保留 | ABI 随编译器/版本漂移；非 Rust 语言无法消费；panic 照样穿边界 | 不选 |
| 进程间 IPC | 本层作为独立进程跑，调用方走命名管道 / 本地 socket / JSON-RPC | 语言无关、进程隔离、崩溃不拖垮调用方 | 多一个常驻进程、序列化与拷贝成本、状态要跨进程同步；第一批调用方都是同进程工具，为此付 IPC 税不划算 | 留给 v0.2+ 当备选 |
| **C ABI + 整数句柄** | 导出 `extern "C"` 纯 C 函数，句柄用 `u64` 整数，状态封在库内 | 调用约定固定、C/C++/Go/Python/Rust 都能接；可静态链接进 Tauri 侧；进程内调用、零拷贝；类型只在边界处降到基本整数 | 需要自己管句柄生命周期、错误码、panic 兜底 | **v0.1.0 选这条** |

### 1.4 v0.1.0 的定位

v0.1.0 是**进程内、零拷贝、可静态链接**的薄壳：调用方在自己进程里加载 `libisledesk`（静态库或动态库），拿到一个不透明整数句柄，通过少量函数读状态。不做跨进程、不做回调推送、不做配置热更新（这些进 v0.2 路线，见第 8 节）。

## 2. 导出面

### 2.1 第一批五个符号

契约固定名字，不多不少：

```c
#include <stdint.h>

uint32_t isledesk_version(void);
uint64_t isledesk_start(const char* config_json);             /* 0 = 失败，原因见 isledesk_last_error() */
int64_t  isledesk_query_state(uint64_t handle, uint32_t what); /* 成功返回 >=0 的值，失败返回负错误码 */
int32_t  isledesk_shutdown(uint64_t handle);                   /* ISLEDESK_OK 或负错误码 */
int32_t  isledesk_last_error(void);                            /* errno 风格：当前线程上一次 start 的错误码 */
```

| 函数 | 入参 | 返回 | 语义 |
| --- | --- | --- | --- |
| `isledesk_version` | 无 | `uint32_t`，编码见 §4.1 | 返回 ABI 契约版本，当前 `0x000100`。调用方应在加载后第一时间解码 major/minor/patch 做兼容判断 |
| `isledesk_start` | `config_json`：UTF-8 JSON 字符串，可为 `NULL` 或 `""`（走默认配置） | `u64` 句柄；`0` 表示失败，错误码用 `isledesk_last_error()` 取 | 解析配置、构造不可变会话、写入句柄表并返回新句柄。长度上限 1 MiB（1048576 字节） |
| `isledesk_query_state` | `handle`：句柄；`what`：查询枚举 1..4 | 成功为 `>=0` 的标量；失败为负错误码 | 句柄检查先于 `what` 检查。返回值语义见 §2.3 |
| `isledesk_shutdown` | `handle`：句柄 | `ISLEDESK_OK` 或负错误码 | 摘除会话、释放句柄；幂等但不静默，见 §3.4 |
| `isledesk_last_error` | 无 | `int32_t` 错误码 | thread-local，只反映**当前线程**上一次 `start` 的结果；成功的 `start` 会把它清零为 `ISLEDESK_OK` |

### 2.2 为什么单独有一个 `isledesk_last_error()`

`isledesk_start` 的返回类型是 `u64`，它要同时承担两件事：成功时返回句柄，失败时区分 `-2` 到 `-9` 这一串枚举错误码。一个返回值做不到"既装得下 `u64` 句柄，又带得下有符号错误码"。可选的出路有三条：

1. **改成 out 参数**：`int32_t isledesk_start(const char* cfg, uint64_t* out_handle)`，错误码走返回值，句柄走出参。这是 C API 常见写法，但 v0.1.0 的入参里本来就还没有 out 参数，第一批调用方都是同进程 Rust，为未来形态提前把签名撑开，反而增加理解成本。
2. **返回错误字符串**：用 `const char*` 把人读消息带出来。这违背本层"错误用枚举、不用字符串"的纪律（§5），而且字符串谁释放、编码是什么、线程安全吗，全都要额外约定。
3. **errno 风格辅助函数**：成功/失败由返回值本身判定（句柄非 0 / 为 0），失败原因放到一个 thread-local 的辅助查询函数里。

v0.1.0 选第 3 条：`isledesk_last_error()`。它是 errno 风格——错误状态存在调用线程的 thread-local 槽位里，`start` 失败时写入对应枚举，下一次成功 `start` 清零；不加字符串、不加 out 参数、不要求调用方分配缓冲区。

**v0.2 的演进方向（不破坏 v0.1.0 兼容）**：当后续函数需要同时返回"错误码 + 多个输出值"时，再引入 out 参数，形态例如：

```c
int32_t isledesk_start_v2(const char* config_json, uint64_t* out_handle);
```

旧的 `isledesk_start` 保留不删；新函数走新符号，`last_error` 作为兜底辅助继续存在。已经发布的 v0.1.0 符号签名一个字节都不改。

### 2.3 查询枚举与返回值

`isledesk_query_state` 的 `what` 取值：

| 名字 | 值 | 返回 |
| --- | --- | --- |
| `ISLEDESK_QUERY_LUMINANCE` | 1 | 当前亮度标量，千分比整数 `0..=1000`（1000 = 最亮/夜） |
| `ISLEDESK_QUERY_MATERIAL` | 2 | 材质枚举：1=liquid-glass，2=acrylic，3=neumorph，4=pixel |
| `ISLEDESK_QUERY_DOCK_EDGE` | 3 | 停靠边：1=bottom，2=top，3=left，4=right |
| `ISLEDESK_QUERY_VISIBLE` | 4 | 0 = 不显示，1 = 显示 |

未定义的 `what` 返回 `ISLEDESK_E_INVALID_QUERY`；坏句柄返回 `ISLEDESK_E_INVALID_HANDLE`。检查顺序固定：**先句柄、后 `what`**。所以 `isledesk_query_state(0, 999)` 拿到的是 `E_INVALID_HANDLE`，而不是 `E_INVALID_QUERY`——测试里钉死这条顺序。

## 3. 整数句柄的生命周期与并发约定

### 3.1 句柄表结构

会话不直接把 `Session` 指针交出去，库里维护一张全局句柄表：

- `static` 全局 `Mutex<HashMap<u64, Arc<Session>>>`，用 `LazyLock` 惰性初始化，不引第三方依赖；
- 旁边一个 `AtomicU64` 发号器；
- 调用方拿到的只是 `u64` 编号，永远拿不到内部 `Session` 的地址。

发号规则：

- 句柄从 1 开始，**单调递增，永不复用**；
- `0` 永远表示"无句柄"，任何拿到 0 的调用都按非法句柄处理；
- 同一进程可并存多个会话，句柄互不影响。

### 3.2 取会话的短锁约定

`query_state` 在锁内只做一件事：按句柄查出 `Arc<Session>` 并 `Arc::clone`，随即释放表锁；**出锁之后再读会话状态**。

理由是：表锁保护的是"句柄 → 会话"这张映射，不是会话内部数据。如果把会话字段也放在表锁保护下读，`shutdown` 就要等所有在途 `query` 读完，读写互相阻塞；先 `clone Arc` 把会话对象拎出来，表锁立刻释放，后续读取持有 `Arc` 引用，会话至少活到本次 `query` 返回。锁的持有时间压到最短。

### 3.3 v0.1.0 的不可变性与并发安全

v0.1.0 的 `Session` 是 **immutable**：材质、停靠边、可见性、亮度都在 `start` 时按配置定死，之后没有 setter。会话内部状态只读，`Arc` 多线程共享读天然没有数据竞争，不需要再给会话对象配一把独立锁。

并发语义：

- 多个线程可以同时对同一个合法句柄发 `query_state`，读到的是 start 时固化的那一份状态；
- `shutdown` 与 `query` 并发时，`query` 要么看到完整会话（返回 `OK` 加正数结果），要么拿到 `ISLEDESK_E_INVALID_HANDLE`；不允许崩溃，也不允许读到半初始化、半销毁的状态。

### 3.4 shutdown 的幂等性

`shutdown` 是**幂等但不静默**：

- 第一次对合法句柄调用：摘除映射、释放会话，返回 `ISLEDESK_OK`；
- 第二次起：该句柄已不在表里，返回 `ISLEDESK_E_INVALID_HANDLE`；
- shutdown 之后，该句柄上的所有 `query` 都返回 `E_INVALID_HANDLE`；
- 被关掉的句柄号永不复用，避免"新会话恰好分到旧号，调用方误操作到老对象"。

这里刻意没有把重复 `shutdown` 当成功返回：静默吞掉重复释放会掩盖调用方句柄管理的 bug。宁可第二次明确报 `E_INVALID_HANDLE`，让上层去查自己是不是放了两遍。

### 3.5 v0.2 加 setter 时的锁顺序规则

v0.2 计划引入 setter 与事件推送，那时 `Session` 会变成可变，需要给会话对象配独立锁。两条锁顺序必须写死，防止死锁：

1. **先拿表锁，再拿会话锁**：查表命中 → `clone Arc` → 出表锁 → 再进会话锁读/写；
2. **禁止反向加锁**：不允许先持有会话锁、再回头去拿表锁（例如会话内部回调里又去查句柄表）。

v0.1.0 没有会话锁，这条是给后续实现和评审留的硬规则，避免到时候两套锁交叉造成循环等待。

### 3.6 跨线程释放禁令

句柄的释放（`shutdown`）与创建（`start`）属于同一套所有权：**禁止跨线程释放**。

- 哪个线程 `start` 出来的句柄，生命周期约定由调用方在自己的所有权模型内管理；
- v0.1.0 不提供"把句柄当参数传给任意线程、由那个线程统一回收"的保证；
- 调用方如果要跨线程共享句柄，`query` 可以并发，`shutdown` 必须由所有权明确的那一方在约定时机调用，不能两个线程同时认为自己该关。

## 4. 版本兼容策略

### 4.1 ABI 版本编码

crate 版本 `0.1.0`，ABI 契约版本与 crate 版本同号。`isledesk_version()` 返回：

```
(major << 16) | (minor << 8) | patch
```

当前 `0x000100` = major 0、minor 1、patch 0。头文件提供配套宏：

```c
#define ISLEDESK_VERSION_MAJOR 0
#define ISLEDESK_VERSION_MINOR 1
#define ISLEDESK_VERSION_PATCH 0
#define ISLEDESK_VERSION_ENCODE(maj, min, pat) \
    (((uint32_t)(maj) << 16) | ((uint32_t)(min) << 8) | (uint32_t)(pat))
#define ISLEDESK_VERSION_DECODE_MAJOR(v) ((uint32_t)(v) >> 16)
#define ISLEDESK_VERSION_DECODE_MINOR(v) (((uint32_t)(v) >> 8) & 0xffu)
#define ISLEDESK_VERSION_DECODE_PATCH(v) ((uint32_t)(v) & 0xffu)
```

宏与 Rust 侧 `pub const ABI_VERSION: u32` 必须一致；契约测试断言 `isledesk_version() == 0x000100`，解码回 0/1/0。

### 4.2 semver 规则落到 ABI

- **major 变更**：破坏性改动。改既有函数签名、删符号、改既有枚举数值、改结构体既有字段语义——都要升 major，调用方需要改代码重新编译；
- **minor 变更**：只增不改。新增函数、新增枚举值、新增结构体字段，不动既有行为；旧调用方不重新编译也能跑；
- **patch 变更**：纯修复，不改 ABI 形态，只修内部 bug。

### 4.3 只增不删与保留位策略

已经发布的符号、枚举数值、字段位置**只增不删**：

- 废弃一个函数时，符号保留在导出表里，内部直接返回对应错误码，不删 `.so` / `.dll` / `.a` 里的符号名；
- 结构体预留位填空白，未来 minor 版本再填含义；
- 头文件里未使用的宏、占位枚举值保留，不挪作他用。

### 4.4 结构体一律首字段 `uint32_t size`

v0.2 起会出现跨边界结构体（配置、帧快照、事件）。规则是：**所有跨边界结构体的第一个字段必须是 `uint32_t size`**，用来做前向兼容。示例片段：

```c
typedef struct isledesk_frame_v1 {
    uint32_t size;          /* 调用方填 sizeof(isledesk_frame_v1) */
    uint32_t luminance;     /* 0..=1000 */
    uint32_t material;
    uint32_t dock_edge;
    uint32_t visible;
} isledesk_frame_v1;
```

读取规则：

1. **调用方填 size**：构造结构体时把 `size` 设为自己编译期看到的 `sizeof(...)`；
2. **库只读 `<= size` 的字段**：库进入结构体后先读 `size`，只访问偏移在 `size` 范围内的字段；超出部分按缺省值处理；
3. **size 变大，旧库不崩**：新调用方在结构体尾部加字段、`size` 变大；旧版本的库读到 `size` 比自己认识的结构体大，只用前半部分已知字段，不越界读尾部，不会崩；
4. **size 变小，新库兜底**：旧调用方给的 `size` 比新库期望的小，新库对缺失字段填默认值，不当作错误崩溃。

字段只能在尾部追加，不能在中间插入或改变既有字段偏移。枚举值一旦发布，数值永不复用、永不重排。

### 4.5 枚举与数值的冻结

- 错误码、`what` 枚举、材质枚举、停靠边枚举，数值发布后冻结；
- 新增枚举值只能取尚未使用的新数值，不能把旧名字换成另一个数值；
- 未知枚举值走明确错误码（`E_INVALID_QUERY` / `E_INVALID_CONFIG`），不静默映射到 0 或默认值。

## 5. 禁止事项（评审 checklist）

每条都是硬约束，代码评审时逐条对：

1. **不许返回内部指针**。包括 `&str` / `&[u8]` 的指针+长度对、`Vec` 指针、内部 struct 指针。反例：`const char* isledesk_last_error_str(handle)` 把 Rust 字符串静态切片指给调用方——字符串生命周期不归调用方管，悬着就是悬空指针。
2. **不许让调用方释放库分配的内存**。反例：库内 `Vec` 用 `Box::into_raw` 交出去，要求调用方调 `isledesk_free(ptr)`；这会把分配器边界、跨版本堆匹配问题引进来。v0.1.0 所有返回值都是整数标量，没有堆内存交付。
3. **不许跨线程释放句柄**。见 §3.6。反例：工作线程 `start` 出句柄，主线程结束时无脑 `shutdown`，所有权关系不清导致二次释放或泄漏。
4. **不许 panic 穿过边界**。每个导出函数整体包在 `catch_unwind` 里，panic 一律转成对应错误码，不允许任何 unwinding 落到 FFI 外面。反例：导出函数里直接 `unwrap()` 碰上配置脏数据，panic 把调用方栈打穿。
5. **不许用字符串返回错误**。错误状态一律走枚举码（§6），不返回人读字符串、不要求调用方读 `errno`、不抛异常对象。
6. **不许在导出函数里 `unwrap()` / `expect()`**。即使外层 `catch_unwind` 会兜底转成 `E_PANIC`，panic 路径上的语义信息已经丢了：配置到底是 JSON 错还是字段越界，上层分不出来。边界内该用 `Result` 匹配、显式转错误码。`catch_unwind` 是最后一道安全网，不是正常错误处理路径。
7. **不许在 ABI 层加 Win32 依赖**。`crates/isle-abi` 只依赖 `isle-appearance`（workspace）+ `serde` + `serde_json = "1.0"`；禁止引 `windows-sys` / `isle-win32`。这个 crate 必须在 Linux CI 上编译并跑通测试。反例：为了读系统主题在 ABI 层直接调 `GetSysColor`，等于把跨平台薄壳焊死在 Windows 上。

## 6. 错误码全表与处理建议

`enum isledesk_status`，`int32_t`，绝不用字符串返回。

| 名字 | 值 | 触发场景 | 调用方处理建议 |
| --- | --- | --- | --- |
| `ISLEDESK_OK` | 0 | 成功 | 正常使用返回值 |
| `ISLEDESK_E_NULL_POINTER` | -1 | 必需指针为 NULL（v0.1.0 无必填指针，保留给 v0.2 的 out 参数） | 属于调用方传参 bug：检查入参后放弃本次调用，上报，不要重试 |
| `ISLEDESK_E_INVALID_UTF8` | -2 | `config_json` 不是合法 UTF-8 | 放弃本次 start；检查自己传的字节编码，上报，不重试 |
| `ISLEDESK_E_CONFIG_TOO_LARGE` | -3 | `config_json` 长度 > 1 MiB（1048576 字节） | 放弃；配置体积异常，压缩/精简后再启动，上报 |
| `ISLEDESK_E_INVALID_JSON` | -4 | JSON 语法错误 | 放弃；修配置语法后重试一次，仍失败则上报 |
| `ISLEDESK_E_INVALID_CONFIG` | -5 | JSON 合法但字段值非法：未知材质名、不支持的停靠边、altitude 非数/越界等 | 放弃；按 §7 的规则核对字段取值后重试，属于配置问题而非库故障 |
| `ISLEDESK_E_INVALID_HANDLE` | -6 | 句柄为 0、从未存在、或已 shutdown | 不要再对该句柄发调用；若是并发下拿到此码，可重新 `start` 拿新句柄；重复 shutdown 也返回此码 |
| `ISLEDESK_E_INVALID_QUERY` | -7 | `what` 不在已定义枚举内 | 属于调用方查询枚举 bug：检查版本与枚举映射，放弃本次查询，上报 |
| `ISLEDESK_E_PANIC` | -8 | Rust 侧 panic 已被 `catch_unwind` 捕获，进程仍活着 | 进程存活，但当前会话状态不可信；记录现场、上报；后续 `start` 仍可使用 |
| `ISLEDESK_E_INTERNAL` | -9 | 其它内部错误（如句柄表锁中毒） | 不要自行重试覆盖；上报并保留现场，这是库内部故障 |

处理原则：参数类错误（-1/-2/-3/-4/-5/-7）是调用方或配置问题，改完再试；句柄类错误（-6）按生命周期规则处理；`E_PANIC` / `E_INTERNAL` 属于库侧异常，不掩盖、不静默吞掉。

## 7. 与 IsleDesk 内部其它层的关系

ABI 层是**薄壳**：只做 FFI 边界、类型降格、句柄表、错误转换，不复制业务规则。

- **`design/tokens.json` 是唯一设计真源**。尺寸、圆角、间距、动效时长等表面数值都从这里生成；ABI 层不写字面量 token，也不允许在这一层另起一份尺寸/颜色表。
- **`isle-appearance` 提供亮度纯逻辑**。亮度必须直接调 `isle_appearance::luminance_from_altitude(h)` 得到 `[0,1]`，再 `round() * 1000` 成千分比整数；本层**不复写公式**。smoothstep、边界截断、低通滤波都在 appearance crate 里，ABI 层只做数值换算与整数取整。
- **`isle-core::dock` 的 `DockEdge::SUPPORTED` 决定停靠边规则**。v0.1.0 只实现 `bottom`，`top` / `left` / `right` 不在 `SUPPORTED` 集合内；ABI 层把这条规则从 core 透传上来：遇到不支持的边，显式拒绝（`E_INVALID_CONFIG`），**不静默回退到 bottom**。材质清单同样以 core 枚举与 tokens 别名为准（`liquid-glass` 及既有别名 `liquid_glass`、`liquid-glaze`）。
- **不碰其它层文件**：不改 `design/tokens.json`，不改 `bins/isled/src/dock.rs`，业务规则（材质、停靠边、亮度）都来自 `isle-core` / `isle-appearance`。如果发现 ABI 层里出现了 core/appearance 已经有的判断公式，那就是越界复制，评审打回。

配置侧的口径（与契约 §4 一致）：`dock.enabled` 默认 `true`，`false` 时 `VISIBLE` 查询返回 0；`dock.position` 默认 `"bottom"`；`dock.material` 默认 `"liquid-glass"`；`appearance.altitude_deg` 是有限浮点、合法区间 `[-90.0, 90.0]`，NaN/Inf/越界都报 `E_INVALID_CONFIG`；**不写 `altitude_deg` 就按白天算（亮度 0），显式写 `0.0` 才按地平线取 500**——否则"只写了 dock 段"和"空配置"会给出两种亮度，调用方会以为改开关把亮度改了。顶层必须是 JSON object，数组/字符串/数字都报 `E_INVALID_CONFIG`；未知字段忽略，保留前向兼容。

## 8. 验收与后续

### 8.1 契约测试清单

对应 `crates/isle-abi/tests/ffi_contract.rs`，逐条覆盖：

1. **版本解码**：`isledesk_version()` = `0x000100`；`>>16`、`>>8 & 0xff`、`& 0xff` 解出 0/1/0。
2. **默认配置**：`start(NULL)` 与 `start("")` 都成功；默认 `material=1`(liquid-glass)、`edge=1`(bottom)、`visible=1`、`luminance=0`。
3. **正常生命周期**：start → query 四项 → shutdown；shutdown 后 query 全 `E_INVALID_HANDLE`；重复 shutdown 返回 `E_INVALID_HANDLE`。
4. **JSON 错误与清零**：`start("{bad")` → 0 且 `last_error()==E_INVALID_JSON`；随后一次成功 start 让 `last_error()` 归零。
5. **编码与体积**：非 UTF-8 字节（`&[0xff,0xfe]`）→ `E_INVALID_UTF8`；>1 MiB 输入 → `E_CONFIG_TOO_LARGE`。
6. **配置非法**：未知材质、`position:"left"`、`altitude_deg: 91.0` → `E_INVALID_CONFIG`。
7. **句柄/查询区分**：`query(0, 1)` → `E_INVALID_HANDLE`；`query(有效, 999)` → `E_INVALID_QUERY`。
8. **亮度映射**：altitude `-10` → 1000；`+10` → 0；`0` → 500（±1 容差）。
9. **多会话与发号**：两个会话句柄不同、互不影响；1000 次 start/shutdown 后无句柄复用。
10. **并发**：8 线程 × 200 轮 start/query/shutdown 不崩溃；1 线程持续 query 共享句柄 + 1 线程 shutdown，结果只能是 `OK/正数` 或 `E_INVALID_HANDLE`。
11. **panic 不漏边界**：`cargo test -p isle-abi --features test-hooks` 下调用 `isledesk_test_panic()`（仅该 feature 编译）→ 返回 `E_PANIC`，进程存活、后续 start 仍可用；另有 lib 内单元测试直接对 `guard` 喂 `panic!()` 断言转成 `E_PANIC`。

### 8.2 符号与 C 冒烟验证

- **`nm` 导出符号检查**：构建产物里只出现契约规定的 5 个公开符号（测试钩子符号仅 `test-hooks` feature 下存在），不带出 Rust 内部泛型/重整名；静态库与动态库都查一遍。
- **C 冒烟程序**：`crates/isle-abi/tools/c-smoke/main.c` 直接 `#include <stdint.h>` 与 `isledesk.h`，走 start → query → shutdown 的最小链路；`run.sh` 编译运行，退出码反映成功失败。头文件要能被 C89/C99/C++ 直接包含，`extern "C"` 保护、`ISLEDESK_API` 导出宏齐备。

### 8.3 v0.2 路线

第一批只暴露只读标量。后续候选：

- **setter**：会话从不可变变可变，按 §3.5 的锁顺序规则实现，配套事件通知；
- **事件回调**：注册函数指针（或线程安全回调槽），把亮度/可见性/材质变化推给调用方；
- **图标签**：透出 Dock 图标格与标签数据，供外部工具做命中与渲染联动；
- **悬停注入**：外部程序注入悬停态，驱动 Dock 放大与指示。

这些项进 v0.2 设计时再补结构体与 out 参数；v0.1.0 既有符号与枚举数值不动。

### 8.4 与 `bins/isled` 的解耦

这一层与 `bins/isled` 的 Win32 绘制**完全解耦**：ABI crate 不依赖 `isle-win32`，不引用窗口句柄、GDI/DX 调用、注册表或消息循环；它读到的是 core/appearance 的纯状态与纯逻辑。`bins/isled` 负责原生绘制与运行时装配，ABI 层负责把同一套纯逻辑以 C 形态对外开放。两边各走各的依赖图，Linux CI 上 ABI 层单独编译测试不碰任何 Windows 头文件。
