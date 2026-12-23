//! A–D ③ 的**采集器前半段**：把脚本化的指针路径，变成「按几何该看见的进出」并与产品自己的
//! 见证对账 —— **纯函数**。
//!
//! 为什么要有这一层：第三十批之前 ③ 只有「展开」那半段在真机上跑得起来，因为
//! `SendMessageW(WM_MOUSEMOVE)` 造得出悬停，却造不出 `WM_MOUSELEAVE`（系统按真实光标位置合成）。
//! 第八十五批让产品开始写见证，第八十六批补了见证的换算，剩下的洞是**没有谁去动真光标**：
//! 一个能驱动光标、按 25 ms 量宽的采集器不存在。
//!
//! 采集器本身要 `SetCursorPos` + `GetWindowRect`，只能在隔离桌面上跑。但它里面有两件与桌面
//! 无关的事，必须先写成能单测的函数：
//!
//! 1. **几何换算**：脚本说「第 0 ms 在 (1900,10)，第 40 ms 到 (960,10)，第 80 ms 回 (1900,10)」，
//!    岛体矩形已知 —— 这一段按几何该出现 `enter@…` / `leave@…` 哪几行。
//! 2. **两边对账**：产品 `ISLED_HOVER_LOG` 写的是「岛真的看见了什么」，几何算的是「按路径它应该
//!    看见什么」。两者对不上，说明**指针没送到窗口**（坐标错、被遮挡、DPI 换算错、光标被别的
//!    窗口抢走）—— 这正是纯宽度采样永远分不清的那种假绿：宽度没变，可能是「快速划过没展开」
//!    判据通过，也可能是「根本没进去」。
//!
//! 三条口径：
//!
//! - **几何见证不能顶替产品见证**：本模块算出来的行只用于对账，绝不许拿去喂 `compose` 合成
//!   采样文件 —— 那样 `sweep` 的通过就变成了「采集器认为指针进去了」，而判据要的是「岛看见了」。
//! - **对不上判未核实，不判失败**：产品少写一行，可能是它没收到消息（采集器的问题），也可能是
//!   岛没收到（产品的缺陷），本层分不出来，所以只报「对不上 + 差在哪」，由人去看。
//! - **1 ms 步进不猜插值**：两点之间按整数线性插值逐毫秒判是否在矩形内；插值截断误差 ≤1 px，
//!   与右开边界一起，落在 50 ms 的默认容差里。
//! - **段首状态是传进来的，不是猜的**：孤立一段不知道指针开跑前在哪，按第一点定
//!   （[`crossings`]）；串起来跑的一排段知道上一段把指针留在哪，把状态带过去
//!   （[`crossings_from`] + [`end_inside`]）。两种口径在「段首那一刻」不同，别混用。
//!
//! 脚本行格式（四个键，顺序无关，多一个不认识即整行作废）：
//!
//! ```text
//! seg=sweep<tab>base=5010<tab>t=0<tab>x=1900<tab>y=10
//! seg=sweep<tab>t=40<tab>x=960<tab>y=10
//! ```
//!
//! `seg=` 段名与 `timing::Seg` 同一套词（`expand` / `collapse` / `sweep` / `blip`）；`base=` 是
//! 该段的绝对刻度起点（`GetTickCount64`，与产品见证同一个计数器），只在段的第一行写，缺省 0；
//! `t=` 是段内相对毫秒（与采样文件同一根轴）；`x` / `y` 是屏幕物理像素。

use isle_core::hover_log::{self, Line, Witness};

use crate::timing::Seg;

/// 对账容差默认值：两拍（25 ms × 2）。
///
/// 为什么是两拍：产品那一侧的时间戳来自窗口过程收到消息那一刻，采集器这一侧来自按 1 ms 步进的
/// 插值。指针投递到窗口过程要过消息队列，实测抖动在一拍上下；容差取到两拍既不会被抖动骗，
/// 也不会把「差了一整段」当成吻合。
pub const DEFAULT_SKEW_MS: u64 = 50;

