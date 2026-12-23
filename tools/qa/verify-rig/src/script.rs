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
//! - **屏幕边界只在给了屏时校验**。本模块自己不去问系统（第一百一十三批起由 `screen` 模块在
//!   CLI 侧取，取不到就退回「只按非负校验」）：给了屏就报「岛矩形越出哪条边多少像素」与
//!   「停车点出屏」，不给就不在这里编一个屏幕宽度。多显示器排列有空洞时落在空洞里的点会被
//!   Windows 夹到最近的屏上，那一层本工具分不出来，文档里照实写「未核实」。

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
///
/// 段名不分大小写：`--segs EXPAND` 与 `--park LEFT` 都收。这一层是人手敲的，敲成大写不该被拒；
/// 而 `Seg::from_name` 保持严格小写，因为另外几个调用点解的是落盘文件里的段名，
/// 那份东西由程序写、口径只有一套，放宽了反而让两套写法都能混进证据。
pub fn parse_segs(text: &str) -> Result<Vec<Seg>, String> {
    let mut out: Vec<Seg> = Vec::new();
    for raw in text.split(',') {
        let typed = raw.trim();
        if typed.is_empty() {
            continue;
        }
        let seg = Seg::from_name(&typed.to_ascii_lowercase()).ok_or_else(|| {
            format!("段名 `{typed}` 不认识（只认 expand / collapse / sweep / blip，不分大小写）")
        })?;
        if out.contains(&seg) {
            return Err(format!(
                "段名 `{typed}` 写了两遍：同一段在一份脚本里只能出现一次"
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
    /// 给了屏幕范围才做「停车点落在屏内」的校验；不给就是老行为。
    pub screen: Option<Rect>,
}

impl Geometry {
    /// 按矩形算，不知道屏幕多大。`park` 给了就按它，没给就选左边 —— 左边出屏（`< 0`）才换右边。
    ///
    /// 只知道「坐标不能是负的」，不知道屏有多宽，所以右停车点跑到屏幕右侧外面这件事这里
    /// 看不见；要连右边一起校验，用 [`Geometry::of_within`] 把屏幕范围一起传进来。
    pub fn of(rect: Rect, park: Option<Park>) -> Result<Self, String> {
        Self::of_within(rect, park, None)
    }

    /// 同上，但知道屏幕范围（物理像素，右开下开）时连「岛矩形在屏内、停车点在屏内」一起校验。
    ///
    /// 为什么必须校验右边：岛贴着屏幕右缘时右停车点是 `x + w + 240`，可能整块落到屏外。
    /// Windows 会把光标夹回最后一个像素 —— 那个像素往往还压在岛上，于是「划出去」这一步
    /// 根本没有发生，几何却按屏外坐标算了一套进出，对账两边对不上，而错的地方看不出是坐标
    /// 错的。左边同理，只是左边恰好有「负坐标」这个更早的哨兵。
    ///
    /// 岛矩形本身也要在屏内：它越出哪条边、越出多少像素会在错误里点名（第一百一十六批）。
    /// 岛自己跨屏时，即便停车点碰巧在屏内，岛被裁掉的那一段也会让鱼眼落点算错 —— 那不是
    /// 参数风格问题，是坐标错的另一种长相。
    ///
    /// 换边只在「没指定」时发生：人明确要 left 而左边出屏，报错比悄悄改边好 —— 脚本里的
    /// 坐标是证据的一部分，改了就解释不清这一段到底怎么走的。
    pub fn of_within(rect: Rect, park: Option<Park>, screen: Option<Rect>) -> Result<Self, String> {
        if OUTSIDE_PX <= 0 {
            return Err(format!(
                "OUTSIDE_PX 必须是正数（实得 {OUTSIDE_PX}）：否则停车点落在岛上"
            ));
        }
        let inside_x = rect.x + rect.w / 2;
        let inside_y = rect.y + rect.h / 2;
        let left = rect.x - OUTSIDE_PX;
        let right = rect.x + rect.w + OUTSIDE_PX;
        if let Some(s) = screen {
            let over = edges_over(rect, s);
            if !over.is_empty() {
                return Err(format!(
                    "岛矩形 {},{},{},{} 不在屏幕 {},{},{},{} 内：{}（改 --rect，或者换 --screen）",
                    rect.x, rect.y, rect.w, rect.h, s.x, s.y, s.w, s.h, over
                ));
            }
        }
        let fits = |x: i32| match screen {
            None => x >= 0,
            Some(s) => x >= s.x && x < s.x + s.w,
        };
        let park = match park {
            Some(Park::Left) if left < 0 => {
                return Err(format!(
                    "岛左边 {left} px 已经是负坐标（岛 x={}）：停车点会跑到屏幕外，换 right 再跑",
                    rect.x
                ));
            }
            Some(Park::Left) if !fits(left) => {
                return Err(format!(
                    "左边停车点 x={left} 在屏幕外（屏 {}…{}）：换 right 再跑，或者把岛挪回来",
                    screen.map(|s| s.x).unwrap_or(0),
                    screen.map(|s| s.x + s.w).unwrap_or(0)
                ));
            }
            Some(Park::Right) if !fits(right) => {
                return Err(format!(
                    "右边停车点 x={right} 在屏幕外（屏 {}…{}）：换 left 再跑，或者把岛挪回来",
                    screen.map(|s| s.x).unwrap_or(0),
                    screen.map(|s| s.x + s.w).unwrap_or(0)
                ));
            }
            Some(p) => p,
            None if fits(left) => Park::Left,
            None if fits(right) => Park::Right,
            None => {
                return Err(format!(
                    "两侧停车点都出屏：left={left} right={right}（屏 {}…{}）：岛太宽或者位置不对",
                    screen.map(|s| s.x).unwrap_or(0),
                    screen.map(|s| s.x + s.w).unwrap_or(0)
                ));
            }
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
            screen,
        })
    }
}

/// 岛矩形越出屏幕的每一条边，形如 `左边超出 12 px、下边超出 40 px`；整体在屏内时返回空串。
///
/// 为什么要把边和像素数写出来：只说「不在屏内」等于把减法丢回给人。真机上贴右缘差 100 px 时，
/// 人看到的是一串四元组对另一串四元组，最可能的反应是「我 `--rect` 填的没错啊」然后去改别处。
/// 报「右边超出 160 px」之后，第一个动作才是翻 `--rect`。
///
/// 顺序固定为左、右、上、下，两条轴可以同时报（岛在右下角外就同时越右缘与下缘）。
fn edges_over(rect: Rect, s: Rect) -> String {
    let cases = [
        ("左边", s.x - rect.x),
        ("右边", (rect.x + rect.w) - (s.x + s.w)),
        ("上边", s.y - rect.y),
        ("下边", (rect.y + rect.h) - (s.y + s.h)),
    ];
    cases
        .iter()
        .filter(|(_, px)| *px > 0)
        .map(|(name, px)| format!("{name}超出 {px} px"))
        .collect::<Vec<String>>()
        .join("、")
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
    paths_within(rect, base_ms, segs, park, None)
}

/// 同上，带屏幕范围：停车点落在屏内才算排得出来。
pub fn paths_within(
    rect: Rect,
    base_ms: u64,
    segs: &[Seg],
    park: Option<Park>,
    screen: Option<Rect>,
) -> Result<Vec<Path>, String> {
    if base_ms == 0 {
        return Err("`base=` 不能是 0：0 是「没写」，`plan` 会拒".to_string());
    }
    if segs.is_empty() {
        return Err("一段都没有".to_string());
    }
    let geo = Geometry::of_within(rect, park, screen)?;
    let mut out = Vec::with_capacity(segs.len());
    let mut at = base_ms;
    for seg in segs {
        let path = path_of(*seg, at, &geo);
        // `--base` 是用户给的数：顶到 64 位上沿时「段长 + 沉降」加不动了，要报错不许 panic。
        at = path
            .base_ms
            .checked_add(path.span_ms())
            .and_then(|v| v.checked_add(SEG_GAP_MS))
            .ok_or_else(|| {
                format!(
                    "`base=` 太大：段 `{}` 走完再留 {} ms 沉降就超出 64 位刻度，后面接不下去",
                    seg.name(),
                    SEG_GAP_MS
                )
            })?;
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
    /// 校验过停车点在屏内时留着屏幕范围，没校验就是 `None`。
    pub screen: Option<Rect>,
}

impl Script {
    /// 一行账：几段、总跨度、停车侧。
    pub fn summary(&self) -> String {
        let from = self.paths.iter().map(|p| p.base_ms).min().unwrap_or(0);
        let to = self
            .paths
            .iter()
            .map(|p| p.base_ms.saturating_add(p.span_ms()))
            .max()
            .unwrap_or(0);
        let screen = match self.screen {
            None => "（未给屏幕，停车点只按非负校验）".to_string(),
            Some(s) => format!("（已在屏 {},{},{},{} 内校验）", s.x, s.y, s.w, s.h),
        };
        format!(
            "{} 段 / {}…{} 绝对毫秒（共 {} ms）/ 岛心 ({}, {}) / 停车侧 {} (x={}){}",
            self.paths.len(),
            from,
            to,
            to.saturating_sub(from),
            self.geo.inside_x,
            self.geo.inside_y,
            self.geo.park.word(),
            self.geo.out_x,
            screen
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
    generate_within(rect, base_ms, segs, park, None)
}

/// 同上，带屏幕范围：停车点落到屏外直接报错，不出货。
///
/// 校验放在生成这一层而不是事后补一遍：脚本一旦写出去就会被 `drill` 拿去驱真光标，
/// 屏外坐标在真机上只会表现成「划出没发生」，不会表现成「参数错了」。
pub fn generate_within(
    rect: Rect,
    base_ms: u64,
    segs: &[Seg],
    park: Option<Park>,
    screen: Option<Rect>,
) -> Result<Script, String> {
    let paths = paths_within(rect, base_ms, segs, park, screen)?;
    let geo = Geometry::of_within(rect, park, screen)?;
    let mut text = format!(
        "# verify-rig script 生成：岛矩形 {},{},{},{}；停车侧 {}；段 {}\n",
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        geo.park.word(),
        segs.iter().map(|s| s.name()).collect::<Vec<_>>().join(",")
    );
    if let Some(s) = screen {
        text.push_str(&format!(
            "# 屏幕 {},{},{},{}：停车点 x={} 已校验落在屏内\n",
            s.x, s.y, s.w, s.h, geo.out_x
        ));
    }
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
        geo,
        paths: back,
        screen,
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
    fn 基线太大时生成报错而不崩() {
        // `--base` 是用户给的数：顶到 64 位上沿，段长 + 沉降就加不动了。
        // 以前这一句裸加会 panic（rc 101），现在要在生成这一步说清「加不动」。
        let err =
            paths_within(rect(), u64::MAX - 100, &[Seg::Expand], None, None).expect_err("该拒");
        assert!(err.contains("超出 64 位刻度"), "{err}");
        assert!(err.contains("expand"), "要点名哪一段：{err}");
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
    fn 段名不分大小写但重复照旧拒() {
        // 命令行是人手敲的，敲成大写不该被拒。
        assert_eq!(
            parse_segs("EXPAND, Sweep").expect("大写也解得开"),
            vec![Seg::Expand, Seg::Sweep]
        );
        // 大小写不同也算同一段：`Expand,expand` 是写了两遍，不是两段。
        assert!(parse_segs("Expand,expand")
            .expect_err("同一段换个写法仍是重复")
            .contains("两遍"));
        // 报错要回显人敲的那一份，不能只报小写化的结果。
        let err = parse_segs("Hover").expect_err("未知该拒");
        assert!(err.contains("`Hover`"), "{err}");
        assert!(err.contains("不分大小写"), "{err}");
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

    // ---- 停车点在屏内：左边靠「负坐标」挡，右边过去没人挡 ----

    fn screen(w: i32, h: i32) -> Rect {
        Rect::new(0, 0, w, h).expect("屏幕")
    }

    /// 岛贴左缘 → 自动换右边，但右边也得在屏内才算数。
    fn 贴左缘() -> Rect {
        Rect::new(10, 0, 192, 36).expect("矩形")
    }

    /// 岛贴右缘（2560 宽屏）：岛自己正好落在 2368…2560，右停车点 2368+192+240 = 2800 整块在屏外。
    fn 贴右缘() -> Rect {
        Rect::new(2_368, 0, 192, 36).expect("矩形")
    }

    #[test]
    fn 两侧停车点都在岛外且距离正好一个常量() {
        let r = rect();
        let left = Geometry::of(r, Some(Park::Left)).expect("左边");
        assert_eq!(left.out_x, r.x - OUTSIDE_PX);
        assert!(!r.contains(left.out_x, left.inside_y));
        let right = Geometry::of(r, Some(Park::Right)).expect("右边");
        assert_eq!(right.out_x, r.x + r.w + OUTSIDE_PX);
        assert!(!r.contains(right.out_x, right.inside_y));
    }

    #[test]
    fn 划过段首末同一点_中途不换边() {
        let geo = Geometry::of(rect(), None).expect("几何");
        let pts = points(Seg::Sweep, &geo);
        assert_eq!(pts.len(), 3, "{pts:?}");
        assert_eq!((pts[0].1, pts[0].2), (pts[2].1, pts[2].2), "首末换边了");
        assert_eq!(pts[0].1, geo.out_x);
        assert!(rect().contains(pts[1].1, pts[1].2), "中点不在岛上");
        assert!(!rect().contains(pts[0].1, pts[0].2));
    }

    #[test]
    fn 给屏时右停车点出界直接报错() {
        let err = generate_within(
            贴右缘(),
            LEAD_MS,
            &all(),
            Some(Park::Right),
            Some(screen(2_560, 1_440)),
        )
        .expect_err("该拒");
        assert!(err.contains("右边停车点"), "{err}");
        assert!(err.contains("屏幕外"), "{err}");
        assert!(err.contains("2800"), "{err}");
    }

    #[test]
    fn 给屏时左边停车点出界也报错_不只是负坐标那一条() {
        // 屏不从 0 起（副屏挂在主屏右边）：左停车点 60 不是负数，但仍落在屏起点 200 左边。
        // 「负坐标」那条哨兵在这里够不着，得靠 fits 拦。
        let island = Rect::new(300, 0, 192, 36).expect("矩形");
        let s = Rect::new(200, 0, 800, 600).expect("屏");
        let err = generate_within(island, LEAD_MS, &[Seg::Expand], Some(Park::Left), Some(s))
            .expect_err("该拒");
        assert!(err.contains("左边停车点 x=60"), "{err}");
        assert!(err.contains("屏幕外"), "{err}");
        // 同一条输入换 right：右停车点 732 在屏内，该成。
        let ok = generate_within(island, LEAD_MS, &[Seg::Expand], Some(Park::Right), Some(s))
            .expect("右边在屏内");
        assert_eq!(ok.geo.out_x, 732);
    }

    #[test]
    fn 自动换边时右停车点必须也在屏内() {
        let ok = generate_within(贴左缘(), LEAD_MS, &all(), None, Some(screen(600, 200)))
            .expect("右边在屏内，该成");
        assert_eq!(ok.geo.park, Park::Right);
        assert!(ok.geo.out_x < 600);

        let narrow = Rect::new(10, 0, 192, 36).expect("矩形"); // 右停车点 442 > 400
        let err = generate_within(narrow, LEAD_MS, &all(), None, Some(screen(400, 200)))
            .expect_err("该拒");
        assert!(err.contains("两侧停车点都出屏"), "{err}");
        assert!(err.contains("right=442"), "{err}");
    }

    #[test]
    fn 岛矩形本身不在屏内时报错() {
        let err = generate_within(rect(), LEAD_MS, &all(), None, Some(screen(800, 600)))
            .expect_err("该拒");
        assert!(err.contains("岛矩形"), "{err}");
        assert!(err.contains("不在屏幕"), "{err}");
        // 竖直方向同样管：岛 y=700 而屏高 600。
        let low = Rect::new(100, 700, 192, 36).expect("矩形");
        let err2 = generate_within(low, LEAD_MS, &all(), None, Some(screen(2_560, 600)))
            .expect_err("该拒");
        assert!(err2.contains("不在屏幕"), "{err2}");
    }

    #[test]
    fn 岛矩形越界要点名哪条边和多少像素() {
        // 岛 864…1056 在 800 宽的屏上：右边越出 256 px。报错必须能直接对上这个数。
        let err = generate_within(
            rect(),
            LEAD_MS,
            &all(),
            Some(Park::Left),
            Some(screen(800, 600)),
        )
        .expect_err("该拒");
        assert!(err.contains("右边超出 256 px"), "{err}");
        assert!(!err.contains("左边超出"), "左边没越，不该提：{err}");
        assert!(err.contains("--rect"), "没给下一步动作：{err}");
        // 岛在 700…736 而屏高 600：下边越出 136 px。
        let low = Rect::new(100, 700, 192, 36).expect("矩形");
        let err2 = generate_within(low, LEAD_MS, &all(), None, Some(screen(2_560, 600)))
            .expect_err("该拒");
        assert!(err2.contains("下边超出 136 px"), "{err2}");
    }

    #[test]
    fn 岛矩形越两条边时两条都点名_顺序固定为左右上下() {
        // 屏从 200 起、800 宽、600 高；岛 100…292 × 580…616 —— 左越 100、下越 16。
        let s = Rect::new(200, 0, 800, 600).expect("屏");
        let island = Rect::new(100, 580, 192, 36).expect("矩形");
        let err = Geometry::of_within(island, Some(Park::Right), Some(s)).expect_err("该拒");
        assert!(err.contains("左边超出 100 px"), "{err}");
        assert!(err.contains("下边超出 16 px"), "{err}");
        let (l, d) = (
            err.find("左边").expect("有左边"),
            err.find("下边").expect("有下边"),
        );
        assert!(l < d, "顺序该是左、右、上、下：{err}");
        assert!(!err.contains("右边超出"), "右边没越：{err}");
        assert!(!err.contains("上边超出"), "上边没越：{err}");
    }

    #[test]
    fn 岛矩形恰好贴边不算越界() {
        // 2368 + 192 = 2560 = 屏右缘，右开区间：贴边合法，不许因为「等于」被拒。
        let s = screen(2_560, 1_440);
        let geo = Geometry::of_within(贴右缘(), Some(Park::Left), Some(s)).expect("贴边该成");
        assert_eq!(geo.out_x, 2_128);
        // 纵向同理：y=1404 + 36 = 1440。
        let bottom = Rect::new(1_000, 1_404, 192, 36).expect("矩形");
        Geometry::of_within(bottom, Some(Park::Left), Some(s)).expect("贴下缘该成");
        // 整块在屏内时越界说明是空的 —— 把「没越」写成「越了 0 px」会让下游拿它当错。
        assert_eq!(edges_over(rect(), s), "");
    }

    #[test]
    fn 越界说明四条边各报各的() {
        let s = Rect::new(0, 0, 1_000, 800).expect("屏");
        // 逐条单独越 10 px 探一遍，确保四个方向的减法都对着该对的那条边。
        assert_eq!(
            edges_over(Rect::new(-10, 0, 100, 36).expect("r"), s),
            "左边超出 10 px"
        );
        assert_eq!(
            edges_over(Rect::new(910, 0, 100, 36).expect("r"), s),
            "右边超出 10 px"
        );
        assert_eq!(
            edges_over(Rect::new(0, -10, 100, 36).expect("r"), s),
            "上边超出 10 px"
        );
        assert_eq!(
            edges_over(Rect::new(0, 774, 100, 36).expect("r"), s),
            "下边超出 10 px"
        );
    }

    #[test]
    fn 校验屏不改坐标_只加一条约束() {
        let without = Geometry::of_within(rect(), None, None).expect("无屏");
        let with = Geometry::of_within(rect(), None, Some(screen(2_560, 1_440))).expect("有屏");
        assert_eq!(with.inside_x, without.inside_x);
        assert_eq!(with.inside_y, without.inside_y);
        assert_eq!(with.out_x, without.out_x);
        assert_eq!(with.park, without.park);
        assert!(without.screen.is_none());
        assert_eq!(with.screen, Some(screen(2_560, 1_440)));
    }

    #[test]
    fn 不给屏时右边只按非负校验_老行为不变() {
        // 这就是旧口径留下的缺口：贴右缘的岛，右停车点 2800 在 2560 宽的屏外，但生成器不知道屏多宽。
        let s = generate(贴右缘(), LEAD_MS, &[Seg::Sweep], Some(Park::Right)).expect("旧行为放行");
        assert_eq!(s.geo.out_x, 2_800);
        assert_eq!(s.screen, None);
        // 给了屏就拦住同一份输入 —— 两条断言一起钉住「新校验确实在起作用」。
        assert!(generate_within(
            贴右缘(),
            LEAD_MS,
            &[Seg::Sweep],
            Some(Park::Right),
            Some(screen(2_560, 1_440))
        )
        .is_err());
    }

    #[test]
    fn 正文头两行注释带上屏幕与停车侧() {
        let s = generate_within(
            rect(),
            LEAD_MS,
            &[Seg::Expand],
            None,
            Some(screen(2_560, 1_440)),
        )
        .expect("生成");
        let head: Vec<&str> = s.text.lines().take(3).collect();
        assert!(head[0].contains("停车侧 left"), "{:?}", head[0]);
        assert!(head[1].contains("屏幕 0,0,2560,1440"), "{:?}", head[1]);
        assert!(head[1].contains("x=624"), "{:?}", head[1]);
        // 注释行不进解析：解回来还是一段。
        assert_eq!(cursor::parse_paths(&s.text).expect("解得开").len(), 1);
        // 没给屏时不写那一行。
        let bare = gen_default();
        assert!(!bare.text.contains("屏幕 "), "{}", bare.text);
    }
}
