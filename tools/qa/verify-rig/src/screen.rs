//! 屏矩形从哪来 —— **自动取屏**（只有 Windows 能取到）+ 一句「取不到为什么」。
//!
//! 为什么要有它：第一百一十一、一百一十二批把「停车点落在屏内」接进了 `script` 与 `drill`，
//! 但两处的屏矩形都得人手写 `--screen x,y,w,h`。人会忘 —— 忘了就退回「只按非负校验」，
//! 贴屏右缘的岛立刻在坐标里「划出去」，而真机上光标被夹回最后一列、那一列还压在岛上。
//! 所以缺省时自己去问系统，问不到就把原因写进报表，而不是静默按「没有这道校验」走。
//!
//! 口径：
//!
//! - **取的是虚拟桌面外接矩形**（`SM_XVIRTUALSCREEN/Y/CX/CY`），不是主屏。光标能在整个虚拟
//!   桌面上跑；岛在副屏上时，主屏那 2560 宽会把它整块判成「出屏」。外接矩形至少不会漏。
//! - **外接矩形不等于「光标能到的每个点」**。显示器排列有空洞（上下错位、中间留缝）时，
//!   落在空洞里的停车点会被 Windows 夹到最近的屏上，本检查分不出来 —— 这是已知的
//!   **未核实**边界，不是「校验过」。
//! - **取不到就是取不到**。非 Windows 目标、没有桌面会话（`SM_CX/CYVIRTUALSCREEN` ≤ 0）
//!   都返回 `None`，`why` 里写清是哪一种；上层（`drill` 的报表行、`script` 的提示）必须把
//!   这句话带出去，不许假装校验过。
//! - 本模块只读全局度量，不发消息、不抓屏、不碰任何窗口 —— 不违反「没有隔离桌面就不碰桌面」。

use crate::cursor::Rect;

/// 自动取屏的结果。`rect` 为 `None` 时 `why` 一定非空：调用方要拿它解释「为什么这套坐标
/// 只按非负校验」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probed {
    pub rect: Option<Rect>,
    /// 取到时的来源说明，取不到时的原因。两种情况都必须能直接读，所以不写成 `Option<String>`。
    pub why: &'static str,
}

impl Probed {
    /// 造一个结果。给测试与非 Windows 的兜底用。
    pub fn new(rect: Option<Rect>, why: &'static str) -> Self {
        Self { rect, why }
    }
}

/// 这一次的屏矩形是怎么来的。
///
/// 三种来源必须分得开：命令行显式给的、自动取到的、根本没取到的。报表里要写清是哪一种 ——
/// 「已按屏校验」与「自动取了个屏再校验」在真机上出事时的追责路径不一样。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// 命令行显式给了 `--screen`。
    Given(Rect),
    /// 没给，自动取屏的结果（可能取不到，`Probed::rect` 为空）。
    Auto(Probed),
}

impl Pick {
    /// 这一趟到底有没有屏矩形可用来校验。
    pub fn rect(&self) -> Option<Rect> {
        match self {
            Pick::Given(r) => Some(*r),
            Pick::Auto(p) => p.rect,
        }
    }

    /// 这句写给报表 / stdout：屏从哪来，或者为什么没有。
    pub fn note(&self) -> String {
        match self {
            Pick::Given(r) => format!("屏 {}：命令行给的", rect_text(*r)),
            Pick::Auto(p) => match p.rect {
                Some(r) => format!("屏 {}：自动取到（{}）", rect_text(r), p.why),
                None => format!("没取到屏矩形（{}）", p.why),
            },
        }
    }
}

fn rect_text(r: Rect) -> String {
    format!("{},{},{},{}", r.x, r.y, r.w, r.h)
}

/// `screen` 子命令要打的那几行。
///
/// 存在的理由：自动取屏现在是在 `script` / `drill` 里**默不作声**生效的，真机上它到底取到多大、
/// 是不是把副屏算进来了，只有跑完一整条生成流程才从那两行里间接看到。这一段把它单独拎出来，
/// 真机第一眼就能核。纯函数（吃一个 `Probed`）—— Linux 上也能拿合成值验格式。
///
/// 三行固定结构：第一行取到没取到，第二行「来源」或「原因」，第三行这块屏的口径与边界。
/// 取到与取不到**不许共用一套措辞**，否则报表读者分不清是「校验过」还是「没校验」。
pub fn report(p: &Probed) -> Vec<String> {
    let mut lines = Vec::with_capacity(3);
    match p.rect {
        Some(r) => lines.push(format!("屏 {}", rect_text(r))),
        None => lines.push("没取到屏矩形".to_string()),
    }
    match p.rect {
        Some(_) => lines.push(format!("来源：{}", p.why)),
        None => lines.push(format!("原因：{}", p.why)),
    }
    lines.push(match p.rect {
        Some(_) => "口径：虚拟桌面外接矩形，不是主屏；显示器排列有空洞时，落在空洞里的停车点会被 \
                    Windows 夹到最近的屏上，这一层分不出来（未核实）"
            .to_string(),
        None => "影响：`script` / `drill` 会退回只按非负校验；要校验就手给 `--screen`".to_string(),
    });
    lines
}