/// 岛体矩形：屏幕物理像素，右开下开（与 `GetWindowRect` 同一坐标系）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// 造一个。宽高必须为正 —— 零或负宽度会让「在不在里面」恒假，静默把整段判成没进岛。
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Result<Self, String> {
        if w <= 0 || h <= 0 {
            return Err(format!("矩形宽高必须为正，实得 {w}×{h}"));
        }
        Ok(Self { x, y, w, h })
    }

    /// 解 `x,y,w,h`。
    pub fn parse(text: &str) -> Result<Self, String> {
        let parts: Vec<&str> = text.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return Err(format!("矩形要四个数 `x,y,w,h`，实得 {:?}", text));
        }
        let n = |s: &str| -> Result<i32, String> {
            s.parse::<i32>().map_err(|e| format!("`{s}` 不是整数：{e}"))
        };
        Self::new(n(parts[0])?, n(parts[1])?, n(parts[2])?, n(parts[3])?)
    }

    /// 点在不在矩形内。右开下开：`x == x+w` 已经出界（窗口右边线不属于窗口）。
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// 脚本里的一个采样点：段内相对毫秒 + 屏幕物理像素。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub at_ms: u64,
    pub x: i32,
    pub y: i32,
}

/// 一段指针路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    pub seg: Seg,
    /// 该段的绝对刻度起点（产品见证同一个计数器）；缺省 0。
    pub base_ms: u64,
    pub points: Vec<Point>,
}

impl Path {
    /// 段内相对毫秒的下界（第一点）。对账时早于它的产品行算落到段外。
    pub fn start_ms(&self) -> u64 {
        self.points.first().map(|p| p.at_ms).unwrap_or(0)
    }

    /// 段内相对毫秒的上界（最后一点）。对账时产品行超出它就算落到段外。
    pub fn span_ms(&self) -> u64 {
        self.points.last().map(|p| p.at_ms).unwrap_or(0)
    }
}

