//! A–D ③ 的**路径脚本生成器**：岛矩形 + 段名 → 带 `base=` 的脚本正文。
//!
//! 为什么要有它：`cursor` 要 `seg/base/t/x/y`，`collect` 要 `base=`，`drill` 要段名认得、
//! 段与段不重叠。这些约束在文档里都写着，但真机上第一个动作是**手写绝对毫秒和屏幕坐标** ——
//! 岛在 864 还是 865、静息宽 192 还是 194、展开 500 ms 之后下一段该从哪个数起，全靠人算。
//! 算错的表现不是报错，是「宽度没怎么变」：判据给未核实，看着像产品的问题。
//!
//! 本模块把这一手变成算术：
//!
//! - **坐标只由矩形推**。岛心 `(x + w/2, y + h/2)`、岛外停车点 `x - 240` 或 `x + w + 240`
//!   （左边出屏就换右边，脚本里不许出现负坐标）。
//! - **时刻只由段长推**。每段从 `t=0` 起、段与段之间留 1 500 ms 沉降，下一段的 `base`
//!   = 上一段 `base + 段长 + 沉降`。段长按判据预算定：展开 800（预算 600）、收回 800
//!   （预算 520）、划过 80（门槛 200）、短暂划出 40（门槛 120）—— 每一条都留出「不是刚好
//!   卡在门槛上」的余量，否则真机抖一下就把「该过的」判成「没过」。
//! - **生成即自检**。[`generate`] 造完正文先交给 `cursor::parse_paths` 与 `collect::plan`
//!   跑一遍，这两关过不了就直接返回错误 —— 生成器不许交出一份自己都跑不起来的脚本。
//!
//! 三段口径：
//!
//! - **不猜岛会往哪边长**。展开 192→480 时窗口是往右长、往两边长还是往左长，本模块不知道，
//!   也不假设：进出点一律取**静息矩形**的几何。静息宽里的那一点在展开后仍然是岛的内部，
//!   所以按静息矩形算出来的 enter / leave 对展开态同样成立。
//! - **`base=` 是名义值，真机由 `drill` 重定**。脚本里的绝对毫秒一定会过期，`drill::rebase`
//!   会把整条时间线平移到「现在 + lead」，段间间隔一个不改。直接跑 `collect` 才需要自己
//!   把 `--base` 填成当前 `GetTickCount64` 的未来值。
//! - **屏幕边界不校验**。本模块只知道矩形，不知道屏幕多宽（多显示器下更不知道），右边停车点
//!   是否出屏得人看一眼 —— 文档里写「未核实」，不在这里编一个屏幕宽度。

use crate::collect;
use crate::cursor::{self, Path, Rect};
use crate::timing::Seg;

/// 名义起点：生成器默认把第一段的 `base` 放在这里。
///
/// 取 1 000 而不是 0：`plan` 把 `base=0` 当「没写」拒绝，而真机上的 `base` 又必然是一串
/// 十来位的绝对毫秒。1 000 只是一个「显然不是真钟」的占位，`drill` 会把它连同整条时间线
/// 平移到真钟上。
pub const LEAD_MS: u64 = 1_000;

/// 段与段之间的沉降：上一段结束后留这么久，再开始下一段。
///
/// 1 500 ms 的来由：收回预算是 520 ms，加上清场沉降 800 ms 与一拍采样，1 500 足够让岛回到
/// 静息宽再挨下一段；再长就只是拖时间。
pub const SEG_GAP_MS: u64 = 1_500;

/// 岛外停车点离岛边多远（屏幕物理像素）。
///
/// 240 取的是「够远」：静息宽 192，这个距离下指针离岛至少一个岛宽开外，`WM_MOUSELEAVE`
/// 不会因为 1 px 抖动又被判定在岛上。
pub const OUTSIDE_PX: i32 = 240;

/// 从停车点走到岛心的行程。
///
/// 100 ms 而不是瞬移：瞬移时两拍之间指针就穿过去了，几何的越线时刻与真光标差出整段行程；
/// 100 ms 在 25 ms 网格上有四个落点，越线时刻与几何差 ≤ 一格。
pub const TRAVEL_MS: u64 = 100;

/// 进岛 / 离岛之后的停留。
///
/// 800 ms 同时盖住两条预算：展开 600、收回 520，各留 200 ms 以上给「采到的那一拍恰好落在
/// 完成之前」—— 卡在预算上写 600/520，真机抖一拍就判不过。
pub const HOLD_MS: u64 = 800;

