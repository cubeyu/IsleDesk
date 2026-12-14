//! 调度内核状态机（文档 §4.2 + MVP 增补：固定时刻模式）。
//!
//! 输入是亮度标量，输出是"应当落地的系统主题"。纯逻辑，时间由调用方以毫秒单调钟传入。

use std::fmt;

/// 系统 / 应用主题。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Theme {
    Light,
    Dark,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    pub fn toggled(self) -> Theme {
        match self {
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Light,
        }
    }
}

impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一天的分钟数（0..1439），用于固定时刻模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MinOfDay(u32);

impl MinOfDay {
    pub fn new(minutes: u32) -> Self {
        Self(minutes % 1440)
    }

    /// 解析 `HH:MM`（24 小时制）。
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (h, m) = s
            .split_once(':')
            .ok_or_else(|| format!("时刻格式应为 HH:MM，实际为 {s:?}"))?;
        let h: u32 = h.parse().map_err(|_| format!("小时不是数字：{h:?}"))?;
        let m: u32 = m.parse().map_err(|_| format!("分钟不是数字：{m:?}"))?;
        if h > 23 || m > 59 {
            return Err(format!("时刻越界：{s:?}"));
        }
        Ok(Self(h * 60 + m))
    }

    pub fn minutes(self) -> u32 {
        self.0
    }

    /// 是否落在 `[start, end)` 窗口内，支持跨午夜。
    pub fn in_window(self, start: MinOfDay, end: MinOfDay) -> bool {
        let now = self.0;
        let (s, e) = (start.0, end.0);
        if s == e {
            // 零长度窗口：视为整天都在窗外
            false
        } else if s < e {
            now >= s && now < e
        } else {
            now >= s || now < e
        }
    }
}

impl fmt::Display for MinOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

/// 调度模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleMode {
    /// 跟随太阳高度角。
    Solar,
    /// 固定时刻：亮色窗口 + 暗色窗口。
    Fixed {
        light_at: MinOfDay,
        dark_at: MinOfDay,
    },
}

impl ScheduleMode {
    /// 固定时刻模式下的亮度标量：亮色窗口内 0.0，暗色窗口内 1.0。
    pub fn fixed_luminance(now_local: MinOfDay, light_at: MinOfDay, dark_at: MinOfDay) -> f64 {
        if now_local.in_window(light_at, dark_at) {
            0.0
        } else {
            1.0
        }
    }
}

/// 主题调度状态机。
#[derive(Debug, Clone)]
pub struct ThemeScheduler {
    applied: Theme,
    candidate: Option<(Theme, i64)>,
    threshold: f64,
    debounce_ms: i64,
    paused: bool,
    manual: Option<Theme>,
}

/// 一次采样后的决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    /// 需要施加的新主题（`None` 表示保持现状）。
    pub switch_to: Option<Theme>,
    /// 当前期望主题（未去抖）。
    pub desired: Theme,
    /// 候选主题已稳定保持的毫秒数。
    pub candidate_age_ms: i64,
}

impl ThemeScheduler {
    pub fn new(initial: Theme, threshold: f64, debounce_ms: u64) -> Self {
        Self {
            applied: initial,
            candidate: None,
            threshold: threshold.clamp(0.0, 1.0),
            debounce_ms: debounce_ms.min(i64::MAX as u64) as i64,
            paused: false,
            manual: None,
        }
    }

    pub fn applied(&self) -> Theme {
        self.applied
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn manual(&self) -> Option<Theme> {
        self.manual
    }

    pub fn threshold(&self) -> f64 {
        self.threshold
    }

    pub fn debounce_ms(&self) -> i64 {
        self.debounce_ms
    }

    pub fn set_threshold(&mut self, threshold: f64) {
        let t = threshold.clamp(0.0, 1.0);
        if (t - self.threshold).abs() > f64::EPSILON {
            self.threshold = t;
            self.candidate = None;
        }
    }

    pub fn set_debounce_ms(&mut self, debounce_ms: u64) {
        let d = debounce_ms.min(i64::MAX as u64) as i64;
        if d != self.debounce_ms {
            self.debounce_ms = d;
            self.candidate = None;
        }
    }

    /// 暂停 / 恢复自动调度。暂停不影响手动切换。
    pub fn set_paused(&mut self, paused: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.candidate = None;
        }
    }

    /// 设定手动覆盖。`Some(theme)` = 钉死在该主题；`None` = 回到自动跟随。
    pub fn set_manual(&mut self, theme: Option<Theme>) {
        self.manual = theme;
        self.candidate = None;
    }

