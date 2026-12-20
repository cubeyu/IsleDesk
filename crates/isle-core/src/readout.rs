//! 顶栏读数的**对账桥**：把画出来的那三个字符串原样落成一行。
//!
//! 为什么需要它：§1 的 A–D ④ 判据是「顶栏三枚读数与系统读数逐项对上」。系统那一侧好办
//! （`GetSystemPowerStatus` / `IAudioEndpointVolume` / `GetAdaptersAddresses`，判据函数
//! `battery_verdict` / `volume_verdict` / `wifi_verdict` 都齐了），难的是**屏上那一侧** ——
//! 现在只能靠 OCR 认那几号字，而顶栏是白字 + 真玻璃背景，认错的概率比认对高。
//!
//! 换法子：让顶栏自己把「我刚画的三个字」写一行到文件里。同一份 `SystemTexts` 既喂
//! `layout_widgets` 也喂这个 sink，所以文件里的值**就是屏上的值**，不是另算一遍。
//! 判定时把这一行和系统读数逐项比，A–D ④ 的「屏上」一侧就不需要 OCR 了。
//!
//! 三条边界：
//!
//! 1. **不设环境变量就一行都不写**（[`log_path`] 返回 `None`）：这是诊断口，不是产品行为，
//!    用户盘上不该凭空多一个文件；
//! 2. **父目录不建**：路径是调用方给的，建目录属于「在用户盘上乱造东西」，失败就失败；
//! 3. **一行四段、键固定**（`t` / `power` / `volume` / `wifi`）：写的人与读的人共用
//!    [`line`] 与 [`parse_line`]，往返有单测钉住；不引 JSON，理由同 IPC payload。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::bar_widgets::SystemTexts;

/// 打开这一路诊断输出的环境变量。值是日志文件的绝对路径。
pub const LOG_ENV: &str = "ISLED_READOUT_LOG";

/// 顶栏右段那三个字符串（电量 / 音量 / Wi-Fi）。含 `—` 占位，代表「读不到」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Readout {
    pub power: String,
    pub volume: String,
    pub wifi: String,
}

impl Readout {
    /// 从「正要画的那一份文本」里取三个。取的就是同一份 `SystemTexts`，不重算。
    pub fn of(texts: &SystemTexts) -> Self {
        Self {
            power: texts.power.clone(),
            volume: texts.volume.clone(),
            wifi: texts.wifi.clone(),
        }
    }

    /// 只给单测用的短构造（正式代码一律走 [`Readout::of`]，不另开一条取值路径）。
    #[cfg(test)]
    pub(crate) fn new_for_test(power: &str, volume: &str, wifi: &str) -> Self {
        Self {
            power: power.into(),
            volume: volume.into(),
            wifi: wifi.into(),
        }
    }

    /// 三项是否都是 `—`（也就是屏上三个读数全空）：真机上出现这个说明三路都没读到，
    /// 判定时要与「读数真的变了」分开写。
    pub fn all_blank(&self) -> bool {
        [&self.power, &self.volume, &self.wifi]
            .iter()
            .all(|v| v.as_str() == BLANK)
    }
}

/// 读不到时的占位（与 `SystemTexts` 的约定一致）。
pub const BLANK: &str = "—";

/// 诊断口路径：环境变量为空 / 未设 → `None`（一行都不写）。
pub fn log_path() -> Option<PathBuf> {
    match std::env::var(LOG_ENV) {
        Ok(v) if !v.trim().is_empty() => Some(PathBuf::from(v.trim())),
        _ => None,
    }
}

/// 拼一行。`ms` 是调用方的单调毫秒（顶栏用 `GetTickCount64`），只用于排序，不比绝对值。
pub fn line(ms: u64, r: &Readout) -> String {
    format!(
        "t={ms} power={} volume={} wifi={}\n",
        r.power, r.volume, r.wifi
    )
}

/// 解一行。四段一个不多一个不少，键必须是那四个、各出现一次，值不许为空也不许含空白。
///
/// 严格是有意的：这行是判定依据，读到半个值就当没有，别把 `power=6` 当成 6%。
pub fn parse_line(s: &str) -> Option<(u64, Readout)> {
    let s = s.trim_end_matches(['\r', '\n']);
    let mut ms: Option<u64> = None;
    let mut r = Readout::default();
    let mut seen = [false; 3];
    let mut count = 0usize;
    for tok in s.split(' ') {
        let (k, v) = tok.split_once('=')?;
        if v.is_empty() || v.chars().any(char::is_whitespace) {
            return None;
        }
        count += 1;
        match k {
            "t" => {
                if ms.is_some() {
                    return None;
                }
                ms = Some(v.parse().ok()?);
            }
            "power" | "volume" | "wifi" => {
                let i = match k {
                    "power" => 0,
                    "volume" => 1,
                    _ => 2,
                };
                if seen[i] {
                    return None;
                }
                seen[i] = true;
                match i {
                    0 => r.power = v.to_string(),
                    1 => r.volume = v.to_string(),
                    _ => r.wifi = v.to_string(),
                }
            }
            _ => return None,
        }
    }
    if count != 4 || !seen.iter().all(|x| *x) {
        return None;
    }
    Some((ms?, r))
}

