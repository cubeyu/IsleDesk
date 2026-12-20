//! 命名管道的判定表（只做决定，不碰句柄、不调 API）。
//!
//! 为什么单独一张表：`Inbox` / `Outbox` 只靠 `std::io::ErrorKind` 区分「对端走了 / 此刻
//! 没数据 / 可重试 / 该作废」。Win32 命名管道不按这套说话，而
//! `std::io::Error::from_raw_os_error` 的内置表只认 109（`ERROR_BROKEN_PIPE`）、
//! 995（`ERROR_OPERATION_ABORTED`）、121（`ERROR_SEM_TIMEOUT`）；232（管道正在关）、
//! 233（没连上）、997（覆盖 IO 还没完成）都落成 `Uncategorized`。
//! 照内置表走，「设置台被关掉了」会变成「未知错误」，`Inbox` 那条
//! 「对端走了算 EOF、不算错」的规则永远不触发，读循环就卡在"每轮报一个未知错误"上。
//!
//! 表放在 `isle-core` 而不是 `isle-win32`，是因为它是纯函数：`isle-win32` 整 crate
//! `#![cfg(windows)]`，在 Linux 上连编译都不进，没法单测；这几条边界恰恰是最该钉死的。

use std::fmt;
use std::io;
use std::io::Read;

/// 对端已经走了（读到这里就是 EOF）。
pub const ERROR_BROKEN_PIPE: u32 = 109;
/// 管道正在被关闭（对端 `CloseHandle` 之后、我们读到 EOF 之前）。
pub const ERROR_NO_DATA: u32 = 232;
/// 没有连上（或已经断开）。
pub const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
/// 所有实例都在忙（客户端撞上，等 `WaitNamedPipeW` 再来）。
pub const ERROR_PIPE_BUSY: u32 = 231;
/// `ConnectNamedPipe` 之前客户端自己先连上了。
pub const ERROR_PIPE_CONNECTED: u32 = 535;
/// `ConnectNamedPipe` 还在等客户端。
pub const ERROR_PIPE_LISTENING: u32 = 536;
/// 在途 IO 被取消（典型原因：句柄被另一个线程关掉）。
pub const ERROR_OPERATION_ABORTED: u32 = 995;
/// 覆盖 IO 还没完成。
pub const ERROR_IO_PENDING: u32 = 997;
/// 消息模式读超时。
pub const ERROR_SEM_TIMEOUT: u32 = 121;

/// 管道名的固定前缀（`\\.\pipe\` = 本机命名对象目录）。
pub const PIPE_PREFIX: &str = r"\\.\pipe\";

/// 内核与设置台之间的管道名（不含前缀）。
pub const KERNEL_PIPE: &str = "IsleDesk.Kernel.Ipc";

/// 名字长度上限。整条路径 Win32 限 256 字符（含前缀），这里给实例后缀留余量。
pub const MAX_NAME_LEN: usize = 200;

/// 把 Win32 错误码翻成 `Inbox` / `Outbox` 认识的那几种 `ErrorKind`。
///
/// 取值只有五类，对应五件事：
/// - `BrokenPipe`：对端走了 → `Inbox` 置 EOF、`Outbox` 该关；
/// - `WouldBlock` / `TimedOut`：此刻没数据 → 本轮停，不算错；
/// - `Interrupted`：可重试，但**照样扣读预算**（Windows 的取消/中止就落在这里）；
/// - `Other`：真错，报上去但这轮已解出的帧不丢。
pub fn io_kind(code: u32) -> io::ErrorKind {
    use io::ErrorKind;
    match code {
        ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED => ErrorKind::BrokenPipe,
        ERROR_OPERATION_ABORTED => ErrorKind::Interrupted,
        ERROR_SEM_TIMEOUT => ErrorKind::TimedOut,
        ERROR_IO_PENDING | ERROR_PIPE_BUSY => ErrorKind::WouldBlock,
        // 消息模式下"本次只取到一条消息的一部分"——不是错，调用方接着读即可。
        // 真落到这里说明有人把部分读当错误了，按 Other 报，别静默当成功。
        ERROR_MORE_DATA => ErrorKind::Other,
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => ErrorKind::NotFound,
        ERROR_ACCESS_DENIED => ErrorKind::PermissionDenied,
        ERROR_INVALID_HANDLE | ERROR_INVALID_PARAMETER => ErrorKind::InvalidInput,
        _ => ErrorKind::Other,
    }
}

const ERROR_MORE_DATA: u32 = 234;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// `ConnectNamedPipe` 之后该干什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectStep {
    /// 连上了，可以开始读。
    Connected,
    /// 还在等（非阻塞/覆盖 IO 的"没完成"，再来一轮）。
    Waiting,
    /// 客户端来了又走了：不算失败，重新挂上去等下一个。
    ClientFled,
    /// 真失败（权限、句柄坏了、参数不对）。
    Failed,
}

/// 读 `ConnectNamedPipe` 的返回：成功给 0，失败给 `GetLastError`。
pub fn connect_step(code: u32) -> ConnectStep {
    match code {
        0 | ERROR_PIPE_CONNECTED => ConnectStep::Connected,
        ERROR_PIPE_LISTENING | ERROR_IO_PENDING => ConnectStep::Waiting,
        ERROR_NO_DATA | ERROR_BROKEN_PIPE => ConnectStep::ClientFled,
        _ => ConnectStep::Failed,
    }
}

/// 管道名不合法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeNameError {
    Empty,
    TooLong(usize),
    /// 反斜杠会把名字变成子目录，冒号另有语义，控制字符进不了对象名。
    BadChar(char),
}

impl fmt::Display for PipeNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipeNameError::Empty => write!(f, "管道名为空"),
            PipeNameError::TooLong(n) => {
                write!(f, "管道名 {n} 字符，超过上限 {MAX_NAME_LEN}")
            }
            PipeNameError::BadChar(c) => {
                let code = *c as u32;
                write!(f, "管道名含非法字符 {c:?}（U+{code:04X}）")
            }
        }
    }
}

impl std::error::Error for PipeNameError {}

/// 拼出 `\\.\pipe\<name>`。名字来自常量或配置，所以校验放在这里而不是调用方。
pub fn pipe_path(name: &str) -> Result<String, PipeNameError> {
    if name.is_empty() {
        return Err(PipeNameError::Empty);
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(PipeNameError::TooLong(name.chars().count()));
    }
    for c in name.chars() {
        if c == '\\' || c == '/' || c == ':' || c.is_control() {
            return Err(PipeNameError::BadChar(c));
        }
    }
    Ok(format!("{PIPE_PREFIX}{name}"))
}

// ---------------------------------------------------------------------------
// 读循环：一次读该算成什么
// ---------------------------------------------------------------------------

/// 单次读缓冲。与 `isle_ipc::DEFAULT_READ_BUF` 对齐（一帧常见大小一次读完）。
pub const READ_BUF: usize = 8 * 1024;

/// 一轮最多连读几次。`Interrupted` 也算一次（见 [`read_step`]）。
pub const READS_PER_ROUND: usize = 8;

/// 客户端"连上就断"连多少次之后才开始退避。
///
/// 前几次是正常抖动（设置台探活、上一个实例刚退），不该为了它睡；但一个连上就断的
/// 坏客户端能在毫秒级转出几万圈，所以第 9 次起按退避走。
pub const CHURN_TOLERANCE: u32 = 8;

/// 一段连接是怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// 对端正常关闭（读到 EOF）。唯一可以当「没出事」的结局。
    CleanEof,
    /// 协议层作废（坏魔数 / 版本不符 / 未知类型 / 帧过大）。
    ///
    /// 由上层在解码器 poisoned 时报出：连接要丢，**解码器必须重建**——本模块不管
    /// 解码器，只负责把这个结局运到续挂决策里（它和 EOF 一样要重挂，但值得单独计数）。
    Fatal,
    /// 读/写出了别的错（句柄坏了之类）。连接已经不可信。
    Broken(io::ErrorKind),
}

impl fmt::Display for SessionEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionEnd::CleanEof => write!(f, "对端正常关闭"),
            SessionEnd::Fatal => write!(f, "协议作废"),
            SessionEnd::Broken(kind) => write!(f, "读出错（{kind:?}）"),
        }
    }
}

/// 一次读的结果，已经按 `io_kind` 归好类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadStep {
    /// 读到 n 字节（n ≥ 1）。
    Filled(usize),
    /// 对端走了：`Ok(0)` 或 `BrokenPipe`——**两种都算 EOF，不是错**。
    Eof,
    /// 此刻没数据（`WouldBlock` / `TimedOut`）：本轮到此为止，别转圈。
    Idle,
    /// 被中断，可立即重试；但照样算一次读（`ERROR_OPERATION_ABORTED` 落在 `Interrupted`，
    /// 不扣预算的话，一个被反复中止的句柄能把线程钉死在这里）。
    Retry,
    /// 真错。
    Broken(io::ErrorKind),
}

/// 读一次，并把结果翻成 [`ReadStep`]。
///
/// 这条规则是整条管道上最容易写错的一处：`BrokenPipe` 在这里必须变成 EOF。写成
/// 「出错就返回 Err」的话，设置台正常关闭会变成内核日志里每轮一条错误，且续挂逻辑
/// 分不清「该重挂」和「我坏了」。
pub fn read_step<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> ReadStep {
    use io::ErrorKind;
    // 空缓冲：`ReadFile` 会直接返回 0，被当成 EOF，把一条活连接判死。这是调用方的
    // 代码错，不能伪装成对端关闭。
    if buf.is_empty() {
        return ReadStep::Broken(ErrorKind::InvalidInput);
    }
    match r.read(buf) {
        Ok(0) => ReadStep::Eof,
        Ok(n) => ReadStep::Filled(n),
        Err(e) => match e.kind() {
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => {
                ReadStep::Eof
            }
            ErrorKind::WouldBlock | ErrorKind::TimedOut => ReadStep::Idle,
            ErrorKind::Interrupted => ReadStep::Retry,
            other => ReadStep::Broken(other),
        },
    }
}

/// 一轮读循环的产出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PumpResult {
    /// 交给回调的字节总数。
    pub bytes: usize,
    /// 实际发起的读次数（含 `Interrupted` 的重试）。
    pub reads: usize,
    /// 连接结束了就是 `Some(结局)`；只是这轮读空了就是 `None`（调用方下一轮再来）。
    pub end: Option<SessionEnd>,
}

impl PumpResult {
    /// 这段连接是否已经结束。
    pub fn finished(&self) -> bool {
        self.end.is_some()
    }
}