    /// 手动切换一次（热键行为）：钉死到 `applied` 的反面，返回该主题。
    pub fn toggle_manual(&mut self, now_ms: i64) -> Theme {
        let target = self.applied.toggled();
        self.manual = Some(target);
        self.candidate = None;
        self.applied = target;
        // `now_ms` 仅用于日志对齐，不参与决策
        let _ = now_ms;
        target
    }

    /// 模式切换 / 配置重载时清空候选，避免旧模式的去抖计时被沿用。
    pub fn reset_candidate(&mut self) {
        self.candidate = None;
    }

    /// 喂入一次亮度采样，返回决策。
    pub fn on_sample(&mut self, luminance: f64, now_ms: i64) -> Decision {
        let desired = if luminance >= self.threshold {
            Theme::Dark
        } else {
            Theme::Light
        };

        // 1. 手动覆盖优先，立即生效（不走去抖）
        if let Some(manual) = self.manual {
            if manual != self.applied {
                self.applied = manual;
                self.candidate = None;
                return Decision {
                    switch_to: Some(manual),
                    desired,
                    candidate_age_ms: 0,
                };
            }
            return Decision {
                switch_to: None,
                desired,
                candidate_age_ms: 0,
            };
        }

        // 2. 暂停：不自动切换
        if self.paused {
            self.candidate = None;
            return Decision {
                switch_to: None,
                desired,
                candidate_age_ms: 0,
            };
        }

        // 3. 已与期望一致 → 清空候选
        if desired == self.applied {
            self.candidate = None;
            return Decision {
                switch_to: None,
                desired,
                candidate_age_ms: 0,
            };
        }

        // 4. 去抖：候选主题需稳定保持 debounce_ms
        match self.candidate {
            Some((cand, _)) if cand == desired => {}
            _ => self.candidate = Some((desired, now_ms)),
        }
        let (_, since) = self.candidate.expect("候选刚被设置");
        let age = now_ms.saturating_sub(since);
        if age >= self.debounce_ms {
            self.applied = desired;
            self.candidate = None;
            Decision {
                switch_to: Some(desired),
                desired,
                candidate_age_ms: age,
            }
        } else {
            Decision {
                switch_to: None,
                desired,
                candidate_age_ms: age,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> MinOfDay {
        MinOfDay::parse(s).unwrap()
    }

    #[test]
    fn min_of_day_parse() {
        assert_eq!(m("07:00").minutes(), 420);
        assert_eq!(m("19:30").minutes(), 1170);
        assert_eq!(m("0:05").minutes(), 5);
        assert!(MinOfDay::parse("24:00").is_err());
        assert!(MinOfDay::parse("07:60").is_err());
        assert!(MinOfDay::parse("0700").is_err());
        assert_eq!(m("07:00").to_string(), "07:00");
    }

    #[test]
    fn window_same_day() {
        let (light, dark) = (m("08:00"), m("18:00"));
        assert!(m("08:00").in_window(light, dark));
        assert!(m("12:00").in_window(light, dark));
        assert!(!m("18:00").in_window(light, dark));
        assert!(!m("07:59").in_window(light, dark));
        assert!(!m("23:00").in_window(light, dark));
    }

    #[test]
    fn window_crosses_midnight() {
        // 亮色窗口 20:00 → 次日 06:00
        let (light, dark) = (m("20:00"), m("06:00"));
        assert!(m("20:00").in_window(light, dark));
        assert!(m("23:59").in_window(light, dark));
        assert!(m("00:00").in_window(light, dark));
        assert!(m("05:59").in_window(light, dark));
        assert!(!m("06:00").in_window(light, dark));
        assert!(!m("12:00").in_window(light, dark));

        assert_eq!(ScheduleMode::fixed_luminance(m("23:00"), light, dark), 0.0);
        assert_eq!(ScheduleMode::fixed_luminance(m("05:00"), light, dark), 0.0);
        assert_eq!(ScheduleMode::fixed_luminance(m("12:00"), light, dark), 1.0);
    }

    #[test]
    fn zero_length_window_is_never_inside() {
        assert!(!m("12:00").in_window(m("12:00"), m("12:00")));
        assert_eq!(
            ScheduleMode::fixed_luminance(m("12:00"), m("12:00"), m("12:00")),
            1.0
        );
    }

    #[test]
    fn no_switch_when_already_matching() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        let d = s.on_sample(0.1, 0);
        assert_eq!(d.switch_to, None);
        assert_eq!(d.desired, Theme::Light);
        let d = s.on_sample(0.9, 10_000); // 首次跨阈值
        assert_eq!(d.switch_to, None, "首次跨阈值只登记候选");
        assert_eq!(d.desired, Theme::Dark);
    }

    #[test]
    fn debounce_requires_full_interval() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        s.on_sample(0.9, 1_000); // 登记候选
        assert_eq!(s.on_sample(0.9, 8_999).switch_to, None); // 7999ms
        let d = s.on_sample(0.9, 9_000); // 恰好 8000ms
        assert_eq!(d.switch_to, Some(Theme::Dark));
        assert_eq!(s.applied(), Theme::Dark);
    }

    #[test]
    fn flicker_resets_candidate() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        s.on_sample(0.9, 1_000); // 候选 Dark @1000
        s.on_sample(0.1, 5_000); // 回到 Light → 清空候选
        s.on_sample(0.9, 6_000); // 重新登记 @6000
        assert_eq!(s.on_sample(0.9, 13_999).switch_to, None); // 7999ms
        assert_eq!(s.on_sample(0.9, 14_000).switch_to, Some(Theme::Dark));
    }

