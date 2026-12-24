//! A–D ③ 的**采集器后半段**：把两股原始流合成一份判定能吃的采样文件 —— **纯函数**。
//!
//! 为什么要有这一层：③ 的采样文件里 `t=` 是**段内相对**毫秒（u32），而产品落盘的见证
//! （`ISLED_HOVER_LOG`，见 `isle_core::hover_log`）写的是**绝对**毫秒（`GetTickCount64`，u64），
//! 宽度采样器自然也是绝对时刻。两边都不能改：产品那侧写绝对值是它唯一知道的时钟，采样文件的
//! `t=` 是 u32 —— 机器连开 49 天以上就会溢出。所以换算必须落在**采集器**。
//!
//! 换算若靠人手抄，出来的就不是证据而是作文：抄错一个数，`sweep` 会判通过，而这一条
//! 正是「快速划过没展开」的唯一防线。这一层把换算写成代码，并且：
//!
//! - **不补造见证**：窗口里没有 `enter` / `leave` 就不写，判官照旧判未核实，只在附注里点名。
//! - **不跨段借见证**：只取落在本窗口内的行；窗口外的拍与见证被丢掉并计数（采样器一直在采，
//!   用到的只是声明的那几段）。
//! - **不猜段界**：窗口由调用方按绝对毫秒声明，本模块不按宽度曲线反推「这里应该是展开」。
//!
//! 三种输入都是文本，逐行严格（多一个键即报错）：
//!
//! ```text
//! 拍文件（宽度采样器写的）      窗口文件（采集脚本声明的）
//! t=1000<tab>w=192              seg=expand<tab>from=1000<tab>to=1600
//! t=1025<tab>w=241              seg=sweep<tab>from=5000<tab>to=5400
//! ```
//!
//! 输出即 `timing::tracks` 认识的采样文本，段内宽度与见证按时刻交错排列。

use isle_core::hover_log;

use crate::timing::Seg;

/// 一拍原始宽度采样：绝对毫秒。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beat {
    pub at_ms: u64,
    pub w: u32,
}

/// 一段取样窗：绝对毫秒，左闭右开。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub seg: Seg,
    pub from_ms: u64,
    pub to_ms: u64,
}

/// 合成结果：采样文本 + 给人看的附注（丢了什么、哪段缺见证）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Composed {
    pub text: String,
    pub notes: Vec<String>,
}

/// 解拍文件。空行与 `#` 开头的注释行跳过，其余必须是 `t=<ms>\tw=<px>`。
pub fn parse_beats(text: &str) -> Result<Vec<Beat>, String> {
    let mut out = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let n = idx + 1;
        let kv = split_kv(line, n)?;
        match kv.as_slice() {
            [("t", t), ("w", w)] => out.push(Beat {
                at_ms: parse_u64(t, n, "时刻")?,
                w: parse_u32(w, n, "宽度")?,
            }),
            _ => return Err(format!("第 {n} 行 `{line}` 不是 `t=<ms>\\tw=<px>`")),
        }
    }
    Ok(out)
}

/// 解窗口文件，并当场校验：每段 `to > from`、段与段互不重叠、段名不重复。
///
/// 窗口按起点排序后再校验 —— 声明顺序不影响结果（判官按段名找段），所以倒序不算错；但
/// **重叠必须报错**：同一拍落进两个窗口，「宽度没变」会在两段各算一次，而两段判据不同，
/// 谁也说不清那一下到底验的是哪条。
pub fn parse_windows(text: &str) -> Result<Vec<Window>, String> {
    let mut out: Vec<Window> = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let n = idx + 1;
        let kv = split_kv(line, n)?;
        let window = match kv.as_slice() {
            [("seg", name), ("from", from), ("to", to)] => {
                let seg =
                    Seg::from_name(name).ok_or_else(|| format!("第 {n} 行段名 `{name}` 不认识"))?;
                Window {
                    seg,
                    from_ms: parse_u64(from, n, "起点")?,
                    to_ms: parse_u64(to, n, "终点")?,
                }
            }
            _ => {
                return Err(format!(
                    "第 {n} 行 `{line}` 不是 `seg=<名>\\tfrom=<ms>\\tto=<ms>`"
                ))
            }
        };
        if window.to_ms <= window.from_ms {
            return Err(format!(
                "第 {n} 行窗口 {}({}…{}) 为空：终点必须大于起点",
                window.seg.name(),
                window.from_ms,
                window.to_ms
            ));
        }
        out.push(window);
    }
    if out.is_empty() {
        return Err("窗口文件里一行窗口都没有：不知按什么切段".to_string());
    }
    out.sort_by_key(|w| w.from_ms);
    for i in 1..out.len() {
        let (prev, cur) = (out[i - 1], out[i]);
        if cur.from_ms < prev.to_ms {
            return Err(format!(
                "窗口 {}({}…{}) 与 {}({}…{}) 重叠：窗口必须互不重叠（同一拍不能落进两段）",
                prev.seg.name(),
                prev.from_ms,
                prev.to_ms,
                cur.seg.name(),
                cur.from_ms,
                cur.to_ms
            ));
        }
        if cur.seg == prev.seg {
            return Err(format!(
                "段名 `{}` 重复：同段两次，判官只会取第一段，后一段会被静默吞掉",
                cur.seg.name()
            ));
        }
    }
    Ok(out)
}