/// 读到连接结束、或读预算用完为止，每读到一段就交给 `on_bytes`。
///
/// 三条规则：
/// 1. **一段一交**：字节模式下一次 `ReadFile` 有多少给多少，不攒满缓冲——攒等于给
///    协议层加一段看不见的延迟。
/// 2. **预算按读次数算，不按字节算**：一个只吐 1 字节的对端不该比吐 8 KiB 的多转八倍。
/// 3. **`Idle` 立刻收工**：没有数据时把剩下的预算空转完没有任何意义，直接让调用方
///    去干别的（专用线程上就是睡到下一次可读）。
///
/// 调用方用法：`while !pump(...).finished() { 让出/等可读 }`——`finished()` 是唯一
/// 该判断的收工条件，只看 `end` 字段也行，但别只看「本轮没读到数据」。
pub fn pump<R, F>(r: &mut R, buf: &mut [u8], mut on_bytes: F) -> PumpResult
where
    R: Read + ?Sized,
    F: FnMut(&[u8]),
{
    let mut out = PumpResult {
        bytes: 0,
        reads: 0,
        end: None,
    };
    while out.reads < READS_PER_ROUND {
        out.reads += 1;
        match read_step(r, buf) {
            ReadStep::Filled(n) => {
                // 防御：`read_step` 保证 Filled 的 n ≥ 1 且 ≤ buf.len()。
                if n == 0 || n > buf.len() {
                    out.end = Some(SessionEnd::Broken(io::ErrorKind::InvalidData));
                    break;
                }
                out.bytes += n;
                on_bytes(&buf[..n]);
            }
            ReadStep::Retry => continue,
            ReadStep::Idle => break,
            ReadStep::Eof => {
                out.end = Some(SessionEnd::CleanEof);
                break;
            }
            ReadStep::Broken(kind) => {
                out.end = Some(SessionEnd::Broken(kind));
                break;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 续挂策略：一段连接结束之后干什么
// ---------------------------------------------------------------------------

/// 服务循环的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 同一句柄 `disconnect` 后立刻重挂，接下一个。
    Reaccept,
    /// 先睡这么多毫秒再重挂 / 重建。
    Wait(u32),
    /// 别再转了：重试不会变好，报上去。
    Stop(StopReason),
}

/// 为什么停。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// `CreateNamedPipeW` 连续 `ERROR_ACCESS_DENIED`：名字一直被占。
    ///
    /// `FILE_FLAG_FIRST_PIPE_INSTANCE` 的语义就是「建不出来 = 已有实例」，所以这不是
    /// 「我们权限不够」，而是**有别人（残留进程或冒充者）占着这个名字**。有限次重试
    /// 是为了跨过一个刚退的旧进程，一直占着就必须报上去，不能静默转圈。
    NameTaken { attempts: u32 },
    /// `ERROR_ACCESS_DENIED` 出现在 accept 一侧：这是 DACL 配错，重试毫无用处。
    Permission,
    /// accept 连续失败到上限。
    AcceptFailed { code: u32, attempts: u32 },
    /// 建管道失败且不是「名字被占」（参数错 / 名字非法 / 资源不够）：重试同一个结果。
    CreateFailed { code: u32 },
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopReason::NameTaken { attempts } => write!(
                f,
                "管道名连续 {attempts} 次建不出来（ERROR_ACCESS_DENIED）：有别的进程占着这个名字"
            ),
            StopReason::Permission => {
                write!(f, "accept 被拒（ERROR_ACCESS_DENIED）：DACL 配错，重试无用")
            }
            StopReason::AcceptFailed { code, attempts } => {
                write!(f, "accept 连续 {attempts} 次失败（错误码 {code}）")
            }
            StopReason::CreateFailed { code } => {
                write!(f, "建管道失败（错误码 {code}）：不是名字被占，重试无用")
            }
        }
    }
}

/// 服务循环的记账：连续失败次数 + 退避时长。
///
/// 只记账、只给决定，不调 `Sleep`、不碰句柄——所以能在 Linux 上单测。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServeLoop {
    failures: u32,
    base_ms: u32,
    max_ms: u32,
    max_retries: u32,
}

impl Default for ServeLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl ServeLoop {
    /// 默认：50 ms 起，翻倍到 2 s 为止；连续 30 次算「一直不行」。
    pub fn new() -> Self {
        Self::with_policy(50, 2_000, 30)
    }

    /// 自定义策略。`base_ms` / `max_ms` 最小 1，`max_retries` 最小 1（0 会让第一次
    /// 抖动就直接停机）。
    pub fn with_policy(base_ms: u32, max_ms: u32, max_retries: u32) -> Self {
        let base = base_ms.max(1);
        Self {
            failures: 0,
            base_ms: base,
            max_ms: max_ms.max(base),
            max_retries: max_retries.max(1),
        }
    }

    /// 连续失败次数。
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// 第 `failures` 次连续失败该睡多久：`base × 2^(failures-1)`，封顶 `max_ms`。
    fn delay_ms(&self, failures: u32) -> u32 {
        if failures == 0 {
            return 0;
        }
        let shift = failures.saturating_sub(1).min(31);
        let scaled = u64::from(self.base_ms) << shift;
        scaled.min(u64::from(self.max_ms)) as u32
    }

    fn bump(&mut self) -> u32 {
        self.failures = self.failures.saturating_add(1);
        self.failures
    }

    fn reset(&mut self) {
        self.failures = 0;
    }

    /// 真的接上了一个客户端（不管这段连接后来怎么结束的）：清账。
    pub fn on_accepted(&mut self) {
        self.reset();
    }

    /// 一段连接结束了。
    ///
    /// 三种结局都重挂：EOF 是常态；协议作废是**对端**的错，内核自己没坏；读错是这一段
    /// 连接坏了，不代表句柄坏了（下一次 accept 会暴露真正的问题）。这里不清零、也不
    /// 累加失败——连接级的问题不该算到服务端头上。
    pub fn after_session(&mut self, _end: SessionEnd) -> Step {
        Step::Reaccept
    }

    /// `ConnectNamedPipe` 失败了（`code` 是 `GetLastError`）。
    pub fn after_accept_error(&mut self, code: u32) -> Step {
        match connect_step(code) {
            // 连上了却走这里只可能是调用方判断顺序写错，按成功处理，别把正常连接踢了。
            ConnectStep::Connected | ConnectStep::Waiting => {
                self.reset();
                Step::Reaccept
            }
            ConnectStep::ClientFled => {
                let n = self.bump();
                if n <= CHURN_TOLERANCE {
                    Step::Reaccept
                } else {
                    Step::Wait(self.delay_ms(n - CHURN_TOLERANCE))
                }
            }
            ConnectStep::Failed => {
                if io_kind(code) == io::ErrorKind::PermissionDenied {
                    return Step::Stop(StopReason::Permission);
                }
                let n = self.bump();
                if n > self.max_retries {
                    Step::Stop(StopReason::AcceptFailed { code, attempts: n })
                } else {
                    Step::Wait(self.delay_ms(n))
                }
            }
        }
    }

    /// `CreateNamedPipeW` 失败了。
    pub fn after_create_error(&mut self, code: u32) -> Step {
        if code != ERROR_ACCESS_DENIED {
            // 参数错、名字错、内存不够：重试一百次也是同一个结果。
            self.bump();
            return Step::Stop(StopReason::CreateFailed { code });
        }
        let n = self.bump();
        if n > self.max_retries {
            Step::Stop(StopReason::NameTaken { attempts: n })
        } else {
            Step::Wait(self.delay_ms(n))
        }
    }
}

// ---------------------------------------------------------------------------
// 等连接这一步怎么被打断（可中断 accept 的决策核心）
// ---------------------------------------------------------------------------

// 上面那张表管「一个错误码意味着什么」。这一节管另一件更容易写错的事：
// **`ConnectNamedPipe` 阻塞在那里的时候，停止请求怎么进去。**
//
// 同步句柄上的 `ConnectNamedPipe` 会一直等到有客户端来，期间没有任何办法从外面
// 叫它一声。所以真实现要改成覆盖（`FILE_FLAG_OVERLAPPED`）：`ConnectNamedPipe`
// 挂起后 `WaitForMultipleObjects([停止事件, IO 事件])`，停止先亮就
// `CancelIoEx` 把在途 IO 收掉。
//
// 这条路上有三个坑，本节的表就是为它们写的：

/// `WaitForMultipleObjects` 句柄数组里的下标：0 = 停止事件，1 = IO 完成事件。
pub const WAIT_OBJECT_0: u32 = 0;
/// 等超时（用 `INFINITE` 时不该出现）。
pub const WAIT_TIMEOUT: u32 = 258;
/// 等待本身失败。
pub const WAIT_FAILED: u32 = 0xFFFF_FFFF;

/// 等两个句柄时先亮的那个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// 停止事件先亮。
    Stop,
    /// 连接事件先亮：`ConnectNamedPipe` 已收尾，结果要用 `GetOverlappedResult` 取。
    Pipe,
    /// 超时（只有用了有限毫秒数才会出现）。
    Timeout,
    /// 认不得的返回码（句柄数组变了、或等待本身失败）。
    Invalid(u32),
}

/// 把 `WaitForMultipleObjects` 的返回码翻成"谁先亮"。
///
/// `WAIT_OBJECT_0 + n` 的 n 就是句柄下标，所以 1 = 管道。这里**不猜**：不认识的码
/// 一律 `Invalid`，由门当场停手，而不是当成"再等等"转圈。
pub fn wake_from_wait(code: u32) -> Wake {
    match code {
        WAIT_OBJECT_0 => Wake::Stop,
        WAIT_TIMEOUT => Wake::Timeout,
        WAIT_FAILED => Wake::Invalid(code),
        1 => Wake::Pipe,
        _ => Wake::Invalid(code),
    }
}

/// 一次等连接走到哪了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    /// 还没有管道可挂：先建。
    Idle,
    /// 管道已建好，该调 `ConnectNamedPipe` 了。
    Armed,
    /// `ConnectNamedPipe` 已挂成在途，等停止事件或 IO 完成。
    Waiting,
    /// 停止已到，正在取消在途 IO / 正在撤回已经连上的实例。
    Draining,
    /// 这一步结束了（连上过，或被停掉）。`reset` 之后才能再用。
    Done,
}

/// 门给出的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateStep {
    /// 调 `ConnectNamedPipe`。
    Connect,
    /// 去等 `[停止事件, IO 完成事件]`。
    Wait,
    /// 调 `GetOverlappedResult`，把结果交给 [`AcceptGate::on_complete`]。
    Complete,
    /// 调 `CancelIoEx(handle, &ov)`。
    Cancel,
    /// 连接其实已经建好了，但停止也到了：先 `DisconnectNamedPipe` 撤回来再收工。
    Reclaim,
    /// 交出去读（`Pipe::serve_connection`）。
    Serve,
    /// 收工：不要再建、不要再接。
    StopNow,
    /// 原样交给 `ServeLoop::after_accept_error(code)` 判定。
    Failed(u32),
}