/// 解脚本文件。空行与 `#` 注释跳过，其余每行五个键 `seg` / `base`（可选）/ `t` / `x` / `y`。
///
/// 校验：段名认识、段名不重复、`base` 只在首行且同段一致、`t` 不倒退、段与段不重叠。
pub fn parse_paths(text: &str) -> Result<Vec<Path>, String> {
    let mut out: Vec<Path> = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let no = idx + 1;
        let mut seg: Option<Seg> = None;
        let mut base: Option<u64> = None;
        let mut at: Option<u64> = None;
        let mut xs: Option<i32> = None;
        let mut ys: Option<i32> = None;
        for kv in line.split('\t') {
            let Some((k, v)) = kv.split_once('=') else {
                return Err(format!("第 {no} 行 `{kv}` 不是 `键=值`"));
            };
            match k {
                "seg" => {
                    if seg.is_some() {
                        return Err(format!("第 {no} 行 `seg=` 写了两遍"));
                    }
                    seg = Some(Seg::from_name(v).ok_or_else(|| {
                        format!(
                            "第 {no} 行段名 `{v}` 不认识（只认 expand / collapse / sweep / blip）"
                        )
                    })?);
                }
                "base" => {
                    if base.is_some() {
                        return Err(format!("第 {no} 行 `base=` 写了两遍"));
                    }
                    base = Some(parse_u64(v).map_err(|e| format!("第 {no} 行 base：{e}"))?);
                }
                "t" => {
                    if at.is_some() {
                        return Err(format!("第 {no} 行 `t=` 写了两遍"));
                    }
                    at = Some(parse_u64(v).map_err(|e| format!("第 {no} 行 t：{e}"))?);
                }
                "x" => {
                    if xs.is_some() {
                        return Err(format!("第 {no} 行 `x=` 写了两遍"));
                    }
                    xs = Some(parse_i32(v).map_err(|e| format!("第 {no} 行 x：{e}"))?);
                }
                "y" => {
                    if ys.is_some() {
                        return Err(format!("第 {no} 行 `y=` 写了两遍"));
                    }
                    ys = Some(parse_i32(v).map_err(|e| format!("第 {no} 行 y：{e}"))?);
                }
                other => return Err(format!("第 {no} 行有不认识的键 `{other}`")),
            }
        }
        let seg = seg.ok_or_else(|| format!("第 {no} 行缺 `seg=`"))?;
        let at = at.ok_or_else(|| format!("第 {no} 行缺 `t=`"))?;
        let x = xs.ok_or_else(|| format!("第 {no} 行缺 `x=`"))?;
        let y = ys.ok_or_else(|| format!("第 {no} 行缺 `y=`"))?;
        match out.last_mut() {
            Some(last) if last.seg == seg => {
                if let Some(b) = base {
                    if last.base_ms != b {
                        return Err(format!(
                            "第 {no} 行 `{}` 段中段改 `base={b}`（段首是 {}）",
                            seg.name(),
                            last.base_ms
                        ));
                    }
                }
                let prev = last.points.last().map(|p| p.at_ms).unwrap_or(0);
                if at < prev {
                    return Err(format!(
                        "第 {no} 行 `{}` 段时间倒退：{at} < {prev}",
                        seg.name()
                    ));
                }
                last.points.push(Point { at_ms: at, x, y });
            }
            _ => {
                if out.iter().any(|p| p.seg == seg) {
                    return Err(format!("第 {no} 行段名 `{}` 出现在两处", seg.name()));
                }
                out.push(Path {
                    seg,
                    base_ms: base.unwrap_or(0),
                    points: vec![Point { at_ms: at, x, y }],
                });
            }
        }
    }
    if out.is_empty() {
        return Err("脚本里一段都没有".to_string());
    }
    // 段与段按**绝对刻度**（`base + t`）排好再校验不重叠：声明顺序对结果没影响（判官按段名
    // 找段），但两段同时占着指针说明脚本写错了 —— 一个光标不可能同时在两个地方。
    //
    // 比的是绝对刻度不是 `t`：每段各有自己的 `base`，两段都从 `t=0` 起是正常写法（第八十八批
    // 的采集器就这么用），按 `t` 比会把这种脚本判成重叠，而真正会撞车的是绝对时刻相同。
    // 绝对刻度的加法一律不许裸加：手写脚本的 `base=` 顶到 64 位上沿时会 panic（rc 101）。
    // 这里是排序与重叠检测，饱和即够 —— 两段都顶到上沿意味着它们本来就排不出先后。
    out.sort_by_key(|p| p.base_ms.saturating_add(p.points[0].at_ms));
    for pair in out.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let (a_from, a_to) = (
            a.base_ms.saturating_add(a.start_ms()),
            a.base_ms.saturating_add(a.span_ms()),
        );
        let b_from = b.base_ms.saturating_add(b.start_ms());
        if b_from < a_to {
            return Err(format!(
                "段 `{}`（{}…{}）与 `{}`（从 {} 起）在绝对刻度上重叠：一个光标不可能同时在两个地方",
                a.seg.name(),
                a_from,
                a_to,
                b.seg.name(),
                b_from
            ));
        }
    }
    Ok(out)
}

/// 折线上任意时刻的位置：段内相对毫秒 → 屏幕像素，整数线性插值。
///
/// 段首之前取首点（那一刻光标还没到这进行，就停在第一个点），段尾之后返回 `None`
/// —— 那一刻已经不属于这一段，猜一个位置就是造数据。
///
/// **采集器和几何共用这一份插值**：`collect` 按它驱动光标，[`crossings`] 按它算进出。
/// 两边若各写一套 lerp，几何算出来的 enter 与真光标越线的时刻会差出半个像素级误差，
/// 而那一层对账正是用来查「指针没送进窗口」的，不能被自己的插值误差污染。
pub fn point_at(path: &Path, at_ms: u64) -> Option<Point> {
    let first = path.points.first()?;
    if at_ms <= first.at_ms {
        return Some(*first);
    }
    for pair in path.points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if at_ms <= b.at_ms {
            let span = b.at_ms - a.at_ms;
            if span == 0 {
                return Some(Point {
                    at_ms,
                    x: b.x,
                    y: b.y,
                });
            }
            let step = at_ms - a.at_ms;
            return Some(Point {
                at_ms,
                x: lerp(a.x, b.x, step, span),
                y: lerp(a.y, b.y, step, span),
            });
        }
    }
    None
}

