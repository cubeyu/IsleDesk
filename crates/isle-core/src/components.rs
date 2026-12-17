//! 表面插件化开关（ADR-013 D2–D5 的纯逻辑半边）。
//!
//! 文件位置：`%APPDATA%\IsleDesk\components.toml`（见 [`crate::paths`]）。
//!
//! 语义（与 ADR-013 一致，逐条有单测锁死）：
//!
//! 1. 五个表面 `bar / dock / island / stage / widgets` 各一个 `enabled` 键；
//! 2. **缺文件** → 全开；**缺某个键** → 该项视为 `true`；
//! 3. **解析失败** → 返回 [`LoadOutcome::Invalid`]，由调用方**保留上一次有效值**，
//!    不崩、不退出（这一条是硬要求：改坏一个配置文件不该让桌面消失）；
//! 4. 未知键一律忽略（向前兼容：新版本加的键旧版本读到不该炸）；
//! 5. **本结构里没有任何自启 / 注册表开关**，这是红线，靠
//!    [`tests::没有任何自启字段`] 与序列化往返断言挡着。
//!
//! 这里只有"配置怎么读、变了哪些"这两件事。**停用后怎么重排不在这里**——
//! 那要拿真屏几何和 M5 实测基线说话，纯逻辑层不拍这个板。

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 五个可独立启停的表面。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Surface {
    Bar,
    Dock,
    Island,
    Stage,
    Widgets,
}

impl Surface {
    /// 固定顺序，用于日志与 diff 输出的稳定性。
    pub const ALL: [Surface; 5] = [
        Surface::Bar,
        Surface::Dock,
        Surface::Island,
        Surface::Stage,
        Surface::Widgets,
    ];

    /// 配置文件里的块名，同时也是日志里用的名字。
    pub const fn as_str(self) -> &'static str {
        match self {
            Surface::Bar => "bar",
            Surface::Dock => "dock",
            Surface::Island => "island",
            Surface::Stage => "stage",
            Surface::Widgets => "widgets",
        }
    }

    /// 该表面在当前代码里是否真有实现。
    ///
    /// `widgets` 只有开关、没有实现：启动时允许它 `enabled = true`，
    /// 但调用方要按这里返回 `false` 打一行"未实现"，**不许为了凑五块造一个假表面**。
    pub const fn implemented(self) -> bool {
        !matches!(self, Surface::Widgets)
    }
}

impl std::fmt::Display for Surface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 单个表面块的开关。写成 `[bar] enabled = true` 这种形态。
///
/// `enabled` 缺省为 `true`：老配置文件里没有这一项时，表面照常出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceToggle {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl Default for SurfaceToggle {
    fn default() -> Self {
        // 注意：这里不能用 `#[derive(Default)]`——那会给出 `false`，
        // 与"缺键视为启用"的语义正好相反，是一个会静默关掉所有表面的坑。
        Self { enabled: true }
    }
}

fn default_enabled() -> bool {
    true
}

/// 五个表面开关的集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Components {
    #[serde(default)]
    pub bar: SurfaceToggle,
    #[serde(default)]
    pub dock: SurfaceToggle,
    #[serde(default)]
    pub island: SurfaceToggle,
    #[serde(default)]
    pub stage: SurfaceToggle,
    #[serde(default)]
    pub widgets: SurfaceToggle,
}

impl Default for Components {
    fn default() -> Self {
        Self::all_enabled()
    }
}

impl Components {
    /// 全开。缺文件时的取值。
    pub const fn all_enabled() -> Self {
        let on = SurfaceToggle { enabled: true };
        Self {
            bar: on,
            dock: on,
            island: on,
            stage: on,
            widgets: on,
        }
    }

    /// 查一个表面是否启用。
    pub const fn enabled(&self, surface: Surface) -> bool {
        match surface {
            Surface::Bar => self.bar.enabled,
            Surface::Dock => self.dock.enabled,
            Surface::Island => self.island.enabled,
            Surface::Stage => self.stage.enabled,
            Surface::Widgets => self.widgets.enabled,
        }
    }

    /// 启用且真有实现的表面。`widgets` 永远不进这个集合。
    pub fn active(&self) -> Vec<Surface> {
        Surface::ALL
            .into_iter()
            .filter(|s| s.implemented() && self.enabled(*s))
            .collect()
    }

    /// 解析一段 TOML。空文本等价于"什么都没配"，得到全开。
    pub fn parse(text: &str) -> Result<Self, ComponentsError> {
        toml::from_str(text).map_err(|e| ComponentsError::Parse(e.to_string()))
    }
}