/// 等连接那一步的状态机。
///
/// 只管「`ConnectNamedPipe` 和停止请求撞在一起会怎样」，**不管重试与退避**：失败码
/// 一律 `Failed(code)` 原样交回 `ServeLoop`，免得同一套策略在仓库里长两份（第四十
/// 三批把这条写成了规矩）。
///
/// 用法只有一条：**先 `arm()`，再按返回的 `GateStep` 逐个动作执行，每执行完一个就
/// 把结果喂回来**。状态用错（比如没 `arm` 就 `on_connect`）当场 panic——上一轮的教训
/// 是「漏排一步」被默认分支吞成了静默不干活，这里宁可炸。
///
/// 三个坑（都写了测试）：
///
/// 1. **停止先到、连接随后也成**：`CancelIoEx` 之后 `GetOverlappedResult` 可能返回 0，
///    意思是取消晚了一步、连接其实已经建好了。这时候不能报「已取消」就算完——实例
///    停在已连接状态，下一次 `ConnectNamedPipe` 会直接给
///    `ERROR_PIPE_CONNECTED`，于是走进一条**谁也没连进来**的假会话。所以先 `Reclaim`。
/// 2. **停止时对端刚好走了**（232/109）：这不是失败，是这个实例已经干净了，直接收工，
///    不要报 `Failed` 让上层记一笔无意义的失败。
/// 3. **停止之后绝不再 `Serve`**：这条是硬不变量，有专门的不变量测试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptGate {
    state: GateState,
    stopping: bool,
}

impl Default for AcceptGate {
    fn default() -> Self {
        Self::new()
    }
}

impl AcceptGate {
    /// 新的一道门：还没管道。
    pub fn new() -> Self {
        Self {
            state: GateState::Idle,
            stopping: false,
        }
    }

    /// 当前状态。
    pub fn state(&self) -> GateState {
        self.state
    }

    /// 是否已经叫过停。
    pub fn stopping(&self) -> bool {
        self.stopping
    }

    /// 管道建好了：该去接了。
    ///
    /// 只接受 `Idle`。想复用一道用过的门，先 `reset()`。
    pub fn arm(&mut self) -> GateStep {
        match self.state {
            GateState::Idle => {
                self.state = GateState::Armed;
                GateStep::Connect
            }
            other => panic!("arm 只能在 Idle 调，当前是 {other:?}（用过的门要先 reset）"),
        }
    }

    /// `ConnectNamedPipe` 同步返回了。
    pub fn on_connect(&mut self, code: u32) -> GateStep {
        match self.state {
            GateState::Armed => {}
            other => panic!("on_connect 只能在 Armed 调，当前是 {other:?}"),
        }
        let step = connect_step(code);
        match (self.stopping, step) {
            // 停止已到，但连接也真成了：撤回，别留一个假会话。
            (true, ConnectStep::Connected) => {
                self.state = GateState::Draining;
                GateStep::Reclaim
            }
            // 停止已到，IO 还在途：取消它。
            (true, ConnectStep::Waiting) => {
                self.state = GateState::Draining;
                GateStep::Cancel
            }
            // 没在停：正常路径。
            (false, ConnectStep::Connected) => {
                self.state = GateState::Done;
                GateStep::Serve
            }
            (false, ConnectStep::Waiting) => {
                self.state = GateState::Waiting;
                GateStep::Wait
            }
            // 其余（含 ClientFled）一律原样上交。
            (_, _) => {
                self.state = GateState::Done;
                GateStep::Failed(code)
            }
        }
    }

    /// 两个句柄里谁先亮了。
    pub fn on_wake(&mut self, wake: Wake) -> GateStep {
        match self.state {
            GateState::Waiting => {}
            other => panic!("on_wake 只能在 Waiting 调，当前是 {other:?}"),
        }
        match wake {
            Wake::Stop => {
                self.state = GateState::Draining;
                GateStep::Cancel
            }
            // IO 先亮：结果还在覆盖结构里，必须先 GetOverlappedResult。
            Wake::Pipe => GateStep::Complete,
            // 有限超时轮询：没影响，接着等。
            Wake::Timeout => GateStep::Wait,
            Wake::Invalid(code) => {
                self.state = GateState::Done;
                GateStep::Failed(code)
            }
        }
    }

    /// `GetOverlappedResult` 回来了（或覆盖 IO 的错误码）。
    ///
    /// `Waiting` 里是"IO 自己完成了"，`Draining` 里是"取消之后的收尾"，两条分支
    /// 对 0 / 995 的**含义完全不同**，所以分开写，不合并。
    pub fn on_complete(&mut self, code: u32) -> GateStep {
        match self.state {
            GateState::Waiting => {
                let step = connect_step(code);
                match step {
                    // 这里不可能是"正在停"：叫停会把状态挪到 Draining，
                    // `on_complete` 就走下面那条分支了。
                    ConnectStep::Connected => {
                        self.state = GateState::Done;
                        GateStep::Serve
                    }
                    _ => {
                        self.state = GateState::Done;
                        GateStep::Failed(code)
                    }
                }
            }
            GateState::Draining => match code {
                // 坑 1：取消晚了一步，连接其实建好了 —— 撤回，别当"已取消"。
                0 | ERROR_PIPE_CONNECTED => {
                    self.state = GateState::Done;
                    GateStep::Reclaim
                }
                // 取消成功 / 对端刚好走了：实例已经干净，收工。
                ERROR_OPERATION_ABORTED | ERROR_NO_DATA | ERROR_BROKEN_PIPE => {
                    self.state = GateState::Done;
                    GateStep::StopNow
                }
                // 认不得的码：别猜连接状态，交上去记一笔。
                _ => {
                    self.state = GateState::Done;
                    GateStep::Failed(code)
                }
            },
            other => panic!("on_complete 只能在 Waiting / Draining 调，当前是 {other:?}"),
        }
    }

    /// 叫停。
    ///
    /// 幂等：`Draining` 里再叫一次还是 `Cancel`（`CancelIoEx` 对手上没东西的句柄
    /// 返回 995，无害）。
    pub fn stop_requested(&mut self) -> GateStep {
        self.stopping = true;
        match self.state {
            // 还没接：直接把句柄关掉就行，不用取消。
            GateState::Idle | GateState::Armed => {
                self.state = GateState::Done;
                GateStep::StopNow
            }
            GateState::Waiting => {
                self.state = GateState::Draining;
                GateStep::Cancel
            }
            GateState::Draining => GateStep::Cancel,
            GateState::Done => GateStep::StopNow,
        }
    }

    /// 收摊复用：只能从 `Idle` / `Done` 回来。
    pub fn reset(&mut self) {
        match self.state {
            GateState::Idle | GateState::Done => {
                self.state = GateState::Idle;
                self.stopping = false;
            }
            other => panic!("reset 只能在 Idle / Done 调，当前是 {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// 读这一步怎么被打断（可中断读的决策核心）
// ---------------------------------------------------------------------------

// 上一节解决的是「没人来连的时候怎么停」。这一节解决它后半截：
// **连接已经在了，`ReadFile` 挂在那儿等数据的时候怎么停。**
//
// 同步句柄上的 `ReadFile` 和同步 `ConnectNamedPipe` 一样叫不动，所以读也得走覆盖 IO。
// 但读和接有一处本质区别：accept 取消之后把半个连接撤掉就干净了，而**读取消之后内核
// 还会往你那张缓冲区里写**——不把完成结果取走就复用缓冲区，等于让内核往一块已经还给
// 别处用的内存里写。代价不是丢一帧，是内存被写花。所以这里的坑跟 accept 不是同一批：

/// 覆盖读走到哪了。与 [`GateState`] 一一对应，`Armed` 在这里是"该发读了"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoState {
    /// 没有在途读。
    Idle,
    /// `arm` 之后：该调 `ReadFile` 了。
    Armed,
    /// 读已经交给内核（同步完成也算），结果还没取。
    Waiting,
    /// 停止已到：正在取消在途读 / 正在收尾。
    Draining,
    /// 这一轮读结束了。`reset` 之后才能再发。
    Done,
}

/// 读这道门给出的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoStep {
    /// 调 `ReadFile(handle, &buf[..cap], NULL, NULL, &ov)`。
    ///
    /// 覆盖句柄上 `lpNumberOfBytesRead` 必须传 `NULL`：字节数只从
    /// `GetOverlappedResult` 来，所以下面对"同步返回 0"的处理仍然是 `Complete`。
    Issue,
    /// 去等 `[停止事件, IO 完成事件]`。
    Wait,
    /// 调 `GetOverlappedResult`，结果交给 [`ReadGate::on_complete`]。
    Complete,
    /// 调 `CancelIoEx(handle, &ov)`。
    Cancel,
    /// 这一段（n ≥ 1 字节）交给解码器；之后 `reset` 再读下一段。
    Deliver(usize),
    /// 对端走了（读到 0 字节，或 `ERROR_BROKEN_PIPE` / `ERROR_NO_DATA`）。
    Eof,
    /// 收工：别再发读，在途的那个已经收干净了。
    StopNow,
    /// 真错。109/232/233 已经在门里翻成 [`IoStep::Eof`] 了，这里不会出现。
    Failed(u32),
}

/// 等一段读那一步的状态机。
///
/// 只管「`ReadFile` 和停止请求撞在一起会怎样」，重试、退避、续挂一概不管——那是
/// [`ServeLoop`] 的事（第四十三批定下的规矩：同一套策略不许在仓库里长两份）。
///
/// 用法和 [`AcceptGate`] 一样：**`arm()` → 按 `IoStep` 逐个动作、每做完一个把结果喂
/// 回来**；状态用错当场 panic。
///
/// 五个坑（都有测试）：
///
/// 1. **同步完成也要取结果**：覆盖读的字节数不在 `ReadFile` 的出参里，返回 TRUE 只说明
///    "已经好了"。所以 `on_issue(0)` 给的是 `Complete`，不是 `Deliver`。
/// 2. **取消之后必须收尾**：`CancelIoEx` 之后那个读还会完成一次，必须在 `Draining` 里
///    再调一次 `GetOverlappedResult` 才算干净。跳过收尾就复用 `OVERLAPPED`/缓冲区，
///    内核会继续往后写。
/// 3. **叫停之后绝不再 `Deliver`**：取消晚了一步、数据其实已经到了，也丢掉——这条连接
///    正在关，把半截字节塞给解码器只会让它在 teardown 时报一条假协议错。
/// 4. **0 字节就是 EOF**：覆盖读不像非阻塞读那样"没数据就 `WouldBlock`"，返回 0 只可能
///    是对端关了。当成"没数据、下一轮再读"就是死转。
/// 5. **`cap == 0` 在构造时炸**：`ReadFile` 长度 0 会立刻以 0 字节完成，被翻成 EOF，
///    把一条活连接判死。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadGate {
    state: IoState,
    stopping: bool,
    cap: usize,
}

impl ReadGate {
    /// 造一道门。`cap` 是这块缓冲区能装多少（`ReadFile` 的 nNumberOfBytesToRead）。
    ///
    /// `cap == 0` 直接 panic：那是调用方的代码错，而它的后果恰好长得像"对端正常关闭"，
    /// 最不该被静默吞掉。
    pub fn new(cap: usize) -> Self {
        assert!(
            cap > 0,
            "ReadGate 的缓冲不能是 0：ReadFile 会立刻以 0 字节完成，被当成 EOF"
        );
        Self {
            state: IoState::Idle,
            stopping: false,
            cap,
        }
    }

