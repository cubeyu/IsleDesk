//! 系统侧（GSMTC）读数落盘：把「此刻系统认为在放什么」记成一行，供离线对账。
//!
//! 为什么和 `media_log` 分成两个模块：那是**屏上**那一侧（岛自己说它画了什么），这是
//! **系统**那一侧（GSMTC 说它在放什么）。A–D ① 要的是这两侧在同一时刻对上；只有屏上那份
//! 落盘时，判定必须在真机上跑——因为系统那一半只能现场读。这份行补上的正是这一半：
//! 拍一次快照落一行，判定就能在任意机器上（含 Linux CI）重算一遍。
//!
//! 三条口径与 `media_log` 一致：
//!
//! 1. **行格式固定、严校验**：七段不多不少、七键各一次；多一个键、少一个键、状态词不认识、
//!    时长是 `NaN` —— 整条作废。宁可判「未核实」，不拿猜出来的值当真。
//! 2. **分隔符是制表符**：曲名里带空格是常态，带制表符 / 换行不是 —— 写入前一律压成空格。
//! 3. **空文本写横线**：`title` 位置永远有值（系统可能给空标题，那是事实，写横线）；`artist` /
//!    `album` 缺席写横线，解析回来是 `None`。

use std::io::Write;
use std::path::Path;

use crate::media::{Playback, Track};
use crate::media_log::BLANK;

/// 一次系统侧快照。
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// 拍这一下的时刻（毫秒，与 `media_log` 同一时钟源：`isle_win32::media` 侧传 `now_ms()`）。
    pub taken_ms: u64,
    /// 播放状态
    pub playback: Playback,
    /// 曲目元数据（原样，不预清洗；标题可能是空串）
    pub track: Track,
    /// 位置（秒）
    pub position_s: f64,
    /// 时长（秒）；直播流 / 读不到是 0
    pub duration_s: f64,
}

impl Snapshot {
    /// 拼一个快照。位置 / 时长里的 `NaN` / 无穷 / 负数一律归 0 —— 那些值不是读数，
    /// 让它们进判定只会在比例上炸出一个怪数。
    pub fn new(
        taken_ms: u64,
        playback: Playback,
        track: Track,
        position_s: f64,
        duration_s: f64,
    ) -> Self {
        let fix = |v: f64| if v.is_finite() && v > 0.0 { v } else { 0.0 };
        Self {
            taken_ms,
            playback,
            track,
            position_s: fix(position_s),
            duration_s: fix(duration_s),
        }
    }
}

