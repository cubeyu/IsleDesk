//! 两侧一起跑：把 `ClientSession` 与 `ServerSession` 背靠背接成一条内存管道。
//!
//! 单侧的 71 条单测各自盯自己那一端，**两端从没在同一次对话里跑过**。协议最容易错的
//! 地方恰恰在接缝上：`seq` 归谁管、应答回带哪个号、事件算不算待答、字节被管道切碎
//! 之后两侧还认不认。这些只能两端一起跑才看得见，而且不需要真命名管道 —— 真管道唯一
//! 多出来的是 `ReadFile` 的边界，那个由「逐字节投递」这条模拟掉。

use isle_ipc::{
    ClientOutcome, ClientSession, Envelope, Event, Outcome, Request, Response, ServerSession,
    MAX_PAYLOAD,
};

/// 一条内存管道里的两端。字节流是显式的一进一出，和真实管道一样没有共享内存。
struct Rig {
    client: ClientSession,
    server: ServerSession,
    now: u64,
}

impl Rig {
    fn new() -> Self {
        Self {
            client: ClientSession::new(),
            server: ServerSession::new(),
            now: 0,
        }
    }

    /// 设置台发一条请求，字节立刻落到内核侧；返回分配到的 `seq` 与内核那次的产出。
    fn send(&mut self, payload: Vec<u8>) -> (u32, Outcome) {
        let env = self.client.request(payload, self.now).expect("连接还在");
        let seq = env.seq;
        let bytes = env.encode();
        let out = self.server.feed(&bytes, self.now);
        assert!(out.close.is_none(), "内核不该因为一条正常请求断连");
        (seq, out)
    }

    /// 内核回一条响应。
    fn reply(&mut self, seq: u32, payload: Vec<u8>) -> ClientOutcome {
        let bytes = Envelope::response(seq, payload).encode();
        self.client.feed(&bytes, self.now)
    }

    /// 内核推一条事件。
    fn push_event(&mut self, seq: u32, payload: Vec<u8>) -> ClientOutcome {
        let bytes = Envelope::event(seq, payload).encode();
        self.client.feed(&bytes, self.now)
    }
}

#[test]
fn 单请求应答闭环() {
    let mut rig = Rig::new();
    let (seq, out) = rig.send(Request::Seats.encode());
    assert_eq!(seq, 1);
    assert_eq!(out.frames.len(), 1, "内核那侧要真能解出同一条请求");
    assert_eq!(
        Request::decode(&out.frames[0].payload).unwrap(),
        Request::Seats
    );

    let reply = rig.reply(seq, Response::Ok(b"4 seats".to_vec()).encode());
    assert_eq!(reply.replies.len(), 1);
    assert_eq!(reply.replies[0].seq, seq);
    assert_eq!(
        Response::decode(&reply.replies[0].payload).unwrap(),
        Response::Ok(b"4 seats".to_vec())
    );
    assert_eq!(rig.client.pending_len(), 0, "回过了就不该还挂着");
    assert_eq!(rig.client.reply_total(), 1);
    assert_eq!(rig.client.late_total(), 0);
}

#[test]
fn 热键申请能从设置台一路走到内核业务层() {
    let mut rig = Rig::new();
    let mut c2s = Vec::new();
    let env = rig
        .client
        .request(
            Request::KeybindClaim {
                action: "island.toggle".into(),
                chord: "Ctrl+Alt+Space".into(),
            }
            .encode(),
            rig.now,
        )
        .unwrap();
    c2s.extend_from_slice(&env.encode());

    let out = rig.server.feed(&c2s, rig.now);
    assert_eq!(out.frames.len(), 1);
    assert_eq!(
        Request::decode(&out.frames[0].payload).unwrap(),
        Request::KeybindClaim {
            action: "island.toggle".into(),
            chord: "Ctrl+Alt+Space".into(),
        }
    );
}