    /// 缓冲容量。
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// 当前状态。
    pub fn state(&self) -> IoState {
        self.state
    }

    /// 是否已经叫过停。
    pub fn stopping(&self) -> bool {
        self.stopping
    }

    /// 该发读了。只接受 `Idle`；用过的门先 `reset()`。
    pub fn arm(&mut self) -> IoStep {
        match self.state {
            IoState::Idle => {
                self.state = IoState::Armed;
                IoStep::Issue
            }
            other => panic!("arm 只能在 Idle 调，当前是 {other:?}（用过的门要先 reset）"),
        }
    }

    /// `ReadFile` 返回了（`GetLastError` 的码）。
    pub fn on_issue(&mut self, code: u32) -> IoStep {
        match self.state {
            IoState::Armed => {}
            other => panic!("on_issue 只能在 Armed 调，当前是 {other:?}"),
        }
        match code {
            // 坑 1：同步就完成了，字节数还得去 `GetOverlappedResult` 取。
            0 => {
                self.state = IoState::Waiting;
                IoStep::Complete
            }
            ERROR_IO_PENDING => {
                self.state = IoState::Waiting;
                IoStep::Wait
            }
            c if io_kind(c) == io::ErrorKind::BrokenPipe => {
                self.state = IoState::Done;
                IoStep::Eof
            }
            // 覆盖读上不该出现 WouldBlock/TimedOut（那属于非阻塞 / 带超时的读法）：
            // 真出现了就是"这次读根本没发出去"，不能当没数据接着转。
            c => {
                self.state = IoState::Done;
                IoStep::Failed(c)
            }
        }
    }

    /// 两个句柄里谁先亮了。
    pub fn on_wake(&mut self, wake: Wake) -> IoStep {
        match self.state {
            IoState::Waiting => {}
            other => panic!("on_wake 只能在 Waiting 调，当前是 {other:?}"),
        }
        match wake {
            Wake::Stop => {
                self.state = IoState::Draining;
                IoStep::Cancel
            }
            // IO 先亮：结果还在覆盖结构里，必须先取。
            Wake::Pipe => IoStep::Complete,
            Wake::Timeout => IoStep::Wait,
            Wake::Invalid(code) => {
                self.state = IoState::Done;
                IoStep::Failed(code)
            }
        }
    }

    /// `GetOverlappedResult` 回来了：`code` 是它的错误码，`bytes` 是它报的字节数。
    ///
    /// `Waiting` 里是"读自己完成了"，`Draining` 里是"取消之后的收尾"，两条分支对
    /// 0 字节/0 错误的含义完全不同，所以分开写，不合并。
    pub fn on_complete(&mut self, code: u32, bytes: usize) -> IoStep {
        match self.state {
            IoState::Waiting => {
                if code != 0 {
                    // 坑 4 的近亲：在读完成这一侧，断连也是以错误码报回来的。
                    return if io_kind(code) == io::ErrorKind::BrokenPipe {
                        self.state = IoState::Done;
                        IoStep::Eof
                    } else {
                        self.state = IoState::Done;
                        IoStep::Failed(code)
                    };
                }
                self.state = IoState::Done;
                // 坑 4：0 字节 = 对端关了，不是"还没数据"。
                if bytes == 0 {
                    IoStep::Eof
                } else {
                    IoStep::Deliver(bytes)
                }
            }
            IoState::Draining => {
                // 坑 2 + 坑 3：取消晚了一步、数据其实到了（code 0 + bytes > 0）也只算
                // 收尾，一个字都不交出去。到这里在途读才真正收干净，缓冲区可以复用。
                self.state = IoState::Done;
                IoStep::StopNow
            }
            other => panic!("on_complete 只能在 Waiting / Draining 调，当前是 {other:?}"),
        }
    }

    /// 叫停。幂等。
    pub fn stop_requested(&mut self) -> IoStep {
        self.stopping = true;
        match self.state {
            // 还没有在途读：没有要取消的。
            IoState::Idle | IoState::Armed => {
                self.state = IoState::Done;
                IoStep::StopNow
            }
            IoState::Waiting => {
                self.state = IoState::Draining;
                IoStep::Cancel
            }
            IoState::Draining => IoStep::Cancel,
            IoState::Done => IoStep::StopNow,
        }
    }

    /// 收摊复用：只能从 `Idle` / `Done` 回来。
    pub fn reset(&mut self) {
        match self.state {
            IoState::Idle | IoState::Done => {
                self.state = IoState::Idle;
                self.stopping = false;
            }
            other => panic!("reset 只能在 Idle / Done 调，当前是 {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// 写这一步怎么被打断（可中断写的决策核心）
// ---------------------------------------------------------------------------

// 读写看着对称，坑不是同一批。读取消之后丢掉的是「已经收到的字节」，丢是安全的方向；
// 写取消之后丢掉的是「已经发出去的字节的账」——不扣掉，重连或重试时就会把同一段再发
// 一遍，对端收到重复帧。所以写门的取消路径不是「收干净就算了」，而是**必须报出到底
// 写出去多少**，哪怕这次是取消收的尾。

/// 一次最多交多少字节给 `WriteFile`。
///
/// 管道自身的缓冲就是 8 KiB（`crate::pipe::PIPE_BUFFER`），一次交更多只会短写；
/// 8 KiB 也正好是在途内存的上界——在途期间内核一直从这张缓冲里往外读。
pub const WRITE_BUF: usize = 8 * 1024;

/// 一段写走到哪了。与 [`IoState`] 同名同义，`Armed` 在这里是"该发写了"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteState {
    /// 没有在途写。
    Idle,
    /// `arm` 之后：该调 `WriteFile` 了。
    Armed,
    /// 写已经交给内核（同步完成也算），结果还没取。
    Waiting,
    /// 停止已到：正在取消在途写 / 正在收尾。
    Draining,
    /// 这一段结束了。`reset` 之后才能再发。
    Done,
}

/// 写这道门给出的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteStep {
    /// 调 `WriteFile(handle, &buf[..len], NULL, NULL, &ov)`。`len` 就是 `arm` 时报的那个。
    Issue,
    /// 去等 `[停止事件, IO 完成事件]`。
    Wait,
    /// 调 `GetOverlappedResult`，结果交给 [`WriteGate::on_complete`]。
    Complete,
    /// 调 `CancelIoEx(handle, &ov)`。
    Cancel,
    /// 这一段写出去 `n` 字节（`1 ≤ n ≤ arm` 的长度）。调用方先扣掉 `n`，还有货就
    /// `reset` + `arm` 下一段。
    ///
    /// **短写不是错**：管道缓冲满时 `WriteFile` 就是只写一半，这正是 `Outbox` 分段
    /// 记账的理由；把短写当失败，会把一条好连接断掉重来。
    Written(usize),
    /// 0 字节写成功。**不许原地重发**：重发只会再拿到一个 0，把线程转成满载空转。
    /// 这条连接按可疑处理（断开重挂）。
    Stalled,
    /// 收工：在途写已经收干净。`written` 是取消期间仍然漏出去的字节（可能是 0，也可能
    /// 是整整一段），**必须照扣**，否则对端会收到重复帧。
    StopNow { written: usize },
    /// 真错。`written` 同上：出错之前已经写出去的字节不许丢账。
    Failed { code: u32, written: usize },
}

/// 写一段那一步的状态机。
///
/// 与 [`ReadGate`] 同一套用法：**`arm(len)` → 按 `WriteStep` 逐个动作、每做完一个把
/// 结果喂回来**；状态用错当场 panic。只管「一段写和停止请求撞在一起会怎样」，重试、
/// 退避、队列上限一概不管（那是 `ServeLoop` 与 `Outbox` 的事）。
///
/// 五个坑（都有测试）：
///
/// 1. **同步完成也要取结果**：`WriteFile` 返回 TRUE 只说明"写完了"，字节数仍只在
///    `GetOverlappedResult` 里。直接当整段写完，短写就会被记成整段。
/// 2. **短写要接着写**：`0 < n < len` 报 `Written(n)`，剩下的字节由调用方从断点续交
///    ——不许把半段当整帧发出去。
/// 3. **0 字节写成功是停滞，不是成功**：`Written(0)` 会让调用方原地再发同一段，于是
///    一个满速空转的死循环。单独给 [`WriteStep::Stalled`]。
/// 4. **取消之后必须收尾，而且收尾也得报账**：`Draining` 里那次 `on_complete` 给的
///    `written` 是**真发出去过**的字节，不扣就是重复帧（这是与读门最大的不同：读门
///    收尾时把字节丢掉是对的，写门丢账是错的）。
/// 5. **叫停之后绝不再 `Issue`**：取消晚了一步、整段其实已经写完，也只报 `StopNow`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteGate {
    state: WriteState,
    stopping: bool,
    len: usize,
}

impl Default for WriteGate {
    fn default() -> Self {
        Self::new()
    }
}

impl WriteGate {
    /// 造一道门。段长在 `arm` 时给——写门的容量不是构造参数，因为每次要写的字节数
    /// 由队列里下一段决定，不像读缓冲那样固定。
    pub fn new() -> Self {
        Self {
            state: WriteState::Idle,
            stopping: false,
            len: 0,
        }
    }

    /// 当前状态。
    pub fn state(&self) -> WriteState {
        self.state
    }

    /// 是否已经叫过停。
    pub fn stopping(&self) -> bool {
        self.stopping
    }

