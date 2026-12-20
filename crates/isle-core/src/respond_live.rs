//! 把**运行期变了的开关**灌进应答者。
//!
//! [`KernelResponder`] 自己不认识线程：它只是一份状态加一组答复规则。可内核是个一进程
//! 多表面的东西——`components.toml` 一改，表面会起停，那份"现在哪几块在跑"的状态就
//! 变了。如果应答者手上还留着启动时那份，`Seats` 会照着旧账回答，设置台就会拿到一个
//! **看起来正常、其实在骗人**的答复。这一层就是那条回灌线。
//!
//! ## 为什么是通道，不是 `Arc<Mutex<Components>>`
//!
//! 1. **写的人只有一个**（内核主循环，落实完配置之后写的），读的人也只有一个
//!    （IPC 线程，答复之前读的）。两把锁去护一个单写单读，只会多出"锁里等一下"。
//! 2. **不许让主循环等 IPC**。IPC 线程可能在写一个背压住的连接上卡着；主循环要是去抢
//!    同一把锁，桌面就会跟着一起卡。通道的 `send` 是不阻塞的。
//! 3. **时序要说清楚**：更新**在答复开头落地**，所以一条答复反映的是"这条请求被答复
//!    的那一刻"内核已经落实的配置，不是"请求到达的那一刻"的。中间隔着几毫秒，方向是
//!    更新而不是更旧——这正是想要的。
//!
//! ## 攒了一串只落最后一条
//!
//! 每一条 `Update::Components` 都是**全量开关**，不是增量。所以队列里排三条，等价于
//! 只落最后一条；前面两条记进 [`LiveResponder::superseded`]。这个数不是装饰：它一直
//! 在涨，说明主循环改配置的速度远快于设置台来问的速度，那时候该看的是主循环，而不是
//! 应答层。
//!
//! ## 这一层没验到的东西
//!
//! 真线程上的时序（主循环 `send` 与 IPC 线程 `try_recv` 撞在一起）没跑过——单测全在
//! 一根线程里先后调用。通道本身是 `std::sync::mpsc`，语义由标准库保证，但"内核在第
//! N 毫秒改配置、设置台在第 N+k 毫秒看到"这个链路没在真机上量过。

use std::sync::mpsc::Receiver;

use crate::components::Components;
use crate::ipc_driver::Responder;
use crate::respond::KernelResponder;
use isle_ipc::Envelope;

/// 内核主循环往应答者里灌的东西。目前只有一种：表面开关的全量状态。
///
/// 保留成枚举而不是直接 `Components`：配置一旦也走这条路（`ApplyConfig` 之后要让内核
/// 真的去落盘 / 真的去改表面），它得能带着"这是哪一类变更"进来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    /// 五个表面开关的全量状态（内核落实完之后的那一份）。
    Components(Components),
}

/// 带回灌的应答者：外面套一层 [`KernelResponder`]，答复之前先把队列灌进去。
#[derive(Debug)]
pub struct LiveResponder {
    inner: KernelResponder,
    rx: Receiver<Update>,
    applied: u64,
    superseded: u64,
}

impl LiveResponder {
    /// `inner` 是启动时那份（应当来自真读到的 `components.toml`，不是 `all_enabled()`）。
    pub fn new(inner: KernelResponder, rx: Receiver<Update>) -> Self {
        Self {
            inner,
            rx,
            applied: 0,
            superseded: 0,
        }
    }

    /// 里面的应答者。日志与测试要看它现在到底握着什么。
    pub fn inner(&self) -> &KernelResponder {
        &self.inner
    }

    /// 状态被替换过几次（不是"收到几条"，是"真的换了几次"）。
    pub fn applied(&self) -> u64 {
        self.applied
    }

    /// 因为后面还有更新而没落地的条数。
    pub fn superseded(&self) -> u64 {
        self.superseded
    }

    /// 把队列灌进 `inner`。返回是否真的换了状态。
    ///
    /// `Disconnected` 不算错：内核那边把发送端丢了，只意味着"不会再有更新"，
    /// 手上这份继续用。
    pub fn pump(&mut self) -> bool {
        let mut latest: Option<Update> = None;
        // `Disconnected` 与 `Empty` 一样是"这轮没得灌"：内核那边把发送端丢了，只意味着
        // 不会再有更新，手上这份继续用。
        while let Ok(u) = self.rx.try_recv() {
            if latest.is_some() {
                self.superseded = self.superseded.wrapping_add(1);
            }
            latest = Some(u);
        }
        let Some(Update::Components(c)) = latest else {
            return false;
        };
        // 一样就不动：`applied` 要数"真的变了"，否则它只是在数请求数。
        if self.inner.components() == c {
            return false;
        }
        self.inner.set_components(c);
        self.applied = self.applied.wrapping_add(1);
        true
    }
}