#[test]
fn 三条串行请求序号递增且各自闭环() {
    let mut rig = Rig::new();
    let seqs = [
        rig.send(Request::Health.encode()).0,
        rig.send(Request::Seats.encode()).0,
        rig.send(
            Request::KeybindRelease {
                action: "dock.hover".into(),
            }
            .encode(),
        )
        .0,
    ];
    assert_eq!(seqs, [1, 2, 3]);

    for seq in seqs {
        let out = rig.reply(seq, Response::Ok(Vec::new()).encode());
        assert_eq!(out.replies.len(), 1);
        assert_eq!(out.replies[0].seq, seq);
    }
    assert_eq!(rig.client.reply_total(), 3);
    assert_eq!(rig.client.pending_len(), 0);
}

#[test]
fn 乱序回复各对各的() {
    let mut rig = Rig::new();
    rig.send(Request::Health.encode());
    rig.send(Request::Seats.encode());
    rig.send(Request::Health.encode());

    // 内核先回第三条
    let out = rig.reply(3, Response::Ok(b"third".to_vec()).encode());
    assert_eq!(out.replies.len(), 1);
    assert_eq!(out.replies[0].seq, 3);
    assert_eq!(rig.client.pending_len(), 2);

    let out = rig.reply(1, Response::Ok(b"first".to_vec()).encode());
    assert_eq!(
        out.replies[0].payload,
        Response::Ok(b"first".to_vec()).encode()
    );
    assert_eq!(rig.client.pending_len(), 1);
    assert_eq!(rig.client.late_total(), 0, "乱序不是迟到");
}

#[test]
fn 近一兆配置原样过链路() {
    let blob = vec![0x5A; MAX_PAYLOAD as usize - 16];
    let mut rig = Rig::new();
    let mut c2s = Vec::new();
    let env = rig
        .client
        .request(Request::ApplyConfig(blob.clone()).encode(), rig.now)
        .unwrap();
    c2s.extend_from_slice(&env.encode());

    let out = rig.server.feed(&c2s, rig.now);
    assert_eq!(out.frames.len(), 1, "一兆级的帧要能整条拆出来");
    match Request::decode(&out.frames[0].payload).unwrap() {
        Request::ApplyConfig(got) => {
            assert_eq!(got.len(), blob.len());
            assert_eq!(got, blob, "字节必须原样，不许中间做任何转换");
        }
        other => panic!("解成别的了：{other:?}"),
    }
}

#[test]
fn 事件不消耗待答() {
    let mut rig = Rig::new();
    rig.send(Request::Seats.encode());

    let out = rig.push_event(0, Event::Health(b"bar=Degraded".to_vec()).encode());
    assert_eq!(out.events.len(), 1);
    assert_eq!(out.replies.len(), 0);
    let out = rig.push_event(0, Event::Seat(b"stage".to_vec()).encode());
    assert_eq!(out.events.len(), 1);

    assert_eq!(rig.client.event_total(), 2);
    assert_eq!(rig.client.pending_len(), 1, "事件不是回复，待答还在等");
}

#[test]
fn 逐字节投递两侧都能拆帧() {
    let mut rig = Rig::new();
    let req = rig
        .client
        .request(Request::Health.encode(), rig.now)
        .unwrap()
        .encode();
    let mut got: Vec<Envelope> = Vec::new();
    for b in &req {
        got.extend(rig.server.feed(std::slice::from_ref(b), rig.now).frames);
    }
    assert_eq!(got.len(), 1, "一次一字节也要拼回整帧");
    assert_eq!(Request::decode(&got[0].payload).unwrap(), Request::Health);

    let resp = Envelope::response(1, Response::Ok(b"ok".to_vec()).encode()).encode();
    let mut replies: Vec<Envelope> = Vec::new();
    for b in &resp {
        replies.extend(rig.client.feed(std::slice::from_ref(b), rig.now).replies);
    }
    assert_eq!(replies.len(), 1);
    assert_eq!(rig.client.pending_len(), 0);
}