/// 按几何算这一段的进出见证：段内相对毫秒，与采样文件同一根轴。
///
/// 段起点已经在矩形内也记一次 `enter`（采集器开跑时光标恰好压在岛上，这是真事，不该被吞）。
pub fn crossings(path: &Path, rect: Rect) -> Vec<Line> {
    let mut out = Vec::new();
    let Some(first) = path.points.first() else {
        return out;
    };
    let inside = rect.contains(first.x, first.y);
    if inside {
        out.push(Line::new(first.at_ms, Witness::Enter));
    }
    scan(path, rect, inside, first.at_ms, &mut out);
    out
}

/// 段首之前指针在不在岛上由外面告诉时的越线推算。
///
/// [`crossings`] 是**孤立一段**的口径：段首状态不知道，就按第一点定，段首那一刻只有它在岛内
/// 才记一条 `enter`。串起来跑的一排段不能这么算 —— 上一段把指针留在岛心，这一段头一个点在
/// 岛内，产品那边压根没有发生转换、什么都不会写，而按孤立口径几何会多出一条
/// 「该看见 `enter@段首`」。真机上「差在哪一段」正是会被这一条带偏：指针一动没动，表上却
/// 写着第一段就对不上，后面真正差的那一段反而被淹了。
///
/// 所以段首状态改成参数：它与第一点的内外**不一致**时，在 `first.at_ms` 记一条转换
/// （指针是被搬过去的，那一瞬确实发生了进出）；一致时什么都不记。
pub fn crossings_from(path: &Path, rect: Rect, inside_before: bool) -> Vec<Line> {
    let mut out = Vec::new();
    let Some(first) = path.points.first() else {
        return out;
    };
    let mut inside = inside_before;
    let now = rect.contains(first.x, first.y);
    if now != inside {
        let what = if now { Witness::Enter } else { Witness::Leave };
        out.push(Line::new(first.at_ms, what));
        inside = now;
    }
    scan(path, rect, inside, first.at_ms, &mut out);
    out
}

/// 从 `from_ms + 1` 扫到段尾，按 1 ms 步进记内外翻转。
///
/// 两个入口共用这一段：进出两种口径只在「段首那一刻记不记」上不同，往后逐毫秒的判法必须是
/// 同一份，否则同一段路径算出来的 `leave` 时刻会因入口不同而差几毫秒。
fn scan(path: &Path, rect: Rect, mut inside: bool, from_ms: u64, out: &mut Vec<Line>) {
    for t in (from_ms + 1)..=path.span_ms() {
        let Some(at) = point_at(path, t) else {
            break;
        };
        let now = rect.contains(at.x, at.y);
        if now != inside {
            let what = if now { Witness::Enter } else { Witness::Leave };
            out.push(Line::new(t, what));
            inside = now;
        }
    }
}

/// 一段走完之后指针在不在岛内：下一段拿它当段首状态。
///
/// 取最后一个点的位置：`span_ms` 就是最后一个点的 `at_ms`，段尾那一刻没有别的插值可能。
pub fn end_inside(path: &Path, rect: Rect) -> bool {
    path.points
        .last()
        .map(|p| rect.contains(p.x, p.y))
        .unwrap_or(false)
}

/// 把产品写的绝对刻度行搬进段内相对：`[开始, 段尾]` 之外的行丢掉。
///
/// 三个时刻都要：`base_ms` 是绝对刻度原点，`from_ms` 是段首（段内相对，可能不是 0 ——
/// 一段路径从第 100 ms 才开始写点），`to_ms` 是段尾。只给 base 与段尾会把段首之前的行
/// 也搬进来，于是上一段的行被算进这一段（第八十七批端到端真跑逮到的就是这个）。
///
/// 丢掉要计数（返回的第一个数是丢了几行）—— 静默丢弃会让「产品什么都没写」和「写在了别处」
/// 长得一样。
pub fn product_relative(
    product: &[Line],
    base_ms: u64,
    from_ms: u64,
    to_ms: u64,
) -> (usize, Vec<Line>) {
    let mut dropped = 0;
    let mut out = Vec::new();
    for line in product {
        let rel = line.at_ms.checked_sub(base_ms);
        let keep = matches!(rel, Some(r) if r >= from_ms && r <= to_ms);
        if !keep {
            dropped += 1;
            continue;
        }
        let rel = line.at_ms - base_ms;
        out.push(Line::new(rel, line.what));
    }
    (dropped, out)
}