    /// 这一段报给 `arm` 的长度。
    pub fn chunk(&self) -> usize {
        self.len
    }

    /// 该发写了。`len` 必须是**已经填进缓冲的那一段**的长度。
    ///
    /// `len == 0` 直接 panic：0 字节写会立刻以 0 字节完成，被翻成
    /// [`WriteStep::Stalled`]，把一条活连接判死；而且它永远不会真的写出去东西。
    pub fn arm(&mut self, len: usize) -> WriteStep {
        match self.state {
            WriteState::Idle => {
                assert!(
                    len > 0,
                    "arm(0)：0 字节写会立刻以 0 字节完成，接上去就是空转"
                );
                self.len = len;
                self.state = WriteState::Armed;
                WriteStep::Issue
            }
            other => panic!("arm 只能在 Idle 调，当前是 {other:?}（用过的门要先 reset）"),
        }
    }

    /// `WriteFile` 返回了（`GetLastError` 的码）。
    pub fn on_issue(&mut self, code: u32) -> WriteStep {
        match self.state {
            WriteState::Armed => {}
            other => panic!("on_issue 只能在 Armed 调，当前是 {other:?}"),
        }
        match code {
            // 坑 1：同步就完成了，字节数还得从 `GetOverlappedResult` 取。
            0 => {
                self.state = WriteState::Waiting;
                WriteStep::Complete
            }
            ERROR_IO_PENDING => {
                self.state = WriteState::Waiting;
                WriteStep::Wait
            }
            // 断连码（109 / 232 / 233）在这里不单列：写这一侧"对端走了"不是 EOF，是
            // 真错，由调用方按 `io_kind` 归类后关连接。
            c => {
                self.state = WriteState::Done;
                WriteStep::Failed {
                    code: c,
                    written: 0,
                }
            }
        }
    }

    /// 两个句柄里谁先亮了。
    pub fn on_wake(&mut self, wake: Wake) -> WriteStep {
        match self.state {
            WriteState::Waiting => {}
            other => panic!("on_wake 只能在 Waiting 调，当前是 {other:?}"),
        }
        match wake {
            Wake::Stop => {
                self.state = WriteState::Draining;
                WriteStep::Cancel
            }
            // IO 先亮：字节数还在覆盖结构里，必须先取。
            Wake::Pipe => WriteStep::Complete,
            Wake::Timeout => WriteStep::Wait,
            Wake::Invalid(code) => {
                self.state = WriteState::Done;
                WriteStep::Failed { code, written: 0 }
            }
        }
    }

    /// `GetOverlappedResult` 回来了：`code` 是它的错误码，`written` 是它报的字节数。
    ///
    /// `Waiting` 里是"写自己完成了"，`Draining` 里是"取消之后的收尾"，两条分支对
    /// `written` 的处理完全不同，所以分开写，不合并。
    pub fn on_complete(&mut self, code: u32, written: usize) -> WriteStep {
        assert!(
            written <= self.len,
            "内核报的字节数 {written} 超过这次交出去的 {}：接错缓冲区了",
            self.len
        );
        match self.state {
            WriteState::Waiting => {
                if code != 0 {
                    self.state = WriteState::Done;
                    return WriteStep::Failed { code, written };
                }
                self.state = WriteState::Done;
                // 坑 3：0 字节写成功 = 停滞，不是"写完了"。
                if written == 0 {
                    WriteStep::Stalled
                } else {
                    WriteStep::Written(written)
                }
            }
            WriteState::Draining => {
                // 坑 4：取消晚了一步、整段其实写完了，字节也照样得报——这段确实上过线。
                self.state = WriteState::Done;
                WriteStep::StopNow { written }
            }
            other => panic!("on_complete 只能在 Waiting / Draining 调，当前是 {other:?}"),
        }
    }

    /// 叫停。幂等。
    pub fn stop_requested(&mut self) -> WriteStep {
        self.stopping = true;
        match self.state {
            // 还没有在途写：没有要取消的，也没有字节要报账。
            WriteState::Idle | WriteState::Armed => {
                self.state = WriteState::Done;
                WriteStep::StopNow { written: 0 }
            }
            WriteState::Waiting => {
                self.state = WriteState::Draining;
                WriteStep::Cancel
            }
            WriteState::Draining => WriteStep::Cancel,
            // 已经收干净了（正常写完或已经收尾过）：账已经在 `Written` / `StopNow` 里报过。
            WriteState::Done => WriteStep::StopNow { written: 0 },
        }
    }