/// 读取结果。三态是为了让调用方能区分"没配"和"配坏了"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    /// 读到了合法配置。
    Loaded(Components),
    /// 文件不存在或读不了：按全开处理。这不是错误，是首次运行的正常路径。
    Missing,
    /// 文件存在但解析失败：**调用方必须保留上一次有效值**，并把原因记日志。
    Invalid(ComponentsError),
}

/// 从磁盘读 `components.toml`。
pub fn load(path: &Path) -> LoadOutcome {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LoadOutcome::Missing,
        // 权限、占用之类：当作"没有可用配置"处理，别让桌面起不来。
        Err(e) => {
            return LoadOutcome::Invalid(ComponentsError::Io(e.to_string()));
        }
    };
    match Components::parse(&text) {
        Ok(c) => LoadOutcome::Loaded(c),
        Err(e) => LoadOutcome::Invalid(e),
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ComponentsError {
    #[error("读取 components.toml 失败：{0}")]
    Io(String),
    #[error("解析 components.toml 失败：{0}")]
    Parse(String),
}

/// 两次配置之间的差异：只重建真正变了的表面。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub turned_on: Vec<Surface>,
    pub turned_off: Vec<Surface>,
}

impl Changes {
    /// 比较新旧配置，按 [`Surface::ALL`] 的固定顺序列出变化。
    pub fn between(old: &Components, new: &Components) -> Self {
        let mut turned_on = Vec::new();
        let mut turned_off = Vec::new();
        for surface in Surface::ALL {
            match (old.enabled(surface), new.enabled(surface)) {
                (false, true) => turned_on.push(surface),
                (true, false) => turned_off.push(surface),
                _ => {}
            }
        }
        Self {
            turned_on,
            turned_off,
        }
    }

    /// 没有任何变化——热重建路径应当直接跳过，不重画、不重建窗口。
    pub fn is_empty(&self) -> bool {
        self.turned_on.is_empty() && self.turned_off.is_empty()
    }