/// 快速划过的总时长：一次穿过岛体，进出都在里面。
///
/// 80 ms 远小于悬停门槛 200 ms，按几何算出来的停留约 23 ms，离门槛有十倍余量。
pub const SWEEP_MS: u64 = 80;

/// 短暂划出：出去到回来之间的停留。
///
/// 40 ms 对收回门槛 120 ms。取 40 不取 110：门槛边上的停留一旦叠上真机抖动，「该收没收」
/// 与「出去时间太短」就分不清了。
pub const BLIP_OUT_MS: u64 = 40;

/// 短暂划出那一段的总长（含前面「先展开」和后面「再停一会儿」）。
///
/// 1 800 ms = 展开 800 + 出去 40 + 回来 → 1 000 ms 之后仍有 800 ms 停在里面，够采到
/// 收回没发生的证据。
pub const BLIP_HOLD_MS: u64 = 1_800;

/// 停车点在哪一侧。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Park {
    /// 岛左边 `x - OUTSIDE_PX`。
    Left,
    /// 岛右边 `x + w + OUTSIDE_PX`。
    Right,
}

impl Park {
    /// 解 `left` / `right`。
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            other => Err(format!("停车侧只认 left / right，实得 `{other}`")),
        }
    }

    /// 一个词。
    pub fn word(&self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// 四段的默认顺序。
///
/// 这个顺序不是随手排的：`expand` 从「指针在岛外」开始，`collapse` 从「指针在岛上」开始 ——
/// 两段的起点各自独立、互不依赖；`sweep` 要求岛处于静息态，所以排在 `collapse` 之后；
/// `blip` 要求岛已展开，它自己前半段就在展开。换成 `sweep` 打头，第一段一进去岛就展开了，
/// 后面 `expand` 的「从静息展开」就没得测。
pub fn segments() -> [Seg; 4] {
    [Seg::Expand, Seg::Collapse, Seg::Sweep, Seg::Blip]
}

/// 默认顺序的文本形式（`expand,collapse,sweep,blip`），给用法说明与回显用。
pub fn default_segs() -> String {
    segments()
        .iter()
        .map(|s| s.name())
        .collect::<Vec<_>>()
        .join(",")
}

/// 解 `expand,collapse` 这种段名列表：顺序保留、不许重复、不许空。
pub fn parse_segs(text: &str) -> Result<Vec<Seg>, String> {
    let mut out: Vec<Seg> = Vec::new();
    for raw in text.split(',') {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        let seg = Seg::from_name(name).ok_or_else(|| {
            format!("段名 `{name}` 不认识（只认 expand / collapse / sweep / blip）")
        })?;
        if out.contains(&seg) {
            return Err(format!(
                "段名 `{name}` 写了两遍：同一段在一份脚本里只能出现一次"
            ));
        }
        out.push(seg);
    }
    if out.is_empty() {
        return Err("段名列表是空的：至少给一段（expand / collapse / sweep / blip）".to_string());
    }
    Ok(out)
}

/// 由岛矩形推出来的三个坐标：岛心、停车点、停车侧。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub inside_x: i32,
    pub inside_y: i32,
    pub out_x: i32,
    pub park: Park,
}

impl Geometry {
    /// 按矩形算。`park` 给了就按它，没给就选左边 —— 左边出屏（`x - 240 < 0`）才换右边。
    ///
    /// 换边只在「没指定」时发生：人明确要 left 而左边出屏，报错比悄悄改边好 —— 脚本里的
    /// 坐标是证据的一部分，改了就解释不清这一段到底怎么走的。
    pub fn of(rect: Rect, park: Option<Park>) -> Result<Self, String> {
        let inside_x = rect.x + rect.w / 2;
        let inside_y = rect.y + rect.h / 2;
        let left = rect.x - OUTSIDE_PX;
        let right = rect.x + rect.w + OUTSIDE_PX;
        let park = match park {
            Some(Park::Left) if left < 0 => {
                return Err(format!(
                    "岛左边 {left} px 已经是负坐标（岛 x={}）：停车点会跑到屏幕外，换 right 再跑",
                    rect.x
                ));
            }
            Some(p) => p,
            None if left >= 0 => Park::Left,
            None => Park::Right,
        };
        let out_x = match park {
            Park::Left => left,
            Park::Right => right,
        };
        Ok(Self {
            inside_x,
            inside_y,
            out_x,
            park,
        })
    }
}

