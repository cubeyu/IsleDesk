//! 内核的 IPC 线程：**第一次真去听那条管道**。
//!
//! 到上一批为止，总装线的每一段都齐了——`Host` 出动作、`PipeTransport` 做动作、
//! `serve` 照表转、`KernelResponder` 会答话——**可没有一处代码去把它们接起来**。
//! 设置台一连 `\\.\pipe\IsleDesk.Kernel.Ipc` 就是空的：没有人 `CreateNamedPipeW`。
//! 这一层补的就是那根线程。
//!
//! ## 三条定死
//!
//! 1. **IPC 起不来不许影响桌面**。管道建不起来（名字被占、权限不够、事件建不出来）
//!    只打一行日志，四表面照常起。为了让设置台能连上而把桌面拖下水，是本末倒置。
//! 2. **开关变化在落实之后才回灌**。`Seats` 答复的是"现在哪几块在跑"，所以 `update`
//!    必须排在 `Kernel::realize` 之后——排在前面，`Seats` 会在表面其实没起来的时候
//!    说它起来了。这是这一层最容易写错的一处。
//! 3. **退出先喊停、再等线程**。停止标志是手动复位事件（见 `pipe_driver` 模块文档），
//!    置一次就一直亮着；`serve` 正在 `WaitForMultipleObjects` 里等，会立刻返回。
//!
//! ## 这一层没验到的东西（不写绿）
//!
//! - 真机上"设置台连上来 → 问健康 → 拿到答复"这条路**一次都没跑过**：Linux 上编不到，
//!   真机验收仍卡在隔离路径。
//! - `serve` 里 `Wait(ms)` 的退避粒度、`CancelIoEx` 的延迟、客户端半路挂掉的表现，
//!   全都没有真机数据。
//! - 线程 panic 只会在 `stop()` 的 `join` 里被看见；`serve` 不 panic 的假设没有测试兜。
//! - **落盘不等于热生效**。`ApplyConfig` 现在会写到 `paths::config_path()`，可内核自己不读
//!   这份配置，`Kernel::reload` 也只重读 `components.toml`——所以写盘只保证"存住了、下次启动
//!   生效"，同一次运行内改了外观/主题不会立刻反映到表面。热生效要么内核也读 config，要么
//!   走一条 `Update::Config` 回灌，两条都还没做。
//! - "设置台存一次 → 盘上多一份 → 重启读回来"这条整链没在真机上走过。

use std::sync::mpsc::{channel, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use isle_core::ipc_driver::serve;
use isle_core::ipc_host::Host;
use isle_core::respond::KernelResponder;
use isle_core::respond_live::{LiveResponder, Update};
use isle_core::Components;
use isle_win32::pipe_driver::{PipeTransport, StopFlag};

/// 停 IPC 线程后的等待上限。与表面那侧的 `STOP_WAIT_MS` 同量级。
const STOP_WAIT_MS: u64 = 3000;

/// 读缓冲：与 `isle_core::pipe_io::READ_BUF` 同值（8 KiB）。
///
/// 一帧最大可以到 1 MiB，所以这里不是"一次读完一帧"，是"一次读一块，交给增量解码器拼"。
const READ_CAP: usize = 8 * 1024;

/// 内核里那根 IPC 线程的把手。
///
/// `spawn` 失败时拿到的是一个**空的**把手：`update` 静默丢弃、`stop` 什么也不做。
/// 这样 `run()` 里不需要为"IPC 没起来"写第二套分支。
pub struct KernelIpc {
    tx: Option<Sender<Update>>,
    stop: Option<StopFlag>,
    handle: Option<JoinHandle<()>>,
}

impl KernelIpc {
    /// 起线程。`components` 是**启动时真读到的那份**，不是 `all_enabled()`。
    pub fn spawn(components: Components) -> Self {
        let mut transport = match PipeTransport::new(READ_CAP) {
            Ok(t) => t,
            Err(e) => {
                println!("内核: IPC 管道建不起来（{e}）——设置台这次连不上，四个表面照常跑");
                return Self::off();
            }
        };
        let stop = match transport.stop_flag() {
            Ok(f) => f,
            Err(e) => {
                println!("内核: IPC 停止标志复制不出来（{e}）——不起 IPC 线程");
                return Self::off();
            }
        };

        let (tx, rx) = channel::<Update>();
        // 落盘目标 = 全产品唯一那份配置（`bins/isled` 启动时 `config::load` 读的、设置台写的
        // 都是它）。内核自己不消费这份配置，但"设置台存下来的东西要留在盘上"这条得由握管道
        // 的这一侧负责——不接这一根，存下去的配置只活在内存里，重启即丢。
        let config_path = isle_core::paths::config_path();
        let mut responder = LiveResponder::new(
            KernelResponder::with_components(components).with_store(&config_path),
            rx,
        );
        println!(
            "内核: IPC 线程起，管道 {}（读缓冲 {READ_CAP} B，一实例，拒绝远程客户端）",
            isle_core::pipe_io::KERNEL_PIPE
        );
        println!("内核: ApplyConfig 落盘目标 {}", config_path.display());

        let handle = thread::spawn(move || {
            let mut host = Host::new();
            let end = serve(&mut host, &mut transport, &mut responder);
            match end {
                Some(reason) => println!("内核: IPC 收工（{reason:?}）"),
                None => println!("内核: IPC 走到 Halt（不再有下一步动作）"),
            }
            let inner = responder.inner();
            println!(
                "内核: IPC 记账 answered={} refused={} applied={} superseded={} 会话={} 帧={} 丢弃={} 失败={}",
                inner.answered(),
                inner.refused(),
                responder.applied(),
                responder.superseded(),
                host.sessions(),
                host.frames(),
                host.dropped(),
                host.failures()
            );
        });

        Self {
            tx: Some(tx),
            stop: Some(stop),
            handle: Some(handle),
        }
    }

    /// 没起来的那份。
    fn off() -> Self {
        Self {
            tx: None,
            stop: None,
            handle: None,
        }
    }

    /// 表面开关变了（**落实之后**调）。线程已经收了（管道建不起来 / 已停）就静默丢弃。
    pub fn update(&self, components: Components) {
        let Some(tx) = &self.tx else {
            return;
        };
        if tx.send(Update::Components(components)).is_err() {
            println!("内核: IPC 线程已不在，这次的开关更新丢弃");
        }
    }

    /// 喊停并等线程退。重复调用无副作用。
    ///
    /// 停止标志要**等到 `join` 之后**才放：它是手动复位事件，句柄一关，`serve` 里那个
    /// `WaitForMultipleObjects` 就会等在一个已经没了的对象上。
    pub fn stop(&mut self) {
        let flag = self.stop.take();
        if let Some(f) = &flag {
            f.raise();
        }
        let Some(handle) = self.handle.take() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_millis(STOP_WAIT_MS);
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if handle.is_finished() {
            match handle.join() {
                Ok(()) => println!("内核: IPC 线程已退出"),
                Err(_) => println!("内核: IPC 线程 panic（serve 中途崩了）"),
            }
        } else {
            println!("内核: IPC 线程 {STOP_WAIT_MS}ms 内没退——不再等它，进程退出时一起收");
        }
        drop(flag);
    }
}

impl Drop for KernelIpc {
    fn drop(&mut self) {
        self.stop();
    }
}