/// 压掉分隔符与换行（与 `media_log::clean` 同一条理由）。
fn clean(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c == '\t' || c == '\n' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn text_or_blank(value: &str) -> String {
    let c = clean(value);
    if c.is_empty() {
        BLANK.to_string()
    } else {
        c
    }
}

/// 一行文本：`t=<ms>\tstate=<word>\tpos=<秒>\tdur=<秒>\ttitle=<text|—>\tartist=<text|—>\talbum=<text|—>`
pub fn line(s: &Snapshot) -> String {
    let artist = match &s.track.artist {
        Some(a) => text_or_blank(a),
        None => BLANK.to_string(),
    };
    let album = match &s.track.album {
        Some(a) => text_or_blank(a),
        None => BLANK.to_string(),
    };
    format!(
        "t={}\tstate={}\tpos={:.2}\tdur={:.2}\ttitle={}\tartist={}\talbum={}\n",
        s.taken_ms,
        s.playback.word(),
        s.position_s,
        s.duration_s,
        text_or_blank(&s.track.title),
        artist,
        album
    )
}

/// 解析一行。七键各一次、值不许空、位置与时长必须是非负有限数 —— 任一不符返回 `None`。
pub fn parse_line(raw: &str) -> Option<Snapshot> {
    let raw = raw.trim_end_matches('\n');
    if raw.is_empty() {
        return None;
    }
    let mut taken_ms: Option<u64> = None;
    let mut playback: Option<Playback> = None;
    let mut pos: Option<f64> = None;
    let mut dur: Option<f64> = None;
    let mut title: Option<String> = None;
    let mut artist: Option<Option<String>> = None;
    let mut album: Option<Option<String>> = None;

    for field in raw.split('\t') {
        let (key, value) = field.split_once('=')?;
        match key {
            "t" => {
                if taken_ms.is_some() {
                    return None;
                }
                taken_ms = Some(value.parse().ok()?);
            }
            "state" => {
                if playback.is_some() {
                    return None;
                }
                playback = Some(Playback::from_word(value)?);
            }
            "pos" => {
                if pos.is_some() {
                    return None;
                }
                pos = Some(seconds(value)?);
            }
            "dur" => {
                if dur.is_some() {
                    return None;
                }
                dur = Some(seconds(value)?);
            }
            "title" => {
                if title.is_some() || value.is_empty() {
                    return None;
                }
                title = Some(if value == BLANK {
                    String::new()
                } else {
                    value.to_string()
                });
            }
            "artist" => {
                if artist.is_some() {
                    return None;
                }
                artist = Some(optional(value));
            }
            "album" => {
                if album.is_some() {
                    return None;
                }
                album = Some(optional(value));
            }
            _ => return None,
        }
    }

    Some(Snapshot {
        taken_ms: taken_ms?,
        playback: playback?,
        track: Track {
            title: title?,
            artist: artist?,
            album: album?,
        },
        position_s: pos?,
        duration_s: dur?,
    })
}

/// 秒数：非负有限数。`NaN` / `inf` / 负数一律作废（写入侧已经归 0，这里是读入侧的闸）。
fn seconds(value: &str) -> Option<f64> {
    let v: f64 = value.parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

fn optional(value: &str) -> Option<String> {
    if value == BLANK || value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// 整段文件内容里的全部完整行，按文件顺序（坏行、末尾半行一律丢弃）。
pub fn entries(text: &str) -> Vec<Snapshot> {
    text.lines().filter_map(parse_line).collect()
}

/// 整段文件内容里的最后一条完整行。
pub fn last(text: &str) -> Option<Snapshot> {
    entries(text).pop()
}

/// 追加一行（create + append）。父目录不建 —— 路径写错要当场报错，不替它猜。
pub fn append(path: &Path, s: &Snapshot) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line(s).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        Snapshot::new(
            1_700,
            Playback::Playing,
            Track {
                title: "晴天".to_string(),
                artist: Some("周杰伦".to_string()),
                album: None,
            },
            30.0,
            120.0,
        )
    }

    #[test]
    fn 往返一字不差() {
        let s = sample();
        assert_eq!(parse_line(&line(&s)), Some(s));
    }

    #[test]
    fn 空标题写横线_解析回空串() {
        let s = Snapshot::new(
            0,
            Playback::Paused,
            Track {
                title: "  ".to_string(),
                artist: None,
                album: None,
            },
            0.0,
            0.0,
        );
        let l = line(&s);
        assert!(l.contains("title=—"), "{l}");
        assert!(l.contains("artist=—"), "{l}");
        let back = parse_line(&l).expect("应可解");
        assert_eq!(back.track.title, "");
        assert_eq!(back.track.artist, None);
    }

    #[test]
    fn 文本里的制表符被压成空格() {
        let s = Snapshot::new(
            1,
            Playback::Playing,
            Track {
                title: "A\tB\nC".to_string(),
                artist: None,
                album: None,
            },
            1.0,
            2.0,
        );
        let l = line(&s);
        assert!(!l.contains("A\tB"), "{l}");
        assert_eq!(parse_line(&l).unwrap().track.title, "A B C");
    }

    #[test]
    fn 状态词大写整条作废() {
        let text = "t=1\tstate=PLAYING\tpos=0.00\tdur=0.00\ttitle=晴天\tartist=—\talbum=—\n";
        assert_eq!(parse_line(text), None);
    }

    #[test]
    fn 少一段多一段都作废() {
        let whole = line(&sample());
        let fields: Vec<&str> = whole.trim_end().split('\t').collect();
        let short = fields[..6].join("\t");
        assert_eq!(parse_line(&short), None);
        let mut long = fields.clone();
        long.push("extra=1");
        assert_eq!(parse_line(&long.join("\t")), None);
    }

    #[test]
    fn 重复键作废() {
        let text = "t=1\tt=2\tstate=playing\tpos=0.00\tdur=0.00\ttitle=晴天\tartist=—\talbum=—\n";
        assert_eq!(parse_line(text), None);
    }

    #[test]
    fn 位置时长非数或负数作废() {
        let mk = |key: &str, v: &str| {
            let pos = if key == "pos" { v } else { "0.00" };
            let dur = if key == "dur" { v } else { "0.00" };
            format!("t=1\tstate=playing\tpos={pos}\tdur={dur}\ttitle=晴天\tartist=—\talbum=—\n")
        };
        for v in ["abc", "-1.00", "NaN", "inf"] {
            assert_eq!(parse_line(&mk("pos", v)), None, "pos={v}");
            assert_eq!(parse_line(&mk("dur", v)), None, "dur={v}");
        }
    }

    #[test]
    fn 写入侧把坏数归零() {
        let s = Snapshot::new(
            0,
            Playback::Playing,
            Track {
                title: "x".to_string(),
                artist: None,
                album: None,
            },
            f64::NAN,
            -3.0,
        );
        assert_eq!(s.position_s, 0.0);
        assert_eq!(s.duration_s, 0.0);
    }

    #[test]
    fn 末尾半行不算一条() {
        let text = format!("{}{}", line(&sample()), "t=2\tstate=play");
        assert_eq!(entries(&text).len(), 1);
    }

    #[test]
    fn 最后一行是最后一条完整行() {
        let mut text = line(&sample());
        let mut second = sample();
        second.taken_ms = 9_999;
        second.playback = Playback::Paused;
        text.push_str(&line(&second));
        assert_eq!(last(&text).unwrap().taken_ms, 9_999);
    }

    #[test]
    fn 追加到真文件后能读回() {
        let dir = std::env::temp_dir().join(format!(
            "isle-system-media-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let path = dir.join("system.log");
        append(&path, &sample()).expect("第一次写");
        let mut second = sample();
        second.taken_ms = 42;
        append(&path, &second).expect("第二次写");
        let text = std::fs::read_to_string(&path).expect("读回");
        assert_eq!(entries(&text).len(), 2);
        assert_eq!(last(&text).unwrap().taken_ms, 42);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