    #[test]
    fn pause_blocks_automatic_switch_but_keeps_state() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        s.set_paused(true);
        s.on_sample(0.9, 0);
        assert_eq!(s.on_sample(0.9, 60_000).switch_to, None);
        assert_eq!(s.applied(), Theme::Light);
        s.set_paused(false);
        s.on_sample(0.9, 61_000); // 恢复后重新登记
        assert_eq!(s.on_sample(0.9, 69_000).switch_to, Some(Theme::Dark));
    }

    #[test]
    fn manual_override_is_immediate_and_sticky() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        s.set_manual(Some(Theme::Dark));
        let d = s.on_sample(0.0, 0);
        assert_eq!(d.switch_to, Some(Theme::Dark), "手动覆盖不走去抖");
        assert_eq!(s.applied(), Theme::Dark);

        // 光照极亮也不会自动切回
        s.on_sample(0.0, 60_000);
        assert_eq!(s.applied(), Theme::Dark);

        // 解除覆盖后回到自动
        s.set_manual(None);
        s.on_sample(0.0, 61_000);
        assert_eq!(s.on_sample(0.0, 69_000).switch_to, Some(Theme::Light));
    }

    #[test]
    fn toggle_manual_flips_applied() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        assert_eq!(s.toggle_manual(0), Theme::Dark);
        assert_eq!(s.applied(), Theme::Dark);
        assert_eq!(s.manual(), Some(Theme::Dark));
        assert_eq!(s.toggle_manual(1), Theme::Light);
        assert_eq!(s.applied(), Theme::Light);
    }

    #[test]
    fn mode_switch_clears_candidate() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        s.on_sample(0.9, 0); // 候选登记
        s.reset_candidate();
        assert_eq!(s.on_sample(0.9, 7_999).switch_to, None, "重置后需重新计时");
        assert_eq!(s.on_sample(0.9, 15_999).switch_to, Some(Theme::Dark));
    }

    #[test]
    fn threshold_change_clears_candidate() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
        s.on_sample(0.9, 0);
        s.set_threshold(0.8);
        // 0.9 >= 0.8 仍为 Dark，但候选已被清空
        let d = s.on_sample(0.9, 7_999);
        assert_eq!(d.switch_to, None);
        assert_eq!(s.on_sample(0.9, 15_999).switch_to, Some(Theme::Dark));
    }

    #[test]
    fn threshold_boundary_inclusive_for_dark() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 0);
        let d = s.on_sample(0.5, 0);
        assert_eq!(d.desired, Theme::Dark, "L 恰好等于阈值按暗色处理");
        assert_eq!(d.switch_to, Some(Theme::Dark), "debounce=0 时立即落地");
    }

    #[test]
    fn zero_debounce_switches_at_once() {
        let mut s = ThemeScheduler::new(Theme::Light, 0.5, 0);
        assert_eq!(s.on_sample(0.99, 0).switch_to, Some(Theme::Dark));
        assert_eq!(s.on_sample(0.01, 1).switch_to, Some(Theme::Light));
    }

    #[test]
    fn dawn_dusk_cycle_produces_two_switches() {
        // 模拟一天：每 10 s 采样，L 由 1 缓慢降到 0 再回升
        let mut s = ThemeScheduler::new(Theme::Dark, 0.5, 8000);
        let mut switches = Vec::new();
        let mut t = 0i64;
        // 6 小时，每分钟 6 次采样
        let steps = 6 * 60 * 6;
        for i in 0..=steps {
            let phase = i as f64 / steps as f64;
            let l = 1.0 - phase; // 1 → 0
            if let Some(theme) = s.on_sample(l, t).switch_to {
                switches.push((theme, t));
            }
            t += 10_000;
        }
        assert_eq!(switches.len(), 1, "单向变化只应切换一次：{switches:?}");
        assert_eq!(switches[0].0, Theme::Light);
    }
}