/// 两边对账的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrossCheck {
    /// 两边都有、时刻在容差内的一对。
    pub agreed: usize,
    /// 几何有、产品没写：指针没送到窗口。
    pub only_cursor: Vec<Line>,
    /// 产品写了、几何里没有：矩形或坐标不对。
    pub only_product: Vec<Line>,
    /// 对上那几对里最大的时间偏差。
    pub max_skew_ms: u64,
}

impl CrossCheck {
    /// 是否完全对上（对得上、也没有多出来的行）。
    pub fn clean(&self) -> bool {
        self.only_cursor.is_empty() && self.only_product.is_empty()
    }

    /// 一句话结论：对不上时点名差在哪，不猜原因。
    pub fn summary(&self) -> String {
        if self.clean() {
            return format!(
                "对账一致 {} 对（最大偏差 {} ms）",
                self.agreed, self.max_skew_ms
            );
        }
        let mut parts = Vec::new();
        if !self.only_cursor.is_empty() {
            parts.push(format!(
                "几何该看见 {} 条，产品没写（{}）—— 指针可能没送进窗口",
                self.only_cursor.len(),
                words(&self.only_cursor)
            ));
        }
        if !self.only_product.is_empty() {
            parts.push(format!(
                "产品写了 {} 条，几何里没有（{}）—— 岛体矩形或坐标可能不对",
                self.only_product.len(),
                words(&self.only_product)
            ));
        }
        format!("对不上（{}）", parts.join("；"))
    }
}

fn words(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|l| format!("{}@{}", l.what.word(), l.at_ms))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 按顺序、按同类事件、在容差内配对。多出来的两侧各自留名单，不互相抵消。
pub fn cross_check(cursor: &[Line], product: &[Line], tol_ms: u64) -> CrossCheck {
    let mut used = vec![false; product.len()];
    let mut out = CrossCheck::default();
    for want in cursor {
        let mut hit = None;
        for (i, got) in product.iter().enumerate() {
            if used[i] || got.what != want.what {
                continue;
            }
            let skew = got.at_ms.abs_diff(want.at_ms);
            if skew <= tol_ms {
                hit = Some((i, skew));
                break;
            }
        }
        match hit {
            Some((i, skew)) => {
                used[i] = true;
                out.agreed += 1;
                out.max_skew_ms = out.max_skew_ms.max(skew);
            }
            None => out.only_cursor.push(*want),
        }
    }
    for (i, got) in product.iter().enumerate() {
        if !used[i] {
            out.only_product.push(*got);
        }
    }
    out
}

fn lerp(from: i32, to: i32, step: u64, span: u64) -> i32 {
    let d = i64::from(to) - i64::from(from);
    let v = i64::from(from) + (d * step as i64) / span as i64;
    v as i32
}

fn parse_u64(s: &str) -> Result<u64, String> {
    s.trim()
        .parse::<u64>()
        .map_err(|e| format!("`{s}` 不是非负整数：{e}"))
}

fn parse_i32(s: &str) -> Result<i32, String> {
    s.trim()
        .parse::<i32>()
        .map_err(|e| format!("`{s}` 不是整数：{e}"))
}