/// 合成采样文本。
///
/// `seen` 直接吃产品 `hover_log` 的行（`entries` 读回来的那种），保证两侧对「哪一行算数」
/// 是同一套解析器。窗口外的一律丢弃并计数 —— 不静默，也不搬进别的段。
pub fn compose(
    beats: &[Beat],
    seen: &[hover_log::Line],
    windows: &[Window],
    dpi: Option<u32>,
) -> Result<Composed, String> {
    if windows.is_empty() {
        return Err("没有窗口可切".to_string());
    }
    let mut notes: Vec<String> = Vec::new();
    let mut text = String::new();
    text.push_str(&format!(
        "# 由 verify-rig compose 合成：拍 {} / 见证 {} / 窗口 {}；t= 为段内相对毫秒\n",
        beats.len(),
        seen.len(),
        windows.len()
    ));
    // 尺子写在文件里：采集那一台的 dpi 只有采集侧知道，判定侧（常在 Linux）读不到。
    // 这一行是注释，`tracks` / `parse_beats` 会忽略它，不影响解析。
    if let Some(dpi) = dpi {
        text.push_str(&crate::timing::dpi_head(dpi));
    }

    let mut used_beats = 0usize;
    let mut used_seen = 0usize;
    for window in windows {
        let span = window.to_ms - window.from_ms;
        if span > u32::MAX as u64 {
            return Err(format!(
                "窗口 {}({}…{}) 长 {span} ms，超过采样文件 `t=` 的 u32 范围",
                window.seg.name(),
                window.from_ms,
                window.to_ms
            ));
        }
        let mut rows: Vec<(u64, bool, String)> = Vec::new();
        for beat in beats {
            if beat.at_ms < window.from_ms || beat.at_ms >= window.to_ms {
                continue;
            }
            used_beats += 1;
            rows.push((
                beat.at_ms - window.from_ms,
                false,
                format!("t={}\tw={}\n", beat.at_ms - window.from_ms, beat.w),
            ));
        }
        for line in seen {
            if line.at_ms < window.from_ms || line.at_ms >= window.to_ms {
                continue;
            }
            used_seen += 1;
            rows.push((
                line.at_ms - window.from_ms,
                true,
                format!(
                    "t={}\te={}\n",
                    line.at_ms - window.from_ms,
                    line.what.word()
                ),
            ));
        }
        // 同一时刻见证排在宽度之前：先「看见进来」，再是那一拍的宽度。
        rows.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));

        let has_beat = rows.iter().any(|r| !r.1);
        let has_seen = rows.iter().any(|r| r.1);
        text.push_str(&format!("seg={}\n", window.seg.name()));
        for (_, _, line) in &rows {
            text.push_str(line);
        }
        if !has_beat {
            text.push_str(&format!(
                "# 这一段没有采到一拍（窗口 {}…{}）\n",
                window.from_ms, window.to_ms
            ));
            notes.push(format!(
                "{} 段（{}…{}）一拍都没采到：判官会判未核实",
                window.seg.label(),
                window.from_ms,
                window.to_ms
            ));
        }
        if !has_seen {
            notes.push(format!(
                "{} 段（{}…{}）没有岛看见指针进出的见证：判官会判未核实（本模块不补造）",
                window.seg.label(),
                window.from_ms,
                window.to_ms
            ));
        }
    }

    let dropped_beats = beats.len() - used_beats;
    let dropped_seen = seen.len() - used_seen;
    if dropped_beats > 0 {
        notes.push(format!(
            "{dropped_beats} 拍落在所有窗口之外（采样器一直在采，取用的只是声明的那几段）"
        ));
    }
    if dropped_seen > 0 {
        notes.push(format!(
            "{dropped_seen} 行见证落在窗口之外：没搬进任何段（跨段借见证等于造证据）"
        ));
    }
    Ok(Composed { text, notes })
}

