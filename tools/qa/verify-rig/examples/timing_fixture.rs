//! 生成 A–D ③ 的采样样本：**拿产品自己的状态机按 25 ms 拍出宽度**，不手写数字。
//!
//! ```text
//! cargo run -p verify-rig --example timing_fixture > /tmp/vrig/h-pass.log
//! cargo run -p verify-rig --example timing_fixture -- --break sweep > /tmp/vrig/h-fail.log
//! ```
//!
//! 四段的动作时间与真机 `check c` 打算做的一样：进入后停住看多久到满宽、离开后看多久收回、
//! 短划一下（80 ms）看岛动不动、展开后离开 60 ms 再回来看到底收没收。
//!
//! `--break <段>` 把某一段的一拍宽度改坏，用来证明判定**会红**（产品本身没这个行为，
//! 坏样本只为验判定，别拿它当证据）。

use isle_core::island_hover::Event;
use verify_rig::timing::{self, Seen, Seg, ISLAND_EXPAND_W, ISLAND_REST_W};

const STEP: i64 = 25;
/// 改坏时把某一拍改成「静息 + 68 px」——比容差（14 px）大得多，一眼看得出越线。
const BROKEN_W: u32 = ISLAND_REST_W + 68;

fn text_of(seg: Seg, samples: &[(u32, u32)], seen: &[Seen]) -> String {
    let mut s = format!("seg={}\n", seg.name());
    for w in seen {
        s.push_str(&format!(
            "t={}\te={}\n",
            w.at(),
            if w.is_enter() { "enter" } else { "leave" }
        ));
    }
    for (t, w) in samples {
        s.push_str(&format!("t={t}\tw={w}\n"));
    }
    s
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let broken = args
        .iter()
        .position(|a| a == "--break")
        .and_then(|i| args.get(i + 1).cloned());

    // 展开：进入后停到 900 ms（够长，能看到到满宽那一刻）
    let expand = timing::simulate(&[(0, Event::Enter)], 900, STEP);
    // 收回：先展开到位（900 ms），900 处离开，采到离开后 900 ms
    let collapse: Vec<(u32, u32)> =
        timing::simulate(&[(0, Event::Enter), (900, Event::Leave)], 1_800, STEP)
            .into_iter()
            .filter(|(t, _)| *t >= 900)
            .map(|(t, w)| (t - 900, w))
            .collect();
    // 快速划过：进入 80 ms 就离开（< 悬停门槛 200 ms）
    let sweep = timing::simulate(&[(0, Event::Enter), (80, Event::Leave)], 600, STEP);
    // 短暂划出：展开到位后离开 60 ms 又回来（< 离开门槛 120 ms）
    let blip: Vec<(u32, u32)> = timing::simulate(
        &[(0, Event::Enter), (900, Event::Leave), (960, Event::Enter)],
        1_500,
        STEP,
    )
    .into_iter()
    .filter(|(t, _)| *t >= 900)
    .map(|(t, w)| (t - 900, w))
    .collect();

    let mut out = String::new();
    out.push_str(&text_of(Seg::Expand, &expand, &[]));
    out.push_str(&text_of(Seg::Collapse, &collapse, &[]));
    let mut sweep = sweep;
    if broken.as_deref() == Some("sweep") {
        let mid = sweep.len() / 2;
        sweep[mid].1 = BROKEN_W;
    }
    out.push_str(&text_of(
        Seg::Sweep,
        &sweep,
        &[Seen::Enter(0), Seen::Leave(80)],
    ));
    let mut blip = blip;
    if broken.as_deref() == Some("blip") {
        let mid = blip.len() / 2;
        blip[mid].1 = BROKEN_W;
    }
    out.push_str(&text_of(
        Seg::Blip,
        &blip,
        &[Seen::Leave(0), Seen::Enter(60)],
    ));

    if broken.as_deref() == Some("expand") {
        // 展开段：把到满宽那一拍抹平成静息 → 变成「900 ms 没到满宽」
        let mut flat = expand.clone();
        for s in flat.iter_mut() {
            s.1 = ISLAND_REST_W.min(s.1);
        }
        out = out.replace(
            &text_of(Seg::Expand, &expand, &[]),
            &text_of(Seg::Expand, &flat, &[]),
        );
    }
    print!("{out}");
    let _ = ISLAND_EXPAND_W;
}
