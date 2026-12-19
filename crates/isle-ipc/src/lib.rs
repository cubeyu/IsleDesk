//! IsleDesk 设置台 ↔ 内核命名管道协议内核（`isle-ipc`）。
//!
//! 落地 `docs/开发文档-v1.0/05-Surface契约.md` §5.6 的四件事：消息信封（§5.6.2）、
//! 消息体 schema（§5.6.2 的 `payload` 字段）、版本协商（§5.6.4）、每连接限流（§5.6.6）。**只做纯逻辑**：不建管道、不碰
//! `windows-sys`、不读时钟 —— 时刻从入参进来，所以整层能在 Linux CI 上逐毫秒单测。
//! 传输（`CreateNamedPipeW` / `ConnectNamedPipe` / 覆盖 IO）与鉴权（§5.6.5 的 SID /
//! 完整性级别）留给 `isle-win32`，本 crate 不猜它们的行为。
//!
//! ## 规格没写死、本文实现决定的三件事
//!
//! 规格给的是「字段与语义」，没有给字节序、单帧上限、坏帧之后怎么办。这三件必须定死，
//! 否则服务端与设置台各写一套就会在真机上互不认账：
//!
//! 1. **`magic` 直写 ASCII `"ISLD"`（即该 32 位值按大端解释），其余 4 字节整数
//!    （`seq` / `len` / `crc32`）取小端**。理由：`magic` 是人要在 hexdump 里认的标签，
//!    而 §5.6.2 给的值 `0x49534C44` 逐字节读出来正是 `ISLD`；如果连它也小端写，
//!    线上会变成 `DLIS`，每次查问题都要翻一次文档。整数取小端是因为 Windows 就是小端
//!    平台，省一次翻转。规格没规定字节序，故整条在此标为本文实现值。
//! 2. **单帧 payload 上限 1 MiB**（[`MAX_PAYLOAD`]）。超了按「流已失帧」处理并断开：
//!    `len` 是 32 位、对端可以声称 4 GiB，照单全收等于给对方一个内存放大入口。
//!    1 MiB 对配置下发 / 健康查询这类消息有四个数量级富余。
//! 3. **每条请求的等待上限 2 s**（[`client::REQUEST_TIMEOUT_MS`]）。§5.6 只说「每请求对应一响应」，
//!    没说等不到怎么办；不留上限，设置台在管道半死时会一直挂一条永不回来的请求。超时由
//!    调用方给的 `now_ms` 判定，本模块不起线程、不读时钟。
//! 4. **CRC 失败只丢这一条，不丢连接；头部本身不合法（magic / version / type / len）
//!    则整条连接作废**。前者与 §5.6 错误表 `E_CRC → 丢弃该消息，请求重发` 一致；
//!    后者是定帧已经不可信 —— 头部坏了就不知道下一帧从哪开始，继续读只会在垃圾里猜。
//! 5. **`payload` 是二进制 schema，`[kind u8][body]`，配置与状态的内容一律用 `bytes`
//!    原样搬**。§5.6.2 把 schema 的归属划给本 crate，§5.6.3 却只给了用途没给字段，
//!    所以这一层由 [`payload`] 定：五个请求、两个响应、四类事件；配置 dict 与席位 /
//!    健康结构各自留在自己的 crate，IPC 不定义第二份。详见 [`payload`] 模块文档。
//! 6. **出站字节有队列与上限（4 MiB）**。`write` 可以只写进去一半（Windows 命名管道缓冲区满时
//!    就是短写），`write_all` 在阻塞句柄上会把整个内核卡在一条应答上；所以帧先入
//!    [`link::Outbox`]，写进去多少扣多少，写不动就留到下一轮，队列满了就是背压、不无限涨。
//!
//! 另有一条 **v1 收窄**：§5.6.3 的「请求-响应」两个方向都允许发请求，v1 只实现设置台发起，
//! 内核主动说的事一律走 `Event`；入站 `Request` 两侧都判方向错误。要开内核发请求得给两侧
//! 各加一个应答方状态机，记在 [`client`] 的模块文档里。
//!
//! ## 一帧长什么样
//!
//! ```text
//!  0        4   5        9   10       14            14+len  18+len
//!  +--------+---+--------+---+--------+-------------+-------+
//!  | magic  | v |  seq   | t |  len   |  payload    | crc32 |
//!  +--------+---+--------+---+--------+-------------+-------+
//!    u32 LE   u8  u32 LE   u8  u32 LE                 u32 LE
//! ```
//!
//! `crc32` 覆盖 **头部 14 字节 + payload**，不含它自己（§5.6.2 的字段顺序里 crc 在 payload
//! 之后，自然就排除了自覆盖）。

#![forbid(unsafe_code)]

pub mod client;
pub mod crc32;
pub mod envelope;
pub mod inbox;
pub mod link;
pub mod payload;
pub mod rate;
pub mod session;

pub use client::{ClientOutcome, ClientSession, Pending, REQUEST_TIMEOUT_MS};
pub use crc32::crc32;
pub use envelope::{
    Decoder, Envelope, Fatal, FrameError, Kind, HEADER_LEN, MAGIC, MAX_PAYLOAD, VERSION,
};
pub use inbox::{Inbox, Pumped, DEFAULT_READS_PER_PUMP, DEFAULT_READ_BUF};
pub use link::{Outbox, QueueError, DEFAULT_MAX_QUEUED, MAX_FRAME_LEN};
pub use payload::{Error as PayloadError, Event, Request, Response, MAX_STR};
pub use rate::{RateLimiter, MESSAGES_PER_SECOND};
pub use session::{CloseReason, Outcome, Role, ServerSession};
