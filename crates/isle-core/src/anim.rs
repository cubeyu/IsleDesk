//! 时间轴缓动：给"悬停这类瞬变"接一个按真实流逝时间推进的进度值。
//!
//! 只放纯函数（输入时间、输出 0..1 的进度），不碰窗口/定时器 —— 帧由各表面自己用
//! `SetTimer` 驱动，进度按 `monotonic_ms()` 算，所以被别的进程拖慢帧也不会变速。
//!
//! 约定：**缓动只乘在"相对静止态的那一份差值"上**，到目标值时必须逐值退化成原来的表达式，
//! 这样"接了缓动"和"没接缓动"的稳态几何/像素完全一样，不会顺手改坏闭式解。

/// ease-out（三次）：起步快、收尾慢。`t<=0 → 0`、`t>=1 → 1`，区间内单调不减。
pub fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// 把"已过多少毫秒"换成缓动后的进度（0..1）。`dur_ms <= 0` 视为瞬间完成。
pub fn progress(elapsed_ms: u64, dur_ms: i32) -> f64 {
    if dur_ms <= 0 {
        return 1.0;
    }
    ease_out_cubic(elapsed_ms as f64 / f64::from(dur_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_端点与单调() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        // 越界夹住，不外推（不许过冲）
        assert_eq!(ease_out_cubic(-3.0), 0.0);
        assert_eq!(ease_out_cubic(9.0), 1.0);
        let mut prev = -1.0;
        for i in 0..=100 {
            let v = ease_out_cubic(f64::from(i) / 100.0);
            assert!(v >= prev, "必须单调不减：t={i} v={v} prev={prev}");
            assert!((0.0..=1.0).contains(&v));
            prev = v;
        }
    }

    #[test]
    fn ease_out_起步快_一半时间过半() {
        // ease-out 的定义性质：t=0.5 时进度 > 0.5（先快后慢）
        assert!(ease_out_cubic(0.5) > 0.5);
        assert!(progress(90, 180) > 0.5);
    }

    #[test]
    fn progress_零时长当作瞬间完成() {
        assert_eq!(progress(0, 0), 1.0);
        assert_eq!(progress(5, -1), 1.0);
        assert_eq!(progress(0, 180), 0.0);
        assert_eq!(progress(180, 180), 1.0);
        assert_eq!(progress(9999, 180), 1.0);
    }
}
