//! 全局热键字符串 ↔ Win32 语义的纯逻辑解析（不碰 `RegisterHotKey`）。
//!
//! 支持形如 `Ctrl+Alt+L`、`Ctrl+Shift+F5`、`Win+Alt+3` 的写法。
//! 顺序无关，大小写不敏感。

use std::fmt;

/// 主键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyKey {
    /// 字母 A–Z
    Alpha(char),
    /// 数字 0–9（主键盘区）
    Digit(u8),
    /// 功能键 F1–F24
    Function(u8),
    /// 空格
    Space,
}

impl HotkeyKey {
    /// Win32 虚拟键码。
    pub fn vk(self) -> u32 {
        match self {
            HotkeyKey::Alpha(c) => c.to_ascii_uppercase() as u32,
            HotkeyKey::Digit(d) => 0x30 + d as u32,
            HotkeyKey::Function(n) => 0x70 + (n as u32 - 1),
            HotkeyKey::Space => 0x20,
        }
    }
}

impl fmt::Display for HotkeyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyKey::Alpha(c) => write!(f, "{}", c.to_ascii_uppercase()),
            HotkeyKey::Digit(d) => write!(f, "{d}"),
            HotkeyKey::Function(n) => write!(f, "F{n}"),
            HotkeyKey::Space => f.write_str("Space"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    NoModifier,
    UnknownModifier(String),
    DuplicateModifier(String),
    MissingKey,
    MultipleKeys,
    UnknownKey(String),
    Reserved(String),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::Empty => f.write_str("热键为空"),
            HotkeyError::NoModifier => f.write_str("热键至少需要一个修饰键（Ctrl/Alt/Shift/Win）"),
            HotkeyError::UnknownModifier(m) => write!(f, "未知修饰键：{m}"),
            HotkeyError::DuplicateModifier(m) => write!(f, "修饰键重复：{m}"),
            HotkeyError::MissingKey => f.write_str("缺少主键"),
            HotkeyError::MultipleKeys => f.write_str("只能有一个主键"),
            HotkeyError::UnknownKey(k) => {
                write!(f, "不支持的主键：{k}（可用 A–Z、0–9、F1–F24、Space）")
            }
            HotkeyError::Reserved(k) => write!(f, "与系统热键冲突：{k}"),
        }
    }
}

/// 一条全局热键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: HotkeyKey,
}

impl HotkeySpec {
    /// 解析 `Ctrl+Alt+L` 这类写法。
    pub fn parse(input: &str) -> Result<Self, HotkeyError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(HotkeyError::Empty);
        }

        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut win = false;
        let mut key: Option<HotkeyKey> = None;

        for raw in trimmed.split('+').map(str::trim) {
            if raw.is_empty() {
                continue;
            }
            let lower = raw.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => {
                    if ctrl {
                        return Err(HotkeyError::DuplicateModifier("Ctrl".into()));
                    }
                    ctrl = true;
                }
                "alt" => {
                    if alt {
                        return Err(HotkeyError::DuplicateModifier("Alt".into()));
                    }
                    alt = true;
                }
                "shift" => {
                    if shift {
                        return Err(HotkeyError::DuplicateModifier("Shift".into()));
                    }
                    shift = true;
                }
                "win" | "super" | "meta" => {
                    if win {
                        return Err(HotkeyError::DuplicateModifier("Win".into()));
                    }
                    win = true;
                }
                _ => {
                    // 修饰键的位置上出现了不认识的词，且该词长得像修饰键
                    if matches!(
                        lower.as_str(),
                        "cmd" | "command" | "option" | "fn" | "hyper"
                    ) {
                        return Err(HotkeyError::UnknownModifier(raw.to_string()));
                    }
                    if key.is_some() {
                        return Err(HotkeyError::MultipleKeys);
                    }
                    key = Some(parse_key(raw)?);
                }
            }
        }

        let key = key.ok_or(HotkeyError::MissingKey)?;
        if !(ctrl || alt || shift || win) {
            return Err(HotkeyError::NoModifier);
        }

        let spec = Self {
            ctrl,
            alt,
            shift,
            win,
            key,
        };
        if let Some(reason) = spec.reserved_reason() {
            return Err(HotkeyError::Reserved(reason));
        }
        Ok(spec)
    }

    /// `RegisterHotKey` 用的修饰键位掩码（MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4, MOD_WIN=8）。
    pub fn modifiers(&self) -> u32 {
        let mut m = 0;
        if self.alt {
            m |= 0x0001;
        }
        if self.ctrl {
            m |= 0x0002;
        }
        if self.shift {
            m |= 0x0004;
        }
        if self.win {
            m |= 0x0008;
        }
        m
    }

    pub fn vk(&self) -> u32 {
        self.key.vk()
    }

    /// 是否命中必须拒绝的系统组合。
    pub fn reserved_reason(&self) -> Option<String> {
        // Win 组合大量被系统占用，保守拒绝；Alt+Tab 之类由系统直接吃掉
        if self.win {
            return Some(format!("Win+{} 通常由系统占用", self.key));
        }
        match self.key {
            HotkeyKey::Alpha('L') if self.alt && !self.ctrl && !self.shift => None,
            HotkeyKey::Space if self.alt && !self.ctrl => Some("Alt+Space 是系统窗口菜单".into()),
            HotkeyKey::Function(4) if self.alt => Some("Alt+F4 是关闭窗口".into()),
            HotkeyKey::Alpha(_) if !self.ctrl && self.alt && self.shift => None,
            _ => None,
        }
    }

    /// 稳定写法，便于回写配置与日志。
    pub fn canonical(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.win {
            parts.push("Win".into());
        }
        parts.push(self.key.to_string());
        parts.join("+")
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical())
    }
}