/// 问系统要虚拟桌面的外接矩形。
///
/// Windows 上走 `GetSystemMetrics`；其他平台直接返回「非 Windows 目标」。**不猜**：Linux 上
/// 目前没有能代表「真机光标活动范围」的东西，编一个 1920×1080 只会让校验看起来过了。
#[cfg(windows)]
pub fn probe() -> Probed {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    // SAFETY: `GetSystemMetrics` 只读进程内的全局度量，没有指针参数、没有回调、没有会留下
    // 状态的东西；四个常量都是本模块引的 `SM_*VIRTUALSCREEN`。
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if w <= 0 || h <= 0 {
        return Probed::new(
            None,
            "GetSystemMetrics 报虚拟桌面宽高 ≤ 0（多半是没有交互式桌面会话）",
        );
    }
    match Rect::new(x, y, w, h) {
        Ok(rect) => Probed::new(Some(rect), "虚拟桌面外接矩形（GetSystemMetrics）"),
        Err(_) => Probed::new(None, "虚拟桌面的宽高解不出矩形"),
    }
}

#[cfg(not(windows))]
pub fn probe() -> Probed {
    Probed::new(
        None,
        "非 Windows 目标：取不到屏矩形，要校验就手给 `--screen`",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 取不到时原因不能为空() {
        let p = probe();
        if p.rect.is_none() {
            assert!(!p.why.is_empty(), "取不到屏就必须说得出为什么");
        }
        // Windows 上这条会取到真值，Linux 上取不到 —— 两种情况都只要求「说得出话」。
        if let Some(r) = p.rect {
            assert!(r.w > 0 && r.h > 0);
            assert!(!p.why.is_empty(), "取到了也要写清来源");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn 非_windows_上不假装取到屏() {
        let p = probe();
        assert_eq!(p.rect, None, "Linux 上没有可信的屏矩形，不许编");
        assert!(
            p.why.contains("非 Windows"),
            "原因得点明是哪一种：{}",
            p.why
        );
    }

    #[test]
    fn pick_的两种来源分得开() {
        let given = Pick::Given(Rect::new(0, 0, 2_560, 1_440).expect("屏"));
        assert_eq!(
            given.rect(),
            Some(Rect::new(0, 0, 2_560, 1_440).expect("屏"))
        );
        assert!(given.note().contains("命令行给的"));

        let auto = Pick::Auto(Probed::new(
            Some(Rect::new(0, 0, 800, 600).expect("屏")),
            "测试来源",
        ));
        assert_eq!(auto.rect(), Some(Rect::new(0, 0, 800, 600).expect("屏")));
        assert!(auto.note().contains("自动取到"));
        assert!(
            auto.note().contains("测试来源"),
            "来源要带出来：{}",
            auto.note()
        );

        let missing = Pick::Auto(Probed::new(None, "测试取不到"));
        assert_eq!(missing.rect(), None);
        assert!(missing.note().contains("没取到屏矩形"));
        assert!(missing.note().contains("测试取不到"));
    }

    #[test]
    fn report_取到时点明来源与空洞边界() {
        let lines = report(&Probed::new(
            Some(Rect::new(-1_920, 0, 4_480, 1_440).expect("屏")),
            "虚拟桌面外接矩形（GetSystemMetrics）",
        ));
        assert_eq!(lines.len(), 3, "三行固定结构：{lines:?}");
        assert!(
            lines[0].contains("-1920,0,4480,1440"),
            "第一行要带矩形：{lines:?}"
        );
        assert!(
            lines[1].starts_with("来源：") && lines[1].contains("GetSystemMetrics"),
            "取到了就写来源：{lines:?}"
        );
        assert!(
            lines[2].contains("外接矩形") && lines[2].contains("未核实"),
            "第三行要点空洞那条边界：{lines:?}"
        );
        assert!(
            !lines[1].starts_with("原因："),
            "取到了不许写成原因：{lines:?}"
        );
    }

    #[test]
    fn report_取不到时给的是原因和退路() {
        let lines = report(&Probed::new(None, "非 Windows 目标：取不到屏矩形"));
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "没取到屏矩形");
        assert!(
            lines[1].starts_with("原因：") && lines[1].contains("非 Windows"),
            "取不到要写原因：{lines:?}"
        );
        assert!(
            lines[2].contains("--screen") && lines[2].contains("非负校验"),
            "第三行要给退路：{lines:?}"
        );
        assert!(
            !lines.join(" ").contains("来源："),
            "取不到不许写成来源：{lines:?}"
        );
    }
}