    /// 受影响的表面，按固定顺序，用于只重建这几个。
    pub fn touched(&self) -> Vec<Surface> {
        let mut all: Vec<Surface> = self
            .turned_off
            .iter()
            .chain(self.turned_on.iter())
            .copied()
            .collect();
        all.sort();
        all.dedup();
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空文件 / 空字符串 = 什么都没配 = 全开。
    #[test]
    fn 空配置全开() {
        let c = Components::parse("").expect("空文本应当可解析");
        for s in Surface::ALL {
            assert!(c.enabled(s), "{} 应当默认启用", s);
        }
        assert_eq!(c, Components::all_enabled());
    }

    /// 只写一块时，其余块不受影响。
    #[test]
    fn 缺键视为启用() {
        let c = Components::parse("[island]\nenabled = false\n").unwrap();
        assert!(!c.enabled(Surface::Island));
        assert!(c.enabled(Surface::Bar));
        assert!(c.enabled(Surface::Dock));
        assert!(c.enabled(Surface::Stage));
        assert!(c.enabled(Surface::Widgets));
    }

    /// 写了块但没写 enabled 键，也算启用。
    #[test]
    fn 空块也算启用() {
        let c = Components::parse("[dock]\n").unwrap();
        assert!(c.enabled(Surface::Dock), "空块不该把表面关掉");
    }

    /// 显式关闭要真的关。
    #[test]
    fn 显式关闭生效() {
        let c = Components::parse(
            "[bar]\nenabled = true\n[dock]\nenabled = false\n[island]\nenabled = false\n\
             [stage]\nenabled = true\n[widgets]\nenabled = false\n",
        )
        .unwrap();
        assert!(c.enabled(Surface::Bar));
        assert!(!c.enabled(Surface::Dock));
        assert!(!c.enabled(Surface::Island));
        assert!(c.enabled(Surface::Stage));
        assert!(!c.enabled(Surface::Widgets));
    }

    /// 语法错误必须返回错误，而不是 panic、也不是静默全开。
    #[test]
    fn 语法错误返回错误不崩() {
        let err = Components::parse("[island\nenabled = false").unwrap_err();
        assert!(
            matches!(err, ComponentsError::Parse(_)),
            "应当是 Parse 错误"
        );
    }

    /// 未知键忽略：新版本加的键不该让旧版本炸。
    #[test]
    fn 未知键被忽略() {
        let c =
            Components::parse("[island]\nenabled = false\nexperimental = 1\n[nonsense]\nx = 2\n")
                .unwrap();
        assert!(!c.enabled(Surface::Island));
        assert!(c.enabled(Surface::Bar));
    }

    /// 红线：本结构里不存在任何自启 / 注册表开关。
    /// 用户写进来也不会被识别成字段，序列化回去也不会带上。
    #[test]
    fn 没有任何自启字段() {
        let c = Components::parse(
            "[app]\nautostart = true\n[bar]\nautostart = true\nrun_at_login = true\n",
        )
        .unwrap();
        // 解析成功、但配置里没有任何"自启"能力
        let dumped = toml::to_string(&c).expect("序列化");
        assert!(
            !dumped.contains("autostart") && !dumped.contains("run_at_login"),
            "components 不允许出现自启字段：{dumped}"
        );
        // 结构层面：只有五个表面块
        assert_eq!(dumped.matches("enabled").count(), 5, "{dumped}");
    }

    /// widgets 只有开关、没有实现。
    #[test]
    fn widgets_未实现() {
        assert!(!Surface::Widgets.implemented());
        for s in [Surface::Bar, Surface::Dock, Surface::Island, Surface::Stage] {
            assert!(s.implemented(), "{s} 应当有实现");
        }
        let c = Components::all_enabled();
        let active = c.active();
        assert_eq!(active.len(), 4, "active 不应包含 widgets");
        assert!(!active.contains(&Surface::Widgets));
    }

    /// diff：只关一个岛。
    #[test]
    fn 差异只列出变了的表面() {
        let old = Components::all_enabled();
        let mut new = old;
        new.island.enabled = false;
        let ch = Changes::between(&old, &new);
        assert_eq!(ch.turned_off, vec![Surface::Island]);
        assert!(ch.turned_on.is_empty());
        assert!(!ch.is_empty());
        assert_eq!(ch.touched(), vec![Surface::Island]);
    }

    /// diff：开关互换时两边都要列，且 touched 去重。
    #[test]
    fn 差异同时含开关两个方向() {
        let old = Components::parse("[bar]\nenabled = true\n[stage]\nenabled = false\n").unwrap();
        let new = Components::parse("[bar]\nenabled = false\n[stage]\nenabled = true\n").unwrap();
        let ch = Changes::between(&old, &new);
        assert_eq!(ch.turned_off, vec![Surface::Bar]);
        assert_eq!(ch.turned_on, vec![Surface::Stage]);
        assert_eq!(ch.touched(), vec![Surface::Bar, Surface::Stage]);
    }

    /// 没变就不要重建。
    #[test]
    fn 相同配置无差异() {
        let a = Components::parse("[dock]\nenabled = false\n").unwrap();
        let b = Components::parse("[dock]\nenabled = false\n[bar]\nenabled = true\n").unwrap();
        assert!(Changes::between(&a, &b).is_empty());
        assert!(Changes::between(&a, &a).is_empty());
    }

    /// 文件不存在 → Missing（首次运行的正常路径，不是错误）。
    #[test]
    fn 缺文件按缺失处理() {
        let dir = std::env::temp_dir().join("isledesk-components-test-missing");
        let path = dir.join("components.toml");
        let _ = std::fs::remove_file(&path);
        assert_eq!(load(&path), LoadOutcome::Missing);
    }

    /// 文件存在但写坏了 → Invalid，调用方据此保留旧值。
    #[test]
    fn 坏文件返回无效而不是默认值() {
        let dir = std::env::temp_dir().join("isledesk-components-test-invalid");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("components.toml");
        std::fs::write(&path, "[island\nenabled = ").unwrap();
        match load(&path) {
            LoadOutcome::Invalid(ComponentsError::Parse(msg)) => {
                assert!(!msg.is_empty(), "错误信息不该为空");
            }
            other => panic!("坏文件应当是 Invalid(Parse)，实际 {:?}", other),
        }
    }

    /// 正常文件读得回来。
    #[test]
    fn 正常文件被读回() {
        let dir = std::env::temp_dir().join("isledesk-components-test-ok");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("components.toml");
        std::fs::write(&path, "[stage]\nenabled = false\n").unwrap();
        match load(&path) {
            LoadOutcome::Loaded(c) => {
                assert!(!c.enabled(Surface::Stage));
                assert!(c.enabled(Surface::Bar));
            }
            other => panic!("应当读到有效配置，实际 {:?}", other),
        }
    }

    /// 序列化往返不丢东西（辅助诊断命令用）。
    #[test]
    fn 序列化往返() {
        let c = Components::parse("[island]\nenabled = false\n").unwrap();
        let text = toml::to_string(&c).unwrap();
        let back = Components::parse(&text).unwrap();
        assert_eq!(c, back);
    }
}