/// 产品见证行的原样解析入口（与 `compose` 用同一个解析器，坏行处置不许有两种口径）。
pub fn product_lines(text: &str) -> Vec<Line> {
    hover_log::entries(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::new(864, 0, 192, 36).expect("矩形")
    }

    fn path(seg: Seg, pts: &[(u64, i32, i32)]) -> Path {
        Path {
            seg,
            base_ms: 0,
            points: pts
                .iter()
                .map(|&(at_ms, x, y)| Point { at_ms, x, y })
                .collect(),
        }
    }

    fn words(lines: &[Line]) -> Vec<(u64, Witness)> {
        lines.iter().map(|l| (l.at_ms, l.what)).collect()
    }

    #[test]
    fn 直穿岛体进出各一次() {
        // 岛体在 x=864..1056，y=0..36；指针在 y=10 从左往右穿过去再回来。
        let p = path(Seg::Sweep, &[(0, 700, 10), (40, 960, 10), (80, 700, 10)]);
        let got = words(&crossings(&p, rect()));
        assert_eq!(got.len(), 2, "进去一次出来一次：{got:?}");
        assert_eq!(got[0].1, Witness::Enter);
        assert_eq!(got[1].1, Witness::Leave);
        assert_eq!(
            got[0].0, 26,
            "x 从 700 走到 864（164/260 × 40 ≈ 25.2 ms，取第一毫秒越线）"
        );
        assert_eq!(
            got[1].0, 55,
            "回程从 960 往左，x 掉到 864 以下（15 ms 之后）"
        );
    }

    #[test]
    fn 从岛上缘上方掠过不进入() {
        let p = path(Seg::Sweep, &[(0, 700, 60), (40, 960, 60), (80, 700, 60)]);
        assert!(crossings(&p, rect()).is_empty(), "y=60 全在岛体下方");
    }

    #[test]
    fn 停在岛内只有进入没有离开() {
        let p = path(Seg::Expand, &[(0, 700, 10), (40, 960, 10), (400, 960, 10)]);
        let got = words(&crossings(&p, rect()));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1, Witness::Enter);
    }

    #[test]
    fn 段起点已在岛内记一次进入() {
        let p = path(Seg::Collapse, &[(0, 960, 18), (200, 960, 90)]);
        let got = words(&crossings(&p, rect()));
        assert_eq!(got[0], (0, Witness::Enter), "开跑时光标就压在岛上");
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[1].1, Witness::Leave);
    }

    #[test]
    fn 段首状态带进来说明指针早就在岛上() {
        // 上一段把指针留在岛心，这一段头一个点还在岛心：产品那边没有发生转换，一行都不写。
        let p = path(Seg::Collapse, &[(0, 960, 18), (200, 960, 90)]);
        let got = words(&crossings_from(&p, rect(), true));
        assert_eq!(got.len(), 1, "只该剩离开那一条：{got:?}");
        assert_eq!(got[0].1, Witness::Leave);
        // 孤立口径会把段首那一下记成进入 —— 两种口径的差别就在这里，别混用。
        assert_eq!(words(&crossings(&p, rect())).len(), 2);
    }

    #[test]
    fn 段首状态不一致时在段首记一条转换() {
        // 上一段留在岛内，这一段头一个点已经在岛外：指针是被搬过去的，那一瞬确实出界。
        let p = path(
            Seg::Expand,
            &[(0, 1900, 10), (100, 960, 10), (800, 960, 10)],
        );
        let got = words(&crossings_from(&p, rect(), true));
        assert_eq!(got[0], (0, Witness::Leave), "{got:?}");
        assert_eq!(got.len(), 2, "离开一次、再进来一次：{got:?}");
        assert_eq!(got[1].1, Witness::Enter);
        assert!(end_inside(&p, rect()), "走完停在岛心");
        assert!(
            !end_inside(
                &path(Seg::Sweep, &[(0, 700, 10), (40, 960, 10), (80, 700, 10)]),
                rect()
            ),
            "划过那一段走完在岛外"
        );
    }

    #[test]
    fn 贴左边线算进入贴右边线算出界() {
        let r = Rect::new(0, 0, 192, 36).expect("矩形");
        assert!(r.contains(0, 0), "左上角属于窗口");
        assert!(r.contains(191, 35));
        assert!(!r.contains(192, 10), "右边线不属于窗口");
        assert!(!r.contains(0, 36), "下边线不属于窗口");
    }

    #[test]
    fn 矩形宽高为零要报错() {
        assert!(Rect::new(0, 0, 0, 36).is_err());
        assert!(Rect::parse("10,10,192").is_err());
        assert_eq!(Rect::parse(" 10 , 10 , 192 , 36 ").unwrap().w, 192);
    }

    #[test]
    fn 脚本时间倒退要报错() {
        let text = "seg=sweep\tt=40\tx=1\ty=1\nseg=sweep\tt=20\tx=2\ty=2\n";
        let e = parse_paths(text).expect_err("倒退要报错");
        assert!(e.contains("时间倒退"), "{e}");
    }

    #[test]
    fn 段与段时间重叠要报错() {
        let text = "seg=sweep\tt=0\tx=1\ty=1\nseg=sweep\tt=40\tx=2\ty=2\n\
                    seg=blip\tt=20\tx=3\ty=3\nseg=blip\tt=60\tx=4\ty=4\n";
        let e = parse_paths(text).expect_err("重叠要报错");
        assert!(e.contains("重叠"), "{e}");
    }

    #[test]
    fn 两段各有基线时按绝对刻度判重叠() {
        // 两段都从 t=0 起，但 base 差得远 —— 真光标先在 5000 附近划一下，再到 9000 展开。
        let ok = "seg=sweep\tbase=5000\tt=0\tx=1900\ty=10\nseg=sweep\tt=50\tx=1900\ty=10\n\
                  seg=expand\tbase=9000\tt=0\tx=960\ty=10\nseg=expand\tt=520\tx=960\ty=10\n";
        let got = parse_paths(ok).expect("绝对刻度不重叠，该放行");
        assert_eq!(
            got.iter().map(|p| p.seg.name()).collect::<Vec<_>>(),
            vec!["sweep", "expand"],
            "按绝对刻度排：5000 那段在前"
        );
        // 绝对时刻撞车才算重叠：expand 占 5000…5600，sweep 从 5050 起。
        let bad = "seg=expand\tbase=5000\tt=0\tx=960\ty=10\nseg=expand\tt=600\tx=960\ty=10\n\
                   seg=sweep\tbase=5050\tt=0\tx=1900\ty=10\nseg=sweep\tt=50\tx=1900\ty=10\n";
        let e = parse_paths(bad).expect_err("绝对刻度重叠要报错");
        assert!(e.contains("重叠"), "{e}");
        assert!(e.contains("5050"), "要点名撞在哪个绝对时刻：{e}");
    }

    #[test]
    fn 基线顶到上沿时解析不崩也不乱判重叠() {
        // 两段都写在 64 位上沿附近：以前 `base + t` 裸加会 panic（rc 101）。
        // 走饱和之后两段都贴在上沿，谁先谁后本就分不出来 —— 不许因此凭空判成重叠。
        let text = "seg=sweep\tbase=18446744073709551615\tt=0\tx=1\ty=1\n\
                    seg=sweep\tt=50\tx=1\ty=1\n";
        let got = parse_paths(text).expect("贴在上沿也该解得开");
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn 段名重复要报错() {
        let text = "seg=sweep\tt=0\tx=1\ty=1\nseg=blip\tt=10\tx=1\ty=1\n\
                    seg=sweep\tt=20\tx=1\ty=1\n";
        let e = parse_paths(text).expect_err("重复段名要报错");
        assert!(e.contains("两处"), "{e}");
    }

    #[test]
    fn 少键与多键都要报错() {
        let e = parse_paths("seg=sweep\tt=0\tx=1\n").expect_err("缺 y");
        assert!(e.contains("缺 `y=`"), "{e}");
        let e = parse_paths("seg=sweep\tt=0\tx=1\ty=1\tz=9\n").expect_err("多键");
        assert!(e.contains("不认识的键"), "{e}");
        let e = parse_paths("seg=skim\tt=0\tx=1\ty=1\n").expect_err("段名不认识");
        assert!(e.contains("不认识"), "{e}");
        assert!(parse_paths("# 只有注释\n\n").is_err(), "空脚本要报错");
    }

    #[test]
    fn 段中改基线要报错() {
        let text = "seg=sweep\tbase=100\tt=0\tx=1\ty=1\nseg=sweep\tbase=200\tt=10\tx=1\ty=1\n";
        let e = parse_paths(text).expect_err("改基线要报错");
        assert!(e.contains("改 `base"), "{e}");
    }

    #[test]
    fn 乱序段照时间重排() {
        let text = "seg=blip\tt=200\tx=1\ty=1\nseg=blip\tt=260\tx=1\ty=1\n\
                    seg=expand\tt=0\tx=1\ty=1\nseg=expand\tt=40\tx=1\ty=1\n";
        let paths = parse_paths(text).expect("能解");
        assert_eq!(paths[0].seg, Seg::Expand);
        assert_eq!(paths[1].seg, Seg::Blip);
    }

    #[test]
    fn 对账一致时报吻合条数与最大偏差() {
        let cursor = vec![Line::new(29, Witness::Enter), Line::new(51, Witness::Leave)];
        let product = vec![Line::new(35, Witness::Enter), Line::new(44, Witness::Leave)];
        let got = cross_check(&cursor, &product, DEFAULT_SKEW_MS);
        assert!(got.clean(), "{got:?}");
        assert_eq!(got.agreed, 2);
        assert_eq!(got.max_skew_ms, 7, "44 与 51 差 7");
        assert!(got.summary().contains("对账一致 2 对"), "{}", got.summary());
    }

    #[test]
    fn 产品一行没写要判指针没送进窗口() {
        let cursor = vec![Line::new(29, Witness::Enter), Line::new(51, Witness::Leave)];
        let got = cross_check(&cursor, &[], DEFAULT_SKEW_MS);
        assert!(!got.clean());
        assert_eq!(got.only_cursor.len(), 2);
        let s = got.summary();
        assert!(s.contains("产品没写"), "{s}");
        assert!(s.contains("enter@29"), "{s}");
    }

    #[test]
    fn 产品多写一行要单独点名() {
        let cursor = vec![Line::new(29, Witness::Enter)];
        let product = vec![Line::new(30, Witness::Enter), Line::new(90, Witness::Leave)];
        let got = cross_check(&cursor, &product, DEFAULT_SKEW_MS);
        assert_eq!(got.agreed, 1);
        assert_eq!(got.only_product.len(), 1);
        assert_eq!(got.only_product[0].at_ms, 90);
        assert!(got.summary().contains("产品写了 1 条"), "{}", got.summary());
    }

    #[test]
    fn 偏差超过容差算不吻合() {
        let cursor = vec![Line::new(29, Witness::Enter)];
        let product = vec![Line::new(120, Witness::Enter)];
        let got = cross_check(&cursor, &product, DEFAULT_SKEW_MS);
        assert_eq!(got.agreed, 0);
        assert_eq!(got.only_cursor.len(), 1);
        assert_eq!(got.only_product.len(), 1);
    }

    #[test]
    fn 段外产品行要丢掉并计数() {
        let product = vec![
            Line::new(4_900, Witness::Enter),
            Line::new(5_020, Witness::Enter),
            Line::new(5_050, Witness::Leave),
            Line::new(9_000, Witness::Leave),
        ];
        let (dropped, rel) = product_relative(&product, 5_000, 0, 80);
        assert_eq!(dropped, 2, "起点前一条、段尾后一条");
        assert_eq!(rel.len(), 2);
        assert_eq!(rel[0].at_ms, 20);
    }

    #[test]
    fn 段首不是零时起点之前的行要丢() {
        // 一段 expand 从 100 ms 才开始写点；产品在 base+44 那一行属于上一段，不许搬进来。
        let product = vec![
            Line::new(9_044, Witness::Enter),
            Line::new(9_136, Witness::Enter),
            Line::new(9_600, Witness::Leave),
        ];
        let (dropped, rel) = product_relative(&product, 9_000, 100, 540);
        assert_eq!(dropped, 2, "起点前一条、段尾后一条");
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].at_ms, 136);
    }

    #[test]
    fn 整链划过段按几何与产品都看得见() {
        // 一整段「快速划过」：0 ms 在岛右外侧，40 ms 到岛中，80 ms 回右外侧。
        let script = "seg=sweep\tbase=5000\tt=0\tx=1900\ty=10\n\
                      seg=sweep\tt=40\tx=960\ty=10\n\
                      seg=sweep\tt=80\tx=1900\ty=10\n";
        let paths = parse_paths(script).expect("能解");
        let p = &paths[0];
        let cur = crossings(p, rect());
        assert_eq!(cur.len(), 2, "{:?}", words(&cur));
        // 产品那一侧写绝对刻度，慢一拍到达。
        let product = vec![
            Line::new(5_000 + cur[0].at_ms + 6, Witness::Enter),
            Line::new(5_000 + cur[1].at_ms + 5, Witness::Leave),
        ];
        let (dropped, rel) = product_relative(&product, p.base_ms, p.start_ms(), p.span_ms());
        assert_eq!(dropped, 0);
        let got = cross_check(&cur, &rel, DEFAULT_SKEW_MS);
        assert!(got.clean(), "{got:?}");
        assert_eq!(got.agreed, 2);
    }
}