    /// 收摊复用：只能从 `Idle` / `Done` 回来。
    pub fn reset(&mut self) {
        match self.state {
            WriteState::Idle | WriteState::Done => {
                self.state = WriteState::Idle;
                self.stopping = false;
                self.len = 0;
            }
            other => panic!("reset 只能在 Idle / Done 调，当前是 {other:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 对端走掉的三个码都算断连() {
        for code in [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED] {
            assert_eq!(io_kind(code), io::ErrorKind::BrokenPipe, "code {code}");
        }
    }

    #[test]
    fn 内置表漏掉的码在这里有归属() {
        // 这三个是 std 的 from_raw_os_error 给 Uncategorized 的，正是本表存在的理由
        assert_eq!(io_kind(232), io::ErrorKind::BrokenPipe);
        assert_eq!(io_kind(233), io::ErrorKind::BrokenPipe);
        assert_eq!(io_kind(997), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn 中止算可重试而不是断连() {
        assert_eq!(io_kind(ERROR_OPERATION_ABORTED), io::ErrorKind::Interrupted);
    }

    #[test]
    fn 没数据与超时都不算错() {
        assert_eq!(io_kind(ERROR_SEM_TIMEOUT), io::ErrorKind::TimedOut);
        assert_eq!(io_kind(ERROR_PIPE_BUSY), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn 权限与句柄问题各归各类() {
        assert_eq!(io_kind(5), io::ErrorKind::PermissionDenied);
        assert_eq!(io_kind(6), io::ErrorKind::InvalidInput);
        assert_eq!(io_kind(87), io::ErrorKind::InvalidInput);
        assert_eq!(io_kind(2), io::ErrorKind::NotFound);
        assert_eq!(io_kind(3), io::ErrorKind::NotFound);
    }

    #[test]
    fn 部分读不算成功也不算断连() {
        assert_eq!(io_kind(ERROR_MORE_DATA), io::ErrorKind::Other);
    }

    #[test]
    fn 未知码落到其他而不是猜成断连() {
        assert_eq!(io_kind(0), io::ErrorKind::Other);
        assert_eq!(io_kind(4321), io::ErrorKind::Other);
    }

    #[test]
    fn 连上之后返回零也算连上() {
        assert_eq!(connect_step(0), ConnectStep::Connected);
    }

    #[test]
    fn 客户端抢先连上不算失败() {
        assert_eq!(connect_step(ERROR_PIPE_CONNECTED), ConnectStep::Connected);
    }

    #[test]
    fn 还在等与还没完成都是等待() {
        assert_eq!(connect_step(ERROR_PIPE_LISTENING), ConnectStep::Waiting);
        assert_eq!(connect_step(ERROR_IO_PENDING), ConnectStep::Waiting);
    }

    #[test]
    fn 客户端来了又走不算失败() {
        assert_eq!(connect_step(ERROR_NO_DATA), ConnectStep::ClientFled);
        assert_eq!(connect_step(ERROR_BROKEN_PIPE), ConnectStep::ClientFled);
    }

    #[test]
    fn 权限不足算失败() {
        assert_eq!(connect_step(5), ConnectStep::Failed);
        assert_eq!(connect_step(1234), ConnectStep::Failed);
    }

    #[test]
    fn 拼路径带固定前缀() {
        assert_eq!(
            pipe_path("IsleDesk.Kernel.Ipc").unwrap(),
            r"\\.\pipe\IsleDesk.Kernel.Ipc"
        );
    }

    #[test]
    fn 内核管道名本身过校验() {
        assert!(pipe_path(KERNEL_PIPE).is_ok());
    }

    #[test]
    fn 名字里的反斜杠会被拦() {
        assert_eq!(pipe_path(r"a\b"), Err(PipeNameError::BadChar('\\')));
        assert_eq!(pipe_path("a/b"), Err(PipeNameError::BadChar('/')));
        assert_eq!(pipe_path("a:b"), Err(PipeNameError::BadChar(':')));
        assert_eq!(pipe_path("a\nb"), Err(PipeNameError::BadChar('\n')));
    }

    #[test]
    fn 空名与超长名各有各的错() {
        assert_eq!(pipe_path(""), Err(PipeNameError::Empty));
        let long = "x".repeat(MAX_NAME_LEN + 1);
        assert_eq!(
            pipe_path(&long),
            Err(PipeNameError::TooLong(MAX_NAME_LEN + 1))
        );
        // 恰好到上限要能过
        assert!(pipe_path(&"x".repeat(MAX_NAME_LEN)).is_ok());
    }

    /// 按剧本吐字节的假对端：`Data(n)` 给 n 字节，`Fail(kind)` 报错，耗尽即 EOF。
    struct 剧本 {
        script: Vec<配方>,
        pos: usize,
    }

    #[derive(Clone, Copy)]
    enum 配方 {
        数据(usize),
        失败(io::ErrorKind),
    }

    impl 剧本 {
        fn new(script: Vec<配方>) -> Self {
            Self { script, pos: 0 }
        }
    }

    impl Read for 剧本 {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let step = self.script.get(self.pos).copied().unwrap_or(配方::数据(0));
            self.pos += 1;
            match step {
                配方::数据(0) => Ok(0),
                配方::数据(n) => {
                    let n = n.min(buf.len());
                    buf[..n].fill(b'x');
                    Ok(n)
                }
                配方::失败(kind) => Err(io::Error::new(kind, "剧本")),
            }
        }
    }

    #[test]
    fn 一次读多少交多少() {
        let mut r = 剧本::new(vec![配方::数据(3), 配方::失败(io::ErrorKind::WouldBlock)]);
        let mut buf = [0u8; READ_BUF];
        let mut got: Vec<usize> = Vec::new();
        let out = pump(&mut r, &mut buf, |chunk| got.push(chunk.len()));
        assert_eq!(got, vec![3]);
        assert_eq!(out.bytes, 3);
        assert_eq!(out.end, None, "没数据只是这轮读空了，不是对端关闭");
    }

    #[test]
    fn 读到零字节就是正常关闭() {
        let mut r = 剧本::new(vec![配方::数据(5), 配方::数据(0)]);
        let mut buf = [0u8; READ_BUF];
        let out = pump(&mut r, &mut buf, |_| {});
        assert_eq!(out.bytes, 5);
        assert_eq!(out.end, Some(SessionEnd::CleanEof));
        assert!(out.finished());
    }

    #[test]
    fn 断连错误算正常关闭不算错() {
        for kind in [
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionAborted,
        ] {
            let mut r = 剧本::new(vec![配方::失败(kind)]);
            let mut buf = [0u8; READ_BUF];
            let out = pump(&mut r, &mut buf, |_| {});
            assert_eq!(out.end, Some(SessionEnd::CleanEof), "{kind:?}");
        }
    }

    #[test]
    fn 没数据立刻收工不等满预算() {
        let mut r = 剧本::new(vec![配方::失败(io::ErrorKind::WouldBlock)]);
        let mut buf = [0u8; READ_BUF];
        let out = pump(&mut r, &mut buf, |_| {});
        assert_eq!(out.reads, 1, "空转剩下的预算没有意义");
        assert_eq!(out.end, None);
    }

    #[test]
    fn 被中断也扣读预算不会钉死() {
        let mut r = 剧本::new(vec![配方::失败(io::ErrorKind::Interrupted); 1_000]);
        let mut buf = [0u8; READ_BUF];
        let out = pump(&mut r, &mut buf, |_| {});
        assert_eq!(out.reads, READS_PER_ROUND);
        assert_eq!(out.end, None);
    }

    #[test]
    fn 真错不吞已经读到的字节() {
        let mut r = 剧本::new(vec![配方::数据(4), 配方::失败(io::ErrorKind::InvalidData)]);
        let mut buf = [0u8; READ_BUF];
        let out = pump(&mut r, &mut buf, |_| {});
        assert_eq!(out.bytes, 4);
        assert_eq!(
            out.end,
            Some(SessionEnd::Broken(io::ErrorKind::InvalidData))
        );
    }

    #[test]
    fn 空缓冲是代码错不是对端关闭() {
        let mut r = 剧本::new(vec![配方::数据(1)]);
        let mut empty = [0u8; 0];
        assert_eq!(
            read_step(&mut r, &mut empty),
            ReadStep::Broken(io::ErrorKind::InvalidInput)
        );
    }

    #[test]
    fn 一轮最多读预算那么多次() {
        let mut r = 剧本::new(vec![配方::数据(1); 100]);
        let mut buf = [0u8; READ_BUF];
        let out = pump(&mut r, &mut buf, |_| {});
        assert_eq!(out.reads, READS_PER_ROUND);
        assert_eq!(out.bytes, READS_PER_ROUND);
        assert!(!out.finished(), "预算用完不等于连接结束");
    }

    #[test]
    fn 回调拿到的是实际字节数而不是缓冲长度() {
        let mut r = 剧本::new(vec![配方::数据(2), 配方::数据(7)]);
        let mut buf = [0u8; READ_BUF];
        let mut lens = Vec::new();
        pump(&mut r, &mut buf, |chunk| {
            assert!(chunk.iter().all(|b| *b == b'x'));
            lens.push(chunk.len());
        });
        assert_eq!(lens, vec![2, 7]);
    }

    #[test]
    fn 服务循环初始就是重挂() {
        let mut loop_ = ServeLoop::new();
        assert_eq!(loop_.failures(), 0);
        assert_eq!(loop_.after_session(SessionEnd::CleanEof), Step::Reaccept);
    }

    #[test]
    fn 客户端抖动八次之内不睡() {
        let mut loop_ = ServeLoop::new();
        for i in 1..=CHURN_TOLERANCE {
            assert_eq!(
                loop_.after_accept_error(ERROR_NO_DATA),
                Step::Reaccept,
                "第 {i} 次"
            );
        }
        assert_eq!(loop_.failures(), CHURN_TOLERANCE);
    }

    #[test]
    fn 抖动超过容忍度才退避并按倍翻() {
        let mut loop_ = ServeLoop::new();
        for _ in 0..CHURN_TOLERANCE {
            assert_eq!(loop_.after_accept_error(ERROR_NO_DATA), Step::Reaccept);
        }
        assert_eq!(loop_.after_accept_error(ERROR_NO_DATA), Step::Wait(50));
        assert_eq!(loop_.after_accept_error(ERROR_NO_DATA), Step::Wait(100));
        assert_eq!(loop_.after_accept_error(ERROR_NO_DATA), Step::Wait(200));
    }

    #[test]
    fn 退避封顶不再涨() {
        let mut loop_ = ServeLoop::new();
        let mut last = Step::Reaccept;
        for _ in 0..300 {
            last = loop_.after_accept_error(ERROR_NO_DATA);
        }
        assert_eq!(last, Step::Wait(2_000));
    }

    #[test]
    fn 接上之后账清零() {
        let mut loop_ = ServeLoop::new();
        for _ in 0..20 {
            loop_.after_accept_error(ERROR_NO_DATA);
        }
        assert!(loop_.failures() > CHURN_TOLERANCE);
        loop_.on_accepted();
        assert_eq!(loop_.failures(), 0);
        assert_eq!(loop_.after_accept_error(ERROR_NO_DATA), Step::Reaccept);
    }

    #[test]
    fn 连接结束不清账也不算失败() {
        let mut loop_ = ServeLoop::new();
        loop_.after_accept_error(ERROR_NO_DATA);
        let before = loop_.failures();
        for end in [
            SessionEnd::CleanEof,
            SessionEnd::Fatal,
            SessionEnd::Broken(io::ErrorKind::InvalidData),
        ] {
            assert_eq!(loop_.after_session(end), Step::Reaccept, "{end}");
        }
        assert_eq!(loop_.failures(), before, "连接级的问题不算到服务端头上");
    }

    #[test]
    fn 名字被占先重试而不是立刻停机() {
        let mut loop_ = ServeLoop::new();
        assert_eq!(
            loop_.after_create_error(ERROR_ACCESS_DENIED),
            Step::Wait(50)
        );
        assert_eq!(
            loop_.after_create_error(ERROR_ACCESS_DENIED),
            Step::Wait(100)
        );
    }

    #[test]
    fn 名字被占太多次才停机并给出次数() {
        let mut loop_ = ServeLoop::with_policy(10, 100, 3);
        assert_eq!(
            loop_.after_create_error(ERROR_ACCESS_DENIED),
            Step::Wait(10)
        );
        assert_eq!(
            loop_.after_create_error(ERROR_ACCESS_DENIED),
            Step::Wait(20)
        );
        assert_eq!(
            loop_.after_create_error(ERROR_ACCESS_DENIED),
            Step::Wait(40)
        );
        assert_eq!(
            loop_.after_create_error(ERROR_ACCESS_DENIED),
            Step::Stop(StopReason::NameTaken { attempts: 4 })
        );
    }

    #[test]
    fn 建管道遇到参数错立刻停机() {
        let mut loop_ = ServeLoop::new();
        assert_eq!(
            loop_.after_create_error(ERROR_INVALID_PARAMETER),
            Step::Stop(StopReason::CreateFailed {
                code: ERROR_INVALID_PARAMETER
            })
        );
    }

    #[test]
    fn accept被拒是配置问题不重试() {
        let mut loop_ = ServeLoop::new();
        assert_eq!(
            loop_.after_accept_error(ERROR_ACCESS_DENIED),
            Step::Stop(StopReason::Permission)
        );
        assert_eq!(loop_.failures(), 0, "停机不是失败计数，别混在一起");
    }

    #[test]
    fn accept未知错退避到上限停机() {
        let mut loop_ = ServeLoop::with_policy(5, 20, 2);
        assert_eq!(loop_.after_accept_error(1234), Step::Wait(5));
        assert_eq!(loop_.after_accept_error(1234), Step::Wait(10));
        assert_eq!(
            loop_.after_accept_error(1234),
            Step::Stop(StopReason::AcceptFailed {
                code: 1234,
                attempts: 3
            })
        );
    }

    #[test]
    fn 连上却被判成错不算抖动() {
        let mut loop_ = ServeLoop::new();
        for _ in 0..20 {
            loop_.after_accept_error(ERROR_NO_DATA);
        }
        assert_eq!(
            loop_.after_accept_error(ERROR_PIPE_CONNECTED),
            Step::Reaccept
        );
        assert_eq!(
            loop_.failures(),
            0,
            "把正常连接计入抖动会把下一个也判成坏客户端"
        );
    }

    #[test]
    fn 策略下限兜住零值() {
        let mut loop_ = ServeLoop::with_policy(0, 0, 0);
        assert_eq!(loop_.after_create_error(ERROR_ACCESS_DENIED), Step::Wait(1));
        assert_eq!(loop_.max_retries, 1);
    }

    #[test]
    fn 停机理由都有话说() {
        for reason in [
            StopReason::NameTaken { attempts: 31 },
            StopReason::Permission,
            StopReason::AcceptFailed {
                code: 1234,
                attempts: 31,
            },
            StopReason::CreateFailed { code: 87 },
        ] {
            assert!(!reason.to_string().is_empty(), "{reason:?}");
        }
    }

    // ----------------------------------------------------------------------
    // 可中断 accept：等连接那一步的门
    // ----------------------------------------------------------------------

    #[test]
    fn wake_code_table() {
        assert_eq!(wake_from_wait(WAIT_OBJECT_0), Wake::Stop);
        assert_eq!(wake_from_wait(1), Wake::Pipe);
        assert_eq!(wake_from_wait(WAIT_TIMEOUT), Wake::Timeout);
        assert_eq!(wake_from_wait(WAIT_FAILED), Wake::Invalid(WAIT_FAILED));
        // 3 个以上句柄 / 乱码：不许当成"再等等"转圈。
        assert_eq!(wake_from_wait(5), Wake::Invalid(5));
    }

    #[test]
    fn gate_arm_starts_at_connect() {
        let mut g = AcceptGate::new();
        assert_eq!(g.state(), GateState::Idle);
        assert!(!g.stopping());
        assert_eq!(g.arm(), GateStep::Connect);
        assert_eq!(g.state(), GateState::Armed);
    }

    #[test]
    #[should_panic(expected = "arm 只能在 Idle")]
    fn gate_arm_twice_panics() {
        let mut g = AcceptGate::new();
        g.arm();
        g.arm();
    }

    #[test]
    #[should_panic(expected = "on_connect 只能在 Armed")]
    fn gate_connect_before_arm_panics() {
        let mut g = AcceptGate::new();
        g.on_connect(0);
    }

    #[test]
    fn gate_sync_connected_serves() {
        let mut g = AcceptGate::new();
        g.arm();
        assert_eq!(g.on_connect(0), GateStep::Serve);
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_client_beat_us_to_it_serves() {
        let mut g = AcceptGate::new();
        g.arm();
        // 535：客户端在 ConnectNamedPipe 之前就连上了 —— 成功，不是错误。
        assert_eq!(g.on_connect(ERROR_PIPE_CONNECTED), GateStep::Serve);
    }

    #[test]
    fn gate_pending_then_complete_serves() {
        let mut g = AcceptGate::new();
        g.arm();
        assert_eq!(g.on_connect(ERROR_IO_PENDING), GateStep::Wait);
        assert_eq!(g.state(), GateState::Waiting);
        assert_eq!(g.on_wake(Wake::Pipe), GateStep::Complete);
        assert_eq!(g.on_complete(0), GateStep::Serve);
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_timeout_keeps_waiting() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        // 用 INFINITE 时不该出现；真用了有限毫秒数，就接着等，不算错。
        assert_eq!(g.on_wake(Wake::Timeout), GateStep::Wait);
        assert_eq!(g.state(), GateState::Waiting);
    }

    #[test]
    fn gate_stop_before_connect_needs_no_cancel() {
        let mut g = AcceptGate::new();
        g.arm();
        assert_eq!(g.stop_requested(), GateStep::StopNow);
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_stop_while_pending_cancels() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        assert_eq!(g.stop_requested(), GateStep::Cancel);
        assert_eq!(g.state(), GateState::Draining);
        // 幂等：再叫一次还是取消，不会把状态弄乱。
        assert_eq!(g.stop_requested(), GateStep::Cancel);
    }

    #[test]
    fn gate_stop_via_wake_cancels() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        assert_eq!(g.on_wake(Wake::Stop), GateStep::Cancel);
        assert_eq!(g.state(), GateState::Draining);
    }

    #[test]
    fn gate_cancel_lost_race_reclaims_instead_of_serving() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        g.stop_requested();
        // 坑 1：取消晚了一步，连接其实建好了。既不能 Serve，也不能当"已取消"收工。
        assert_eq!(g.on_complete(0), GateStep::Reclaim);
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_cancel_lost_race_with_connected_code_reclaims() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        g.on_wake(Wake::Stop);
        assert_eq!(g.on_complete(ERROR_PIPE_CONNECTED), GateStep::Reclaim);
    }

    #[test]
    fn gate_cancel_wins_stops() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        g.stop_requested();
        assert_eq!(g.on_complete(ERROR_OPERATION_ABORTED), GateStep::StopNow);
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_cancel_after_client_fled_is_stop_not_failure() {
        // 坑 2：停止和对端走掉撞一起，这不是失败。
        for code in [ERROR_NO_DATA, ERROR_BROKEN_PIPE] {
            let mut g = AcceptGate::new();
            g.arm();
            g.on_connect(ERROR_IO_PENDING);
            g.stop_requested();
            assert_eq!(g.on_complete(code), GateStep::StopNow, "code={code}");
        }
    }

    #[test]
    fn gate_unknown_connect_error_passes_code_through() {
        // 门不二次分类：5（ACCESS_DENIED）该由 ServeLoop 判成 Permission。
        let mut g = AcceptGate::new();
        g.arm();
        assert_eq!(g.on_connect(5), GateStep::Failed(5));
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_unknown_wake_stops_instead_of_spinning() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(ERROR_IO_PENDING);
        assert_eq!(g.on_wake(Wake::Invalid(7)), GateStep::Failed(7));
        assert_eq!(g.state(), GateState::Done);
    }

    #[test]
    fn gate_reset_allows_reuse() {
        let mut g = AcceptGate::new();
        g.arm();
        g.on_connect(0);
        g.reset();
        assert_eq!(g.state(), GateState::Idle);
        assert!(!g.stopping());
        assert_eq!(g.arm(), GateStep::Connect);
    }

    #[test]
    fn gate_never_serves_after_stop() {
        // 硬不变量：任何时刻叫过停，之后一律不许 Serve。
        // 三个叫停点：还没接（Armed）、在途（Waiting）、在途且刚等到停止事件。
        for stop_at in 0..3 {
            let mut g = AcceptGate::new();
            g.arm();
            if stop_at >= 1 {
                assert_eq!(g.on_connect(ERROR_IO_PENDING), GateStep::Wait);
            }
            if stop_at == 2 {
                assert_eq!(g.on_wake(Wake::Stop), GateStep::Cancel);
            }
            assert!(
                !matches!(g.stop_requested(), GateStep::Serve),
                "stop_at={stop_at}"
            );

            // 停止之后，按当前状态把合法的后续动作全试一遍。
            match g.state() {
                GateState::Draining | GateState::Waiting => {
                    for code in [
                        0,
                        ERROR_PIPE_CONNECTED,
                        ERROR_OPERATION_ABORTED,
                        ERROR_NO_DATA,
                    ] {
                        let mut h = g;
                        assert!(
                            !matches!(h.on_complete(code), GateStep::Serve),
                            "stop_at={stop_at} code={code} 叫停之后仍给 Serve"
                        );
                    }
                    assert!(!matches!(g.stop_requested(), GateStep::Serve));
                }
                GateState::Done => {
                    // 只能是收工，不能再往回走。
                    assert_eq!(g.stop_requested(), GateStep::StopNow);
                    // 想复用必须先 reset；reset 之后才允许重新 arm。
                    let mut h = g;
                    h.reset();
                    assert_eq!(h.state(), GateState::Idle);
                }
                other => panic!("叫停之后不该停在 {other:?}"),
            }
        }
    }

    #[test]
    #[should_panic(expected = "缓冲不能是 0")]
    fn read_gate_rejects_zero_cap() {
        // 长度 0 的 ReadFile 会立刻以 0 字节完成，被翻成 EOF，把活连接判死。
        let _ = ReadGate::new(0);
    }

    #[test]
    fn read_gate_sync_completion_still_needs_result() {
        // 坑 1：ReadFile 返回 TRUE 时字节数还不在手里，必须先 GetOverlappedResult。
        let mut g = ReadGate::new(READ_BUF);
        assert_eq!(g.arm(), IoStep::Issue);
        assert_eq!(g.on_issue(0), IoStep::Complete);
        assert_eq!(g.state(), IoState::Waiting);
        assert_eq!(g.on_complete(0, 5), IoStep::Deliver(5));
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_pending_then_completes() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        assert_eq!(g.on_issue(ERROR_IO_PENDING), IoStep::Wait);
        assert_eq!(g.on_wake(Wake::Pipe), IoStep::Complete);
        assert_eq!(g.on_complete(0, 1024), IoStep::Deliver(1024));
    }

    #[test]
    fn read_gate_zero_bytes_is_eof_not_idle() {
        // 坑 4：覆盖读不会报"没数据"，0 字节只能是对端关了。
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        g.on_wake(Wake::Pipe);
        assert_eq!(g.on_complete(0, 0), IoStep::Eof);
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_broken_pipe_on_issue_is_eof() {
        // 同步句柄上对端已经走了时，ReadFile 会直接给 109。
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        assert_eq!(g.on_issue(ERROR_BROKEN_PIPE), IoStep::Eof);
    }

    #[test]
    fn read_gate_broken_pipe_on_complete_is_eof() {
        for code in [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED] {
            let mut g = ReadGate::new(READ_BUF);
            g.arm();
            g.on_issue(ERROR_IO_PENDING);
            g.on_wake(Wake::Pipe);
            assert_eq!(g.on_complete(code, 0), IoStep::Eof, "code={code}");
        }
    }

    #[test]
    fn read_gate_real_error_passes_code_through() {
        // 门不二次分类：5（ACCESS_DENIED）原样上交，由上层记一笔。
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        g.on_wake(Wake::Pipe);
        assert_eq!(g.on_complete(5, 0), IoStep::Failed(5));
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_stop_before_issue_needs_no_cancel() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        assert_eq!(g.stop_requested(), IoStep::StopNow);
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_stop_while_pending_cancels() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        assert_eq!(g.stop_requested(), IoStep::Cancel);
        assert_eq!(g.state(), IoState::Draining);
        // 幂等：再叫一次还是取消，状态不乱。
        assert_eq!(g.stop_requested(), IoStep::Cancel);
        assert_eq!(g.state(), IoState::Draining);
    }

    #[test]
    fn read_gate_stop_via_wake_cancels() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        assert_eq!(g.on_wake(Wake::Stop), IoStep::Cancel);
        assert_eq!(g.state(), IoState::Draining);
    }

    #[test]
    fn read_gate_cancel_late_with_data_discards() {
        // 坑 3：取消晚了一步，4 KiB 其实已经到了 —— 丢，不交给解码器。
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        g.stop_requested();
        assert_eq!(g.on_complete(0, 4096), IoStep::StopNow);
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_cancel_wins_stops() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        g.on_wake(Wake::Stop);
        assert_eq!(g.on_complete(ERROR_OPERATION_ABORTED, 0), IoStep::StopNow);
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_cancel_after_peer_fled_is_stop_not_failure() {
        for code in [ERROR_BROKEN_PIPE, ERROR_NO_DATA] {
            let mut g = ReadGate::new(READ_BUF);
            g.arm();
            g.on_issue(ERROR_IO_PENDING);
            g.stop_requested();
            assert_eq!(g.on_complete(code, 0), IoStep::StopNow, "code={code}");
        }
    }

    #[test]
    fn read_gate_timeout_keeps_waiting() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        assert_eq!(g.on_wake(Wake::Timeout), IoStep::Wait);
        assert_eq!(g.state(), IoState::Waiting);
        // 等到超时之后照样能收尾，不会卡在"只认 IO 事件"上。
        assert_eq!(g.on_wake(Wake::Pipe), IoStep::Complete);
    }

    #[test]
    fn read_gate_unknown_wake_stops_instead_of_spinning() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(ERROR_IO_PENDING);
        assert_eq!(g.on_wake(Wake::Invalid(9)), IoStep::Failed(9));
        assert_eq!(g.state(), IoState::Done);
    }

    #[test]
    fn read_gate_reset_allows_reuse() {
        let mut g = ReadGate::new(READ_BUF);
        g.arm();
        g.on_issue(0);
        g.on_complete(0, 12);
        g.reset();
        assert_eq!(g.state(), IoState::Idle);
        assert!(!g.stopping());
        assert_eq!(g.arm(), IoStep::Issue);
    }

    #[test]
    fn read_gate_never_delivers_after_stop() {
        // 硬不变量：任何时刻叫过停，之后一律不许 Deliver（半截数据进解码器 =
        // teardown 时一条假协议错）。三个叫停点：刚 arm、在途、在途且停止事件先亮。
        for stop_at in 0..3 {
            let mut g = ReadGate::new(READ_BUF);
            g.arm();
            if stop_at >= 1 {
                assert_eq!(g.on_issue(ERROR_IO_PENDING), IoStep::Wait);
            }
            if stop_at == 2 {
                assert_eq!(g.on_wake(Wake::Stop), IoStep::Cancel);
            }
            assert!(
                !matches!(g.stop_requested(), IoStep::Deliver(_)),
                "stop_at={stop_at}"
            );

            match g.state() {
                IoState::Draining => {
                    for (code, bytes) in [
                        (0, 0),
                        (0, 4096),
                        (ERROR_OPERATION_ABORTED, 0),
                        (ERROR_BROKEN_PIPE, 0),
                        (5, 0),
                    ] {
                        let mut h = g;
                        assert!(
                            !matches!(h.on_complete(code, bytes), IoStep::Deliver(_)),
                            "stop_at={stop_at} code={code} bytes={bytes} 叫停之后仍给 Deliver"
                        );
                    }
                    assert!(!matches!(g.stop_requested(), IoStep::Deliver(_)));
                }
                IoState::Done => {
                    assert_eq!(g.stop_requested(), IoStep::StopNow);
                    let mut h = g;
                    h.reset();
                    assert_eq!(h.state(), IoState::Idle);
                }
                other => panic!("叫停之后不该停在 {other:?}"),
            }
        }
    }

    // ---- 写门：可中断写 ----

    #[test]
    fn 写门新造出来是空的() {
        let g = WriteGate::new();
        assert_eq!(g.state(), WriteState::Idle);
        assert!(!g.stopping());
        assert_eq!(g.chunk(), 0);
        assert_eq!(WriteGate::default().state(), WriteState::Idle);
    }

    #[test]
    #[should_panic(expected = "0 字节写会立刻以 0 字节完成")]
    fn 写门空段不许发() {
        let _ = WriteGate::new().arm(0);
    }

    #[test]
    fn 写同步完成也要取结果() {
        let mut g = WriteGate::new();
        assert_eq!(g.arm(64), WriteStep::Issue);
        assert_eq!(g.chunk(), 64);
        assert_eq!(
            g.on_issue(0),
            WriteStep::Complete,
            "同步返回只说明「好了」，字节数还得从覆盖结构取"
        );
        assert_eq!(g.state(), WriteState::Waiting);
        assert_eq!(g.on_complete(0, 64), WriteStep::Written(64));
        assert_eq!(g.state(), WriteState::Done);
    }

    #[test]
    fn 挂起的写走等与取结果() {
        let mut g = WriteGate::new();
        let _ = g.arm(10);
        assert_eq!(g.on_issue(ERROR_IO_PENDING), WriteStep::Wait);
        assert_eq!(g.on_wake(Wake::Timeout), WriteStep::Wait);
        assert_eq!(g.on_wake(Wake::Pipe), WriteStep::Complete);
        assert_eq!(g.on_complete(0, 10), WriteStep::Written(10));
    }

    #[test]
    fn 短写真不是错要接着写() {
        let mut g = WriteGate::new();
        let _ = g.arm(100);
        let _ = g.on_issue(ERROR_IO_PENDING);
        let _ = g.on_wake(Wake::Pipe);
        assert_eq!(
            g.on_complete(0, 30),
            WriteStep::Written(30),
            "管道缓冲满时只写一半是常态，不是失败"
        );
        // 剩下的 70 字节从断点续交：新的一段，长度是剩下的（不是整条帧）
        g.reset();
        assert_eq!(g.arm(70), WriteStep::Issue);
        let _ = g.on_issue(0);
        assert_eq!(g.on_complete(0, 70), WriteStep::Written(70));
    }

    #[test]
    fn 零字节写成功算停滞不算写完() {
        let mut g = WriteGate::new();
        let _ = g.arm(8);
        let _ = g.on_issue(0);
        assert_eq!(
            g.on_complete(0, 0),
            WriteStep::Stalled,
            "0 字节写成功不能当「写完了」：调用方会原地重发同一段，转成满速空转"
        );
        assert_eq!(g.state(), WriteState::Done, "停滞之后不许再发，先断开");
    }

    #[test]
    fn 写失败也把已写字节报出来() {
        let mut g = WriteGate::new();
        let _ = g.arm(40);
        let _ = g.on_issue(ERROR_IO_PENDING);
        let _ = g.on_wake(Wake::Pipe);
        assert_eq!(
            g.on_complete(ERROR_NO_DATA, 12),
            WriteStep::Failed {
                code: ERROR_NO_DATA,
                written: 12
            },
            "错之前发出去的字节不许丢账"
        );
    }

    #[test]
    fn 发写就失败不欠账() {
        let mut g = WriteGate::new();
        let _ = g.arm(40);
        assert_eq!(
            g.on_issue(ERROR_BROKEN_PIPE),
            WriteStep::Failed {
                code: ERROR_BROKEN_PIPE,
                written: 0
            }
        );
        assert_eq!(g.state(), WriteState::Done);
    }

    #[test]
    fn 认不得的等待码是真错() {
        let mut g = WriteGate::new();
        let _ = g.arm(4);
        let _ = g.on_issue(ERROR_IO_PENDING);
        assert_eq!(
            g.on_wake(Wake::Invalid(6)),
            WriteStep::Failed {
                code: 6,
                written: 0
            }
        );
    }

    #[test]
    fn 叫停时没有在途写直接收工() {
        let mut g = WriteGate::new();
        assert_eq!(g.stop_requested(), WriteStep::StopNow { written: 0 });
        assert!(g.stopping());
        assert_eq!(g.state(), WriteState::Done);

        // 已经 arm 还没发也同一条路：没有字节上过线
        let mut g = WriteGate::new();
        let _ = g.arm(32);
        assert_eq!(g.stop_requested(), WriteStep::StopNow { written: 0 });
    }

    #[test]
    fn 叫停时正在等要取消再收尾() {
        let mut g = WriteGate::new();
        let _ = g.arm(32);
        let _ = g.on_issue(ERROR_IO_PENDING);
        assert_eq!(g.stop_requested(), WriteStep::Cancel);
        assert_eq!(g.state(), WriteState::Draining);
        assert_eq!(
            g.on_complete(ERROR_OPERATION_ABORTED, 0),
            WriteStep::StopNow { written: 0 },
            "取消成功（995 / 0 字节）是正常收尾"
        );
        assert_eq!(g.state(), WriteState::Done);
    }

    #[test]
    fn 取消晚一步字节还是出去了必须报账() {
        let mut g = WriteGate::new();
        let _ = g.arm(48);
        let _ = g.on_issue(ERROR_IO_PENDING);
        let _ = g.on_wake(Wake::Stop);
        assert_eq!(
            g.on_complete(0, 48),
            WriteStep::StopNow { written: 48 },
            "整段其实已经写完：这 48 字节确实上过线，不报就是重复帧"
        );
        assert_eq!(g.state(), WriteState::Done);
    }

    #[test]
    fn 收尾时报错也不改结论() {
        let mut g = WriteGate::new();
        let _ = g.arm(16);
        let _ = g.on_issue(ERROR_IO_PENDING);
        let _ = g.on_wake(Wake::Stop);
        assert_eq!(
            g.on_complete(ERROR_OPERATION_ABORTED, 7),
            WriteStep::StopNow { written: 7 }
        );
    }

    #[test]
    fn 叫停之后绝不再发写() {
        for stop_at in [
            WriteState::Idle,
            WriteState::Armed,
            WriteState::Waiting,
            WriteState::Draining,
            WriteState::Done,
        ] {
            let mut g = WriteGate::new();
            match stop_at {
                WriteState::Idle => {}
                WriteState::Armed => {
                    let _ = g.arm(8);
                }
                WriteState::Waiting => {
                    let _ = g.arm(8);
                    let _ = g.on_issue(ERROR_IO_PENDING);
                }
                WriteState::Draining => {
                    let _ = g.arm(8);
                    let _ = g.on_issue(ERROR_IO_PENDING);
                    let _ = g.stop_requested();
                }
                WriteState::Done => {
                    let _ = g.arm(8);
                    let _ = g.on_issue(0);
                    let _ = g.on_complete(0, 8);
                }
            }
            assert_eq!(g.state(), stop_at);
            let first = g.stop_requested();
            assert!(
                !matches!(first, WriteStep::Issue | WriteStep::Wait),
                "stop_at={stop_at:?} 叫停还给 {first:?}"
            );
            // 取消之后那次收尾结果喂进去也只能报账，不能再发
            if first == WriteStep::Cancel {
                for (code, written) in [(ERROR_OPERATION_ABORTED, 0usize), (0, 8), (109, 3)] {
                    let mut h = g;
                    let step = h.on_complete(code, written);
                    assert!(
                        !matches!(
                            step,
                            WriteStep::Issue | WriteStep::Wait | WriteStep::Written(_)
                        ),
                        "stop_at={stop_at:?} code={code} 叫停之后仍给出发写"
                    );
                    assert!(
                        matches!(step, WriteStep::StopNow { .. } | WriteStep::Failed { .. }),
                        "stop_at={stop_at:?} code={code} 收尾只许报账，实际 {step:?}"
                    );
                }
            }
            assert!(!matches!(g.stop_requested(), WriteStep::Issue));
        }
    }

    #[test]
    #[should_panic(expected = "超过这次交出去的")]
    fn 报的字节数超过交出去的当场炸() {
        let mut g = WriteGate::new();
        let _ = g.arm(8);
        let _ = g.on_issue(ERROR_IO_PENDING);
        let _ = g.on_complete(0, 9);
    }

    #[test]
    #[should_panic(expected = "arm 只能在 Idle")]
    fn 用过的写门不重置不许再发() {
        let mut g = WriteGate::new();
        let _ = g.arm(4);
        let _ = g.on_issue(0);
        let _ = g.on_complete(0, 4);
        let _ = g.arm(4);
    }

    #[test]
    fn 写门重置之后能复用() {
        let mut g = WriteGate::new();
        let _ = g.arm(4);
        let _ = g.on_issue(0);
        let _ = g.on_complete(0, 4);
        g.reset();
        assert_eq!(g.state(), WriteState::Idle);
        assert_eq!(g.chunk(), 0);
        assert_eq!(g.arm(4), WriteStep::Issue);
    }

    #[test]
    fn 写门的段长每次由调用方给() {
        let mut g = WriteGate::new();
        for len in [1usize, 8 * 1024, 64 * 1024] {
            let _ = g.arm(len);
            assert_eq!(g.chunk(), len);
            let _ = g.on_issue(0);
            assert_eq!(g.on_complete(0, len), WriteStep::Written(len));
            g.reset();
        }
    }
}