/// 一段的折线拐点：`(段内相对毫秒, x, y)`。
///
/// 只给拐点，不给采样网格上的重复点：`collect::plan` 自己会把网格并进来，几何按同一份插值
/// 走。写一堆重复点只会让脚本看起来比它实际做的事多。
pub fn points(seg: Seg, geo: &Geometry) -> Vec<(u64, i32, i32)> {
    let (ix, iy, ox) = (geo.inside_x, geo.inside_y, geo.out_x);
    match seg {
        // 岛外 → 岛心 → 停住。起点在岛外，几何只该看见一条 enter。
        Seg::Expand => vec![(0, ox, iy), (TRAVEL_MS, ix, iy), (HOLD_MS, ix, iy)],
        // 岛上停够 → 岛外 → 停住。**先停 800 ms 再走**，不是进场就离：悬停门槛 200 ms，
        // 停不够岛根本没展开、宽度一直 192，「收回到 192」就成了没东西可收的假绿。
        // 段首在岛内，几何会先记一条 enter@0（真事：开跑时指针压在岛上），再记 leave。
        Seg::Collapse => vec![
            (0, ix, iy),
            (HOLD_MS, ix, iy),
            (HOLD_MS + TRAVEL_MS, ox, iy),
            (HOLD_MS + TRAVEL_MS + HOLD_MS, ox, iy),
        ],
        // 一次进出：停车点 → 岛心 → 回停车点。中途不换边 —— 岛贴着屏幕左边时镜像点会是
        // 负坐标，那等于让光标去屏幕外，几何与真光标各自算一套，对账就没意义了。
        Seg::Sweep => vec![(0, ox, iy), (SWEEP_MS / 2, ix, iy), (SWEEP_MS, ox, iy)],
        // 先停在里面把岛撑开 → 出去 40 ms → 回来 → 再停住。收回门槛 120 ms，几何算出来的
        // 出去时间约 40 ms。
        Seg::Blip => vec![
            (0, ix, iy),
            (HOLD_MS, ix, iy),
            (HOLD_MS + BLIP_OUT_MS, ox, iy),
            (HOLD_MS + BLIP_OUT_MS * 2, ix, iy),
            (BLIP_HOLD_MS, ix, iy),
        ],
    }
}

/// 一段的折线（带 `base`）。
pub fn path_of(seg: Seg, base_ms: u64, geo: &Geometry) -> Path {
    Path {
        seg,
        base_ms,
        points: points(seg, geo)
            .into_iter()
            .map(|(at_ms, x, y)| cursor::Point { at_ms, x, y })
            .collect(),
    }
}

/// 把整份脚本排出来：段名 → 坐标与相对毫秒 → 累进 `base`。
pub fn paths(
    rect: Rect,
    base_ms: u64,
    segs: &[Seg],
    park: Option<Park>,
) -> Result<Vec<Path>, String> {
    if base_ms == 0 {
        return Err("`base=` 不能是 0：0 是「没写」，`plan` 会拒".to_string());
    }
    if segs.is_empty() {
        return Err("一段都没有".to_string());
    }
    let geo = Geometry::of(rect, park)?;
    let mut out = Vec::with_capacity(segs.len());
    let mut at = base_ms;
    for seg in segs {
        let path = path_of(*seg, at, &geo);
        at = path.base_ms + path.span_ms() + SEG_GAP_MS;
        out.push(path);
    }
    Ok(out)
}

/// 一份脚本的正文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub text: String,
    pub geo: Geometry,
    pub paths: Vec<Path>,
}

impl Script {
    /// 一行账：几段、总跨度、停车侧。
    pub fn summary(&self) -> String {
        let from = self.paths.iter().map(|p| p.base_ms).min().unwrap_or(0);
        let to = self
            .paths
            .iter()
            .map(|p| p.base_ms + p.span_ms())
            .max()
            .unwrap_or(0);
        format!(
            "{} 段 / {}…{} 绝对毫秒（共 {} ms）/ 岛心 ({}, {}) / 停车侧 {} (x={})",
            self.paths.len(),
            from,
            to,
            to.saturating_sub(from),
            self.geo.inside_x,
            self.geo.inside_y,
            self.geo.park.word(),
            self.geo.out_x
        )
    }

    /// 每段按几何该看见的进出，一行一段。真机上拿它跟产品 `ISLED_HOVER_LOG` 比。
    pub fn expect(&self, rect: Rect) -> Vec<String> {
        self.paths
            .iter()
            .map(|p| {
                let lines = cursor::crossings(p, rect);
                let words = lines
                    .iter()
                    .map(|l| format!("{}@{}", l.what.word(), l.at_ms))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!(
                    "{}（{} ms，base {}）：{}",
                    p.seg.name(),
                    p.span_ms(),
                    p.base_ms,
                    if words.is_empty() {
                        "无进出".to_string()
                    } else {
                        words
                    }
                )
            })
            .collect()
    }
}