/// 取**最后一条完整**的行：日志只往后追加，读到最新一条即可；写到一半的尾巴直接丢。
pub fn last(text: &str) -> Option<(u64, Readout)> {
    text.lines().rev().find_map(parse_line)
}

/// 追加一行。父目录不建（见模块注释第 2 条），写失败原样上报，调用方自己决定是否吞掉。
pub fn append(path: &Path, ms: u64, r: &Readout) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(line(ms, r).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Readout {
        Readout {
            power: "61".into(),
            volume: "10".into(),
            wifi: "连".into(),
        }
    }

    #[test]
    fn 一行三读数原样往返() {
        let r = sample();
        let text = line(1234, &r);
        let (ms, back) = parse_line(&text).expect("应能解回来");
        assert_eq!(ms, 1234);
        assert_eq!(back, r);
    }

    #[test]
    fn 占位符也能往返() {
        let r = Readout {
            power: BLANK.into(),
            volume: BLANK.into(),
            wifi: BLANK.into(),
        };
        let (_, back) = parse_line(&line(0, &r)).expect("三枚全空也要认");
        assert_eq!(back, r);
        assert!(back.all_blank());
    }

    #[test]
    fn 键序不固定但必须各出现一次() {
        let ok = parse_line("t=9 wifi=断 volume=45 power=82").expect("乱序也认");
        assert_eq!(ok.1, Readout::new_for_test("82", "45", "断"));
        assert!(parse_line("t=9 power=82 power=82 volume=45 wifi=断").is_none());
        assert!(parse_line("t=9 power=82 volume=45").is_none());
        assert!(parse_line("t=9 power=82 volume=45 wifi=断 extra=1").is_none());
        assert!(parse_line("t=9 power=82 volume=45 wifi=").is_none());
        assert!(parse_line("t=x power=82 volume=45 wifi=断").is_none());
        assert!(parse_line("t=9 Pow=82 volume=45 wifi=断").is_none());
    }

    #[test]
    fn 值里带空白直接拒() {
        assert!(parse_line("t=9 power=8 2 volume=45 wifi=断").is_none());
    }

    #[test]
    fn 末尾半行丢掉取上一条完整的() {
        let text = format!(
            "{}{}t=200 power=6",
            line(100, &sample()),
            line(150, &Readout::new_for_test("60", "10", "连"))
        );
        let (ms, r) = last(&text).expect("应取到 t=150 那条");
        assert_eq!(ms, 150);
        assert_eq!(r.power, "60");
    }

    #[test]
    fn 空文本与全垃圾都判无() {
        assert!(last("").is_none());
        assert!(last("\n\n").is_none());
        assert!(last("hello\nworld\n").is_none());
    }

    #[test]
    fn 回车换行也能读() {
        let (ms, r) = parse_line("t=7 power=82 volume=45 wifi=连\r\n").expect("CRLF 要认");
        assert_eq!(ms, 7);
        assert_eq!(r.wifi, "连");
    }

    #[test]
    fn 追加两次读到最后一条() {
        let dir = std::env::temp_dir().join(format!("isledesk-readout-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        let p = dir.join("readout.log");
        let _ = std::fs::create_dir_all(&dir);
        let first = Readout::new_for_test("82", "45", "连");
        let second = Readout::new_for_test("61", "10", "断");
        append(&p, 10, &first).expect("第一次写");
        append(&p, 20, &second).expect("第二次写");
        let text = std::fs::read_to_string(&p).expect("读回");
        let (ms, r) = last(&text).expect("最后一条");
        assert_eq!(ms, 20);
        assert_eq!(r, second);
        assert_eq!(text.lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 父目录不存在就报错不建目录() {
        let dir =
            std::env::temp_dir().join(format!("isledesk-readout-nodir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("sub").join("readout.log");
        assert!(append(&p, 1, &sample()).is_err());
        assert!(!dir.exists(), "不许替调用方建目录");
    }
}