fn split_kv(line: &str, n: usize) -> Result<Vec<(&str, &str)>, String> {
    let mut kv = Vec::new();
    for tok in line.split('\t') {
        let (k, v) = tok
            .split_once('=')
            .ok_or_else(|| format!("第 {n} 行 `{tok}` 不是 键=值"))?;
        kv.push((k.trim(), v.trim()));
    }
    Ok(kv)
}

fn parse_u64(v: &str, n: usize, what: &str) -> Result<u64, String> {
    v.parse()
        .map_err(|_| format!("第 {n} 行{what} `{v}` 不是非负整数"))
}

fn parse_u32(v: &str, n: usize, what: &str) -> Result<u32, String> {
    v.parse()
        .map_err(|_| format!("第 {n} 行{what} `{v}` 不是非负整数"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timing;

    fn beat_lines(base: u64, samples: &[(u32, u32)]) -> Vec<Beat> {
        samples
            .iter()
            .map(|(t, w)| Beat {
                at_ms: base + *t as u64,
                w: *w,
            })
            .collect()
    }

    fn seen_lines(base: u64, pairs: &[(u32, hover_log::Witness)]) -> Vec<hover_log::Line> {
        pairs
            .iter()
            .map(|(t, what)| hover_log::Line::new(base + *t as u64, *what))
            .collect()
    }

    fn window(seg: Seg, from_ms: u64, to_ms: u64) -> Window {
        Window {
            seg,
            from_ms,
            to_ms,
        }
    }

    #[test]
    fn 合成后能解回同一段() {
        let beats = beat_lines(1000, &[(0, 192), (25, 241), (50, 480)]);
        let c = compose(&beats, &[], &[window(Seg::Expand, 1000, 1600)], None).unwrap();
        let parsed = timing::tracks(&c.text).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].seg(), Some(Seg::Expand));
        assert_eq!(parsed[0].samples, vec![(0, 192), (25, 241), (50, 480)]);
        assert!(parsed[0].seen.is_empty());
    }

    #[test]
    fn 见证按时刻插在段内() {
        let beats = beat_lines(1000, &[(0, 192), (25, 192)]);
        let seen = seen_lines(
            1000,
            &[
                (0, hover_log::Witness::Enter),
                (120, hover_log::Witness::Leave),
            ],
        );
        let c = compose(&beats, &seen, &[window(Seg::Sweep, 1000, 1400)], None).unwrap();
        let parsed = timing::tracks(&c.text).unwrap();
        assert_eq!(parsed[0].samples, vec![(0, 192), (25, 192)]);
        assert_eq!(
            parsed[0].seen,
            vec![timing::Seen::Enter(0), timing::Seen::Leave(120)]
        );
        // 文本顺序：同刻见证在前，其余按时刻
        let lines: Vec<&str> = c
            .text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("seg="))
            .collect();
        assert_eq!(
            lines,
            vec![
                "t=0\te=enter",
                "t=0\tw=192",
                "t=25\tw=192",
                "t=120\te=leave"
            ]
        );
    }

    #[test]
    fn 段外的拍与见证被丢并计数() {
        let beats = beat_lines(1000, &[(0, 192), (500, 192), (900, 192)]);
        let seen = seen_lines(
            1000,
            &[
                (700, hover_log::Witness::Enter),
                (900, hover_log::Witness::Leave),
            ],
        );
        let c = compose(&beats, &seen, &[window(Seg::Expand, 1000, 1600)], None).unwrap();
        let parsed = timing::tracks(&c.text).unwrap();
        assert_eq!(parsed[0].samples, vec![(0, 192), (500, 192)]);
        assert!(parsed[0].seen.is_empty(), "窗口外的见证不许搬进来");
        assert!(
            c.notes.iter().any(|n| n.contains("1 拍落在所有窗口之外")),
            "{:?}",
            c.notes
        );
        assert!(
            c.notes.iter().any(|n| n.contains("2 行见证落在窗口之外")),
            "{:?}",
            c.notes
        );
    }

    #[test]
    fn 没有见证就不写见证也不补造() {
        let beats = beat_lines(5000, &[(0, 192), (25, 192)]);
        let c = compose(&beats, &[], &[window(Seg::Sweep, 5000, 5400)], None).unwrap();
        assert!(!c.text.contains("\te="), "{}", c.text);
        assert!(c
            .notes
            .iter()
            .any(|n| n.contains("没有岛看见指针进出的见证")));
        let parsed = timing::tracks(&c.text).unwrap();
        let v = timing::sweep_verdict(&parsed[0], timing::Widths::base());
        assert!(
            matches!(v, crate::judge::Verdict::Unverified { .. }),
            "{v:?}"
        );
    }

    #[test]
    fn 有见证的划过段判通过() {
        let beats = beat_lines(5000, &[(0, 192), (25, 192), (50, 197)]);
        let seen = seen_lines(
            5000,
            &[
                (0, hover_log::Witness::Enter),
                (90, hover_log::Witness::Leave),
            ],
        );
        let c = compose(&beats, &seen, &[window(Seg::Sweep, 5000, 5400)], None).unwrap();
        let parsed = timing::tracks(&c.text).unwrap();
        let v = timing::sweep_verdict(&parsed[0], timing::Widths::base());
        assert!(v.is_pass(), "{v:?}\n{}", c.notes.join("\n"));
    }

    #[test]
    fn 乱序的拍按时间排好() {
        let beats = vec![
            Beat {
                at_ms: 1050,
                w: 480,
            },
            Beat {
                at_ms: 1000,
                w: 192,
            },
        ];
        let c = compose(&beats, &[], &[window(Seg::Expand, 1000, 1600)], None).unwrap();
        let parsed = timing::tracks(&c.text).unwrap();
        assert_eq!(parsed[0].samples, vec![(0, 192), (50, 480)]);
    }

    #[test]
    fn 窗口空的段也留段名并记附注() {
        let beats = beat_lines(1000, &[(0, 192)]);
        let c = compose(&beats, &[], &[window(Seg::Collapse, 9000, 9500)], None).unwrap();
        assert!(c.text.contains("seg=collapse\n"), "{}", c.text);
        assert!(c.text.contains("这一段没有采到一拍"), "{}", c.text);
        assert!(c.notes.iter().any(|n| n.contains("一拍都没采到")));
    }

    #[test]
    fn 窗口重叠要报错倒序照时间重排() {
        let s = "seg=expand\tfrom=1000\tto=1600\nseg=sweep\tfrom=1500\tto=1900\n";
        let e = parse_windows(s).unwrap_err();
        assert!(e.contains("重叠"), "{e}");

        // 倒序不算错：判官按段名找段，声明顺序不影响结果
        let s = "seg=expand\tfrom=2000\tto=2600\nseg=sweep\tfrom=1000\tto=1400\n";
        let w = parse_windows(s).unwrap();
        assert_eq!(w[0].seg, Seg::Sweep);
        assert_eq!(w[1].seg, Seg::Expand);

        // 首尾相接不算重叠
        let ok = parse_windows("seg=expand\tfrom=1000\tto=1600\nseg=sweep\tfrom=1600\tto=1900\n");
        assert_eq!(ok.unwrap().len(), 2);
    }

    #[test]
    fn 同段写两次要报错() {
        let e = parse_windows("seg=expand\tfrom=1000\tto=1600\nseg=expand\tfrom=2000\tto=2600\n")
            .unwrap_err();
        assert!(e.contains("重复"), "{e}");
    }

    #[test]
    fn 窗口为空要报错() {
        assert!(parse_windows("seg=expand\tfrom=1600\tto=1600\n")
            .unwrap_err()
            .contains("必须大于起点"));
        assert!(parse_windows("# 只有注释\n")
            .unwrap_err()
            .contains("一行窗口都没有"));
    }

    #[test]
    fn 窗口超过u32范围要报错() {
        let e = compose(
            &[],
            &[],
            &[window(Seg::Expand, 0, u32::MAX as u64 + 1)],
            None,
        )
        .unwrap_err();
        assert!(e.contains("u32"), "{e}");
    }

    #[test]
    fn 拍文件解析严格() {
        assert_eq!(
            parse_beats("# 头\nt=1000\tw=192\n\n").unwrap(),
            vec![Beat {
                at_ms: 1000,
                w: 192
            }]
        );
        assert!(parse_beats("t=1000\tw=192\tx=1\n").is_err());
        assert!(parse_beats("t=一千\tw=192\n").is_err());
        assert!(parse_beats("seg=expand\n").is_err());
        assert!(parse_beats("乱写\n").is_err());
    }

    /// 整链：绝对时刻的拍 + 产品格式的见证 → 合成 → 判官四段全过。
    ///
    /// 宽度序列直接借 `timing::simulate` 出的 golden（产品自己的状态机），只为证明
    /// 「绝对时刻进、判定通过出」这条路是通的，不是断言真机就该长这样。
    #[test]
    fn 整链四段全过() {
        use isle_core::island_hover::Event;

        let step = 25i64;
        let expand = timing::simulate(&[(0, Event::Enter)], 600, step);
        let collapse: Vec<(u32, u32)> =
            timing::simulate(&[(0, Event::Enter), (600, Event::Leave)], 1_300, step)
                .into_iter()
                .filter(|(t, _)| *t >= 600)
                .map(|(t, w)| (t - 600, w))
                .collect();
        let sweep = timing::simulate(&[(0, Event::Enter), (80, Event::Leave)], 600, step);
        let blip: Vec<(u32, u32)> = timing::simulate(
            &[(0, Event::Enter), (600, Event::Leave), (660, Event::Enter)],
            1_200,
            step,
        )
        .into_iter()
        .filter(|(t, _)| *t >= 600)
        .map(|(t, w)| (t - 600, w))
        .collect();

        let mut beats = Vec::new();
        let mut seen = Vec::new();
        let mut windows = Vec::new();
        for (base, seg, series, pairs) in [
            (
                1000u64,
                Seg::Expand,
                &expand,
                vec![(0u32, hover_log::Witness::Enter)],
            ),
            (4000, Seg::Collapse, &collapse, vec![]),
            (
                9000,
                Seg::Sweep,
                &sweep,
                vec![
                    (0, hover_log::Witness::Enter),
                    (80, hover_log::Witness::Leave),
                ],
            ),
            (
                14000,
                Seg::Blip,
                &blip,
                vec![
                    (0, hover_log::Witness::Leave),
                    (60, hover_log::Witness::Enter),
                ],
            ),
        ] {
            beats.extend(beat_lines(base, series));
            seen.extend(seen_lines(base, &pairs));
            let end = base + series.last().map(|(t, _)| *t as u64).unwrap_or(0) + step as u64;
            windows.push(window(seg, base, end));
        }

        let c = compose(&beats, &seen, &windows, None).unwrap();
        let (v, ev) = timing::timing_verdict(&c.text);
        assert!(v.is_pass(), "{v:?}\n{}", ev.join("\n"));
    }

    #[test]
    fn 采样文件头按_dpi_写且不破坏解析() {
        let beats = beat_lines(1000, &[(0, 192), (25, 320)]);
        let c = compose(&beats, &[], &[window(Seg::Expand, 1000, 1600)], Some(96)).unwrap();
        assert!(
            c.text.lines().any(|l| l == "# dpi=96"),
            "头行没写进去：{}",
            c.text
        );
        let parsed = timing::tracks(&c.text).unwrap();
        assert_eq!(parsed[0].samples, vec![(0, 192), (25, 320)]);

        let c = compose(&beats, &[], &[window(Seg::Expand, 1000, 1600)], None).unwrap();
        assert!(
            !c.text.contains("# dpi="),
            "dpi 未知时不许编一个写进去：{}",
            c.text
        );
    }
}
