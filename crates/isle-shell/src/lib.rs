//! IsleDesk 桌面外壳渲染层。
//!
//! 一条绘制链路，两种出口：
//! - [`render_frame`]：离屏渲染 2560×1440 BGRA（给 PNG 出图、给验收截图）；
//! - [`overlay`]：同一张图贴到全屏分层窗口上（产品运行态）。
//!
//! 分层：`wallpaper`（数学壁纸 + 软件模糊）→ `scene`（顶栏 / Dock / 岛 /
//! 台前调度 / 小组件 / 访达窗）→ `text`（GDI 覆盖率光栅）。尺寸走 `layout`
//! 的常量表（逐条对齐 `docs/macshell-b/spec.svg`）。

#![allow(clippy::needless_range_loop)]

pub mod icons;
pub mod layout;
pub mod pose;
pub mod scene;
pub mod text;
pub mod wallpaper;
pub mod window;

#[cfg(windows)]
pub mod overlay;

pub use pose::Pose;
pub use scene::{Scene, PHYS_H, PHYS_W};

/// 渲染一帧 2560×1440 BGRA 位图（离屏出图与实时窗口共用）。
pub fn render_frame(pose: Pose) -> Vec<u32> {
    let (wall, blur) = wallpaper::build(PHYS_W as usize, PHYS_H as usize);
    let mut frame = vec![0u32; (PHYS_W * PHYS_H) as usize];
    let mut sink = text::Sink::default();
    let mut scene = Scene::new(&mut frame, &wall, &blur, pose);
    scene.render(&mut sink);
    frame
}