fn parse_key(raw: &str) -> Result<HotkeyKey, HotkeyError> {
    let t = raw.trim();
    if t.eq_ignore_ascii_case("space") {
        return Ok(HotkeyKey::Space);
    }
    if t.len() == 1 {
        let c = t.chars().next().unwrap();
        if c.is_ascii_alphabetic() {
            return Ok(HotkeyKey::Alpha(c.to_ascii_uppercase()));
        }
        if c.is_ascii_digit() {
            return Ok(HotkeyKey::Digit(c as u8 - b'0'));
        }
    }
    if (t.starts_with('f') || t.starts_with('F')) && t.len() <= 3 {
        if let Ok(n) = t[1..].parse::<u8>() {
            if (1..=24).contains(&n) {
                return Ok(HotkeyKey::Function(n));
            }
        }
    }
    Err(HotkeyError::UnknownKey(raw.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default() {
        let spec = HotkeySpec::parse("Ctrl+Alt+L").unwrap();
        assert!(spec.ctrl && spec.alt && !spec.shift && !spec.win);
        assert_eq!(spec.vk(), 0x4C);
        assert_eq!(spec.modifiers(), 0x0003);
        assert_eq!(spec.canonical(), "Ctrl+Alt+L");
    }

    #[test]
    fn order_and_case_insensitive() {
        let a = HotkeySpec::parse("ctrl+alt+l").unwrap();
        let b = HotkeySpec::parse("Alt+Ctrl+L").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn digits_and_function_keys() {
        assert_eq!(HotkeySpec::parse("Ctrl+Shift+5").unwrap().vk(), 0x35);
        assert_eq!(HotkeySpec::parse("Ctrl+F12").unwrap().vk(), 0x7B);
        assert_eq!(HotkeySpec::parse("Ctrl+F24").unwrap().vk(), 0x87);
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(HotkeySpec::parse(""), Err(HotkeyError::Empty));
        assert_eq!(HotkeySpec::parse("   "), Err(HotkeyError::Empty));
        assert_eq!(HotkeySpec::parse("L"), Err(HotkeyError::NoModifier));
        assert_eq!(HotkeySpec::parse("Ctrl+"), Err(HotkeyError::MissingKey));
        assert_eq!(
            HotkeySpec::parse("Ctrl+L+M"),
            Err(HotkeyError::MultipleKeys)
        );
        assert_eq!(
            HotkeySpec::parse("Ctrl+Alt+Ctrl+L"),
            Err(HotkeyError::DuplicateModifier("Ctrl".into()))
        );
        assert!(matches!(
            HotkeySpec::parse("Ctrl+Alt+F25"),
            Err(HotkeyError::UnknownKey(_))
        ));
        assert!(matches!(
            HotkeySpec::parse("Ctrl+Alt+OEM3"),
            Err(HotkeyError::UnknownKey(_))
        ));
    }

    #[test]
    fn rejects_system_combinations() {
        assert!(matches!(
            HotkeySpec::parse("Win+L"),
            Err(HotkeyError::Reserved(_))
        ));
        assert!(matches!(
            HotkeySpec::parse("Alt+Space"),
            Err(HotkeyError::Reserved(_))
        ));
        assert!(matches!(
            HotkeySpec::parse("Alt+F4"),
            Err(HotkeyError::Reserved(_))
        ));
    }

    #[test]
    fn space_and_alt_combo_allowed() {
        let spec = HotkeySpec::parse("Ctrl+Alt+Space").unwrap();
        assert_eq!(spec.vk(), 0x20);
        assert_eq!(spec.modifiers(), 0x0003);
    }

    #[test]
    fn canonical_roundtrip() {
        for s in ["Ctrl+Alt+L", "Ctrl+Shift+F5", "Ctrl+Alt+9"] {
            let spec = HotkeySpec::parse(s).unwrap();
            assert_eq!(HotkeySpec::parse(&spec.canonical()).unwrap(), spec);
        }
    }
}