#[test]
fn 一次读里三帧粘连也按序() {
    let mut rig = Rig::new();
    let mut buf = Vec::new();
    for _ in 0..3 {
        buf.extend_from_slice(
            &rig.client
                .request(Request::Seats.encode(), rig.now)
                .unwrap()
                .encode(),
        );
    }
    let out = rig.server.feed(&buf, rig.now);
    assert_eq!(out.frames.len(), 3);
    assert_eq!(
        out.frames.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

#[test]
fn 没人回就超时_迟到算迟到() {
    let mut rig = Rig::new();
    rig.send(Request::Health.encode());

    rig.now = 3_000;
    let timed_out = rig.client.expire(rig.now);
    assert_eq!(timed_out, vec![1]);
    assert_eq!(rig.client.timed_out_total(), 1);
    assert_eq!(rig.client.pending_len(), 0);

    // 内核这才回过来 —— 只记迟到，不把设置台踢下线
    let out = rig.reply(1, Response::Ok(Vec::new()).encode());
    assert_eq!(out.replies.len(), 0);
    assert_eq!(out.close, None);
    assert_eq!(rig.client.late_total(), 1);
    assert_eq!(rig.client.reply_total(), 0);
}

#[test]
fn 一口气两百零一条要被内核断() {
    let mut rig = Rig::new();
    let mut buf = Vec::new();
    for _ in 0..201 {
        buf.extend_from_slice(
            &rig.client
                .request(Request::Seats.encode(), rig.now)
                .unwrap()
                .encode(),
        );
    }
    let out = rig.server.feed(&buf, rig.now);
    assert_eq!(out.frames.len(), 200, "额度内的 200 条要全部交出");
    assert_eq!(
        out.close,
        Some(isle_ipc::CloseReason::RateLimited {
            budget_per_second: 200
        })
    );
    assert!(rig.server.close_reason().is_some());
    // 已断之后入站字节直接丢
    let again = rig.server.feed(&buf, rig.now);
    assert_eq!(again.frames.len(), 0);
    assert_eq!(again.close, None, "理由只报一次");
}

#[test]
fn 内核给设置台发请求要断() {
    let mut rig = Rig::new();
    // 造一条方向反了的帧：内核发请求给设置台
    let bad = Envelope::request(7, Request::Seats.encode()).encode();
    let out = rig.client.feed(&bad, rig.now);
    assert_eq!(out.replies.len(), 0);
    match out.close {
        Some(isle_ipc::CloseReason::UnexpectedKind { kind, seq, role }) => {
            assert_eq!(kind, isle_ipc::Kind::Request);
            assert_eq!(seq, 7);
            assert_eq!(role, isle_ipc::Role::Settings);
        }
        other => panic!("该判方向错误，实际 {other:?}"),
    }
    assert!(rig
        .client
        .request(Request::Seats.encode(), rig.now)
        .is_none());
}

#[test]
fn 一千轮请求应答一条不丢() {
    let mut rig = Rig::new();
    for round in 1..=1000u32 {
        rig.now = u64::from(round) * 10;
        let (seq, out) = rig.send(Request::Health.encode());
        assert_eq!(seq, round, "序号必须连号，回绕前不会有空洞");
        assert_eq!(out.frames.len(), 1);
        let back = rig.reply(seq, Response::Ok(vec![round as u8]).encode());
        assert_eq!(back.replies.len(), 1);
    }
    assert_eq!(rig.client.reply_total(), 1000);
    assert_eq!(rig.client.pending_len(), 0);
    assert_eq!(rig.client.late_total(), 0);
    assert_eq!(rig.client.timed_out_total(), 0);
}

/// 一次只吐 `step` 字节的读取器：真管道从不按帧给字节，这一步把边界压到 5 字节。
struct Choppy {
    data: Vec<u8>,
    at: usize,
    step: usize,
}

impl Choppy {
    fn new(data: Vec<u8>, step: usize) -> Self {
        Self { data, at: 0, step }
    }
}

impl std::io::Read for Choppy {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.data.len() {
            return Ok(0);
        }
        let n = self.step.min(buf.len()).min(self.data.len() - self.at);
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[test]
fn 拉字节出的帧与会话直接喂字节结果一致() {
    use isle_ipc::Inbox;

    let mut frames_on_wire = Vec::new();
    for seq in 1..=5u32 {
        frames_on_wire.push(Envelope::request(seq, Request::Health.encode()).encode());
    }
    // 第 3 帧改坏校验尾：两侧都该只丢这一条
    let third = &mut frames_on_wire[2];
    let last = third.len() - 1;
    third[last] ^= 0xFF;
    let stream: Vec<u8> = frames_on_wire.iter().flatten().copied().collect();

    let mut session = ServerSession::new();
    let direct = session.feed(&stream, 0);
    let direct_seqs: Vec<u32> = direct.frames.iter().map(|f| f.seq).collect();

    let mut reader = Choppy::new(stream, 7);
    let mut inbox = Inbox::new();
    let mut pulled = Vec::new();
    let mut dropped = 0;
    while !inbox.finished() {
        let round = inbox.pump(&mut reader);
        dropped += round.dropped;
        pulled.extend(round.frames);
    }
    let pulled_seqs: Vec<u32> = pulled.iter().map(|f| f.seq).collect();

    assert_eq!(pulled_seqs, direct_seqs, "两条入站路径必须给同一串帧");
    assert_eq!(dropped, direct.dropped, "丢帧计数也要一致");
    assert_eq!(pulled_seqs, vec![1, 2, 4, 5]);
}

#[test]
fn 出站队列与入站读取接成一条真实管道() {
    use isle_ipc::{Inbox, Outbox};

    let mut rig = Rig::new();
    // 设置台发请求 → 入队（不直接写）→ 一次性刷进「管道缓冲区」
    let req = rig
        .client
        .request(Request::Seats.encode(), 0)
        .expect("连接在");
    let seq = req.seq;
    let mut outbox = Outbox::new();
    outbox.queue_envelope(&req).unwrap();
    let mut to_kernel = Vec::new();
    outbox.flush(&mut to_kernel).unwrap();
    assert!(outbox.is_empty());
    assert!(!to_kernel.is_empty());

    // 内核侧按 5 字节一截读，走 Inbox 拆帧
    let mut up = Choppy::new(to_kernel, 5);
    let mut inbox = Inbox::new();
    let mut frames = Vec::new();
    while !inbox.finished() {
        frames.extend(inbox.pump(&mut up).frames);
    }
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].seq, seq);

    // 拆出来的帧交给会话（重新编码后逐字节相同）
    let outcome = rig.server.feed(&frames[0].encode(), rig.now);
    assert!(outcome.close.is_none());
    assert_eq!(outcome.frames.len(), 1);

    // 内核回响应，同样先入队再刷
    let reply = Envelope::response(seq, Response::Ok(Request::Seats.encode()).encode());
    let mut down_box = Outbox::with_limit(1024);
    down_box.queue(reply.encode().as_slice()).unwrap();
    let mut to_settings = Vec::new();
    down_box.flush(&mut to_settings).unwrap();

    let mut down = Choppy::new(to_settings, 3);
    let mut down_in = Inbox::with_options(16, 2);
    let mut replies = Vec::new();
    while !down_in.finished() {
        let round = down_in.pump(&mut down);
        for env in round.frames {
            replies.extend(rig.client.feed(&env.encode(), rig.now).replies);
        }
    }
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].seq, seq);
    assert_eq!(rig.client.pending_len(), 0);
    assert_eq!(rig.client.late_total(), 0);
}
