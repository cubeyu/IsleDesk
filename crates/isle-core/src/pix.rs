//! 位图视图：把「缓冲 + 宽高」绑成一个参数。
//!
//! 为什么要有它：像素合成天生需要「一块缓冲 + 它的宽高 + 一个偏移」。旧写法把这些拆成
//! `dst, dw, dh, src, sw, sh, ox, oy` 一串同型 `i32`，于是两个后果：
//!
//! 1. `clippy::too_many_arguments` 一路报（Dock 五处只能 `#[allow]` 压着）；
//! 2. **把 `w` 和 `h` 传反、把 `src` 和 `dst` 传反，编译器一声不响**——两个 `i32` 长得一样，
//!    错位只会在屏幕上表现为「图歪了 / 花屏」。
//!
//! 绑成 [`Img`] / [`ImgMut`] 之后：参数个数回到可读范围，"哪块缓冲配哪个宽高"写在类型里，
//! 只读与可写也在类型里分开。
//!
//! 元素类型是泛型，因为两条链路吃的是不同的板：Dock 的像素合成是 `u32`（预乘 BGRA），
//! 「台前调度」玻璃折射是 `f32`（浮点三通道板）。
//!
//! 本模块**不做尺寸校验**：像素函数体里的越界判断仍是原样逐行保留的，这次只是把参数搬对
//! 位置（重构不改行为）。缓冲比 `w × h` 短时照样按原逻辑越界——那是调用方的契约。

/// 只读位图视图：`px` 是缓冲，`w` / `h` 是它的宽高（像素）。
#[derive(Clone, Copy)]
pub struct Img<'a, T> {
    px: &'a [T],
    w: i32,
    h: i32,
}

/// 可写位图视图（[`Img`] 的可写版本）。
pub struct ImgMut<'a, T> {
    px: &'a mut [T],
    w: i32,
    h: i32,
}

impl<'a, T> Img<'a, T> {
    pub fn new(px: &'a [T], w: i32, h: i32) -> Self {
        Self { px, w, h }
    }

    pub fn w(&self) -> i32 {
        self.w
    }

    pub fn h(&self) -> i32 {
        self.h
    }

    /// 拆包：拿回缓冲本身。行步长仍用 [`Img::w`]，不要另存一份。
    pub fn as_px(&self) -> &'a [T] {
        self.px
    }
}

impl<'a, T> ImgMut<'a, T> {
    pub fn new(px: &'a mut [T], w: i32, h: i32) -> Self {
        Self { px, w, h }
    }

    pub fn w(&self) -> i32 {
        self.w
    }

    pub fn h(&self) -> i32 {
        self.h
    }

    /// 拆包（可变）：拿回缓冲本身，行步长仍用 [`ImgMut::w`]。
    pub fn as_px_mut(&mut self) -> &mut [T] {
        self.px
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 视图带着宽高且改动能落回原缓冲() {
        let mut buf = vec![0u32; 12];
        {
            let mut v = ImgMut::new(&mut buf, 4, 3);
            assert_eq!((v.w(), v.h()), (4, 3));
            assert_eq!(v.as_px_mut().len(), 12, "缓冲长度由调用方负责，这里不裁剪");
            v.as_px_mut()[(2 * 4 + 1) as usize] = 0x11;
        }
        let r = Img::new(&buf, 4, 3);
        assert_eq!(
            r.as_px()[(2 * 4 + 1) as usize],
            0x11,
            "写穿视图就是写原缓冲"
        );
        // 视图是 Copy 的：同一个只读视图可以按值传进好几个函数
        let again = r;
        assert_eq!(again.w(), r.w());
    }

    #[test]
    fn 同一块缓冲配错宽高会算出不同下标() {
        // 同一块 12 元素的板，按 3×4 与 4×3 看成两张图：(第 2 行, 第 1 列) 落在不同下标。
        // 这正是把 w/h 与缓冲绑成一个参数的理由 —— 拆成裸 i32 传参时这种错位没人拦。
        let buf: Vec<f32> = (0..12).map(|i| i as f32).collect();
        let a = Img::new(&buf, 3, 4);
        let b = Img::new(&buf, 4, 3);
        assert_eq!(a.as_px()[(2 * a.w() + 1) as usize], 7.0);
        assert_eq!(b.as_px()[(2 * b.w() + 1) as usize], 9.0);
        assert_eq!(a.h(), b.h() + 1, "行数不同才是配错的证据");
    }
}