impl Responder for LiveResponder {
    fn respond(&mut self, req: &Envelope, host: &mut crate::ipc_host::Host) {
        // 先灌、后答：一条答复不许反映比"被答复那一刻"更旧的配置。
        self.pump();
        self.inner.respond(req, host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{Surface, SurfaceToggle};
    use crate::ipc_host::Host;
    use crate::respond::SEATS_LAYOUT;
    use isle_ipc::{Envelope, Request};
    use std::sync::mpsc::channel;

    fn off(mut c: Components, s: Surface) -> Components {
        let t = SurfaceToggle { enabled: false };
        match s {
            Surface::Bar => c.bar = t,
            Surface::Dock => c.dock = t,
            Surface::Island => c.island = t,
            Surface::Stage => c.stage = t,
            Surface::Widgets => c.widgets = t,
        }
        c
    }

    /// 席位答复里第 `i` 块的 `enabled` 字节（布局 `[layout][count]([i][en][impl])*`）。
    fn enabled_at(body: &[u8], i: usize) -> u8 {
        body[2 + i * 3 + 1]
    }

    #[test]
    fn 队列里的开关在答复前落地() {
        let (tx, rx) = channel();
        let mut r = LiveResponder::new(KernelResponder::new(), rx);
        let c = off(Components::all_enabled(), Surface::Dock);
        tx.send(Update::Components(c)).unwrap();
        assert!(r.pump(), "应当真的换了状态");
        assert_eq!(r.applied(), 1);
        let body = r.inner().seats_body();
        assert_eq!(body[0], SEATS_LAYOUT);
        assert_eq!(enabled_at(&body, 1), 0, "dock 已经关了");
        assert_eq!(enabled_at(&body, 0), 1, "bar 还开着");
    }

    #[test]
    fn 启动值就是答复的起点() {
        let (_tx, rx) = channel();
        let seeded = off(Components::all_enabled(), Surface::Island);
        let mut r = LiveResponder::new(KernelResponder::with_components(seeded), rx);
        assert!(!r.pump(), "没有更新，不该动");
        let body = r.inner().seats_body();
        assert_eq!(enabled_at(&body, 2), 0, "island 按启动值关着");
        assert_eq!(r.applied(), 0);
    }

    #[test]
    fn 攒了三条只落最后一条() {
        let (tx, rx) = channel();
        let mut r = LiveResponder::new(KernelResponder::new(), rx);
        let all = Components::all_enabled();
        tx.send(Update::Components(off(all, Surface::Bar))).unwrap();
        tx.send(Update::Components(off(all, Surface::Dock)))
            .unwrap();
        tx.send(Update::Components(off(all, Surface::Stage)))
            .unwrap();
        assert!(r.pump());
        assert_eq!(r.applied(), 1, "只换一次");
        assert_eq!(r.superseded(), 2, "前两条被后一条顶掉");
        let body = r.inner().seats_body();
        assert_eq!(enabled_at(&body, 0), 1, "bar 这条被顶掉了，仍开着");
        assert_eq!(enabled_at(&body, 1), 1, "dock 也一样");
        assert_eq!(enabled_at(&body, 3), 0, "stage 是最后一条，关着");
    }

    #[test]
    fn 值没变不算换过() {
        let (tx, rx) = channel();
        let mut r = LiveResponder::new(KernelResponder::new(), rx);
        tx.send(Update::Components(Components::all_enabled()))
            .unwrap();
        assert!(!r.pump(), "与启动值一样，不算换");
        assert_eq!(r.applied(), 0);
        assert_eq!(r.superseded(), 0, "被顶掉的才算 superseded");
    }

    #[test]
    fn 发送端丢掉之后照常答() {
        let (tx, rx) = channel();
        let mut r = LiveResponder::new(KernelResponder::new(), rx);
        drop(tx);
        let mut h = Host::new();
        let req = Envelope::request(1, Request::Seats.encode());
        Responder::respond(&mut r, &req, &mut h);
        let body = r.inner().seats_body();
        assert_eq!(body[1], 5, "五块仍全列");
        assert_eq!(r.applied(), 0);
    }

    #[test]
    fn 答复走的是灌进去之后的状态() {
        let (tx, rx) = channel();
        let mut r = LiveResponder::new(KernelResponder::new(), rx);
        tx.send(Update::Components(off(
            Components::all_enabled(),
            Surface::Widgets,
        )))
        .unwrap();
        // 走 `Responder::respond`（真的入队那条路）：答复里的席位必须已经是新的。
        let mut h = Host::new();
        let req = Envelope::request(1, Request::Seats.encode());
        Responder::respond(&mut r, &req, &mut h);
        assert_eq!(r.applied(), 1, "答复开头灌进去了");
        let body = r.inner().seats_body();
        assert_eq!(enabled_at(&body, 4), 0, "widgets 关着");
    }
}