/// 生成并在返回前自检：`cursor::parse_paths` 解得开、`collect::plan` 编得出时间表。
///
/// 两关都过才交出正文。这条自检不是仪式：段长写错（比如 `SWEEP_MS = 0`）或某段只剩一个点，
/// 真机上表现为「collect 报错退出 / 一拍没采到」，而不是「脚本长得不对」。
pub fn generate(
    rect: Rect,
    base_ms: u64,
    segs: &[Seg],
    park: Option<Park>,
) -> Result<Script, String> {
    let paths = paths(rect, base_ms, segs, park)?;
    let mut text = format!(
        "# verify-rig script 生成：岛矩形 {},{},{},{}；停车侧 {}；段 {}\n",
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        Geometry::of(rect, park)?.park.word(),
        segs.iter().map(|s| s.name()).collect::<Vec<_>>().join(",")
    );
    text.push_str("# base 是名义起点，真机由 drill 重定基线；直接跑 collect 要自己填 --base\n");
    for path in &paths {
        for (i, p) in path.points.iter().enumerate() {
            text.push_str(&format!("seg={}\t", path.seg.name()));
            if i == 0 {
                text.push_str(&format!("base={}\t", path.base_ms));
            }
            text.push_str(&format!("t={}\tx={}\ty={}\n", p.at_ms, p.x, p.y));
        }
    }
    let back = cursor::parse_paths(&text)?;
    let plan = collect::plan(&back, collect::DEFAULT_PERIOD_MS)?;
    if plan.windows.len() != paths.len() {
        return Err(format!(
            "自检：生成 {} 段，编出来 {} 段窗口",
            paths.len(),
            plan.windows.len()
        ));
    }
    Ok(Script {
        text,
        geo: Geometry::of(rect, park)?,
        paths: back,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::new(864, 0, 192, 36).expect("矩形")
    }

    fn all() -> Vec<Seg> {
        segments().to_vec()
    }

    fn path_of_seg(s: &Script, seg: Seg) -> &Path {
        s.paths.iter().find(|p| p.seg == seg).expect("这一段在")
    }

    fn words(s: &Script, seg: Seg) -> Vec<(u64, String)> {
        cursor::crossings(path_of_seg(s, seg), rect())
            .iter()
            .map(|l| (l.at_ms, l.what.word().to_string()))
            .collect()
    }

    fn gen_default() -> Script {
        generate(rect(), LEAD_MS, &all(), None).expect("生成")
    }

    #[test]
    fn 默认四段按展开收回划过短出的顺序() {
        let s = gen_default();
        let order: Vec<&str> = s.paths.iter().map(|p| p.seg.name()).collect();
        assert_eq!(order, vec!["expand", "collapse", "sweep", "blip"]);
    }

    #[test]
    fn 生成正文能被解回四段() {
        let s = gen_default();
        let back = cursor::parse_paths(&s.text).expect("解得开");
        assert_eq!(back.len(), 4);
        assert_eq!(back, s.paths);
    }

    #[test]
    fn 第一段取自给定的_base_后续按段长加沉降推进() {
        let s = gen_default();
        let mut want = LEAD_MS;
        for p in &s.paths {
            assert_eq!(p.base_ms, want, "段 {}", p.seg.name());
            want = p.base_ms + p.span_ms() + SEG_GAP_MS;
        }
    }

    #[test]
    fn 每段都从零起且_span_覆盖判据预算() {
        let s = gen_default();
        for p in &s.paths {
            assert_eq!(p.start_ms(), 0, "段 {} 不是从 t=0 起", p.seg.name());
            let span = p.span_ms();
            match p.seg {
                Seg::Expand | Seg::Collapse => {
                    assert!(span >= HOLD_MS, "{} 只有 {span} ms", p.seg.name())
                }
                Seg::Sweep => assert!(span <= u64::from(crate::judge::HOVER_EXPAND_BUDGET_MS)),
                Seg::Blip => assert!(span >= BLIP_HOLD_MS),
            }
        }
    }

    #[test]
    fn 坐标取静息矩形中心_停车点在岛外一个岛宽开外() {
        let s = gen_default();
        assert_eq!(s.geo.inside_x, 864 + 96);
        assert_eq!(s.geo.inside_y, 18);
        assert_eq!(s.geo.park, Park::Left);
        assert_eq!(s.geo.out_x, 864 - OUTSIDE_PX);
        assert!(!rect().contains(s.geo.out_x, s.geo.inside_y));
        assert!(rect().contains(s.geo.inside_x, s.geo.inside_y));
    }

    #[test]
    fn 展开段几何只有一条进入() {
        let s = gen_default();
        let w = words(&s, Seg::Expand);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(w[0].1, "enter");
    }

    #[test]
    fn 收回段段首就在岛上_再离岛() {
        let s = gen_default();
        let w = words(&s, Seg::Collapse);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(w[0], (0, "enter".to_string()));
        assert_eq!(w[1].1, "leave");
    }

    #[test]
    fn 收回段先停够再离_否则岛压根没展开() {
        let s = gen_default();
        let w = words(&s, Seg::Collapse);
        let leave = w[1].0;
        assert!(
            leave >= u64::from(crate::judge::HOVER_EXPAND_BUDGET_MS),
            "离岛只用了 {leave} ms，岛还没展开，收回到 192 就无从测"
        );
    }

    #[test]
    fn 快速划过的停留远低于悬停门槛() {
        let s = gen_default();
        let w = words(&s, Seg::Sweep);
        assert_eq!(w.len(), 2, "{w:?}");
        let dwell = w[1].0.wrapping_sub(w[0].0);
        assert!(
            dwell < isle_core::tokens::motion::ISLAND_HOVER_DELAY_MS,
            "停留 {dwell} ms 已到门槛"
        );
    }

    #[test]
    fn 短暂划出的出入间隔低于收回门槛() {
        let s = gen_default();
        let w = words(&s, Seg::Blip);
        let leave = w
            .iter()
            .find(|(_, k)| k == "leave")
            .map(|(t, _)| *t)
            .expect("有一段出去");
        let back = w
            .iter()
            .find(|(t, k)| k == "enter" && *t > leave)
            .map(|(t, _)| *t)
            .expect("又回来了");
        let gap = back - leave;
        assert!(gap > 0 && gap < isle_core::tokens::motion::ISLAND_LEAVE_DELAY_MS);
    }

    #[test]
    fn 岛靠左时停车点自动换到右边() {
        let left = Rect::new(10, 0, 192, 36).expect("矩形");
        let s = generate(left, LEAD_MS, &all(), None).expect("生成");
        assert_eq!(s.geo.park, Park::Right);
        assert!(s.geo.out_x > left.x + left.w);
        assert!(s.geo.out_x >= 0);
    }

    #[test]
    fn 明确要左边但左边出屏时报错() {
        let left = Rect::new(10, 0, 192, 36).expect("矩形");
        let err = generate(left, LEAD_MS, &all(), Some(Park::Left)).expect_err("该拒");
        assert!(err.contains("负坐标"), "{err}");
    }

    #[test]
    fn 段名列表解得出且拒未知与重复与空() {
        assert_eq!(
            parse_segs("sweep, expand").expect("解得开"),
            vec![Seg::Sweep, Seg::Expand]
        );
        assert!(parse_segs("expand,expand")
            .expect_err("重复该拒")
            .contains("两遍"));
        assert!(parse_segs("hover")
            .expect_err("未知该拒")
            .contains("不认识"));
        assert!(parse_segs(" ").expect_err("空该拒").contains("空的"));
        assert_eq!(default_segs(), "expand,collapse,sweep,blip");
    }

    #[test]
    fn 只生成一段也过闸且_base_不打折() {
        let s = generate(rect(), 4_242, &[Seg::Sweep], None).expect("生成");
        assert_eq!(s.paths.len(), 1);
        assert_eq!(s.paths[0].base_ms, 4_242);
        collect::plan(&s.paths, collect::DEFAULT_PERIOD_MS).expect("一段也编得出");
    }

    #[test]
    fn base_为零时直接拒() {
        let err = generate(rect(), 0, &all(), None).expect_err("该拒");
        assert!(err.contains("不能是 0"), "{err}");
    }

    #[test]
    fn 四段整体排得上时间表且窗口按绝对刻度递增() {
        let s = gen_default();
        let plan = collect::plan(&s.paths, collect::DEFAULT_PERIOD_MS).expect("编得出");
        assert_eq!(plan.windows.len(), 4);
        for pair in plan.windows.windows(2) {
            assert!(pair[0].to_ms <= pair[1].from_ms);
        }
        assert!(plan.moves() >= plan.samples() / 4, "{}", plan.summary());
    }
}
