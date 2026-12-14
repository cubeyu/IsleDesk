//! 亮度标量映射与低通滤波（文档 §4.2.3）。

/// `smoothstep(t) = t²(3-2t)`，输入自动 clamp 到 [0,1]。
pub trait Smoothstep {
    fn smoothstep(self) -> f64;
}

impl Smoothstep for f64 {
    fn smoothstep(self) -> f64 {
        let t = self.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// 太阳高度角（度）→ 亮度标量 L ∈ [0, 1]。
///
/// - `h ≥ +6°` → 0.0
/// - `-6° < h < +6°` → `smoothstep((6 - h) / 12)`
/// - `h ≤ -6°` → 1.0
pub fn luminance_from_altitude(altitude_deg: f64) -> f64 {
    if altitude_deg >= 6.0 {
        0.0
    } else if altitude_deg <= -6.0 {
        1.0
    } else {
        ((6.0 - altitude_deg) / 12.0).smoothstep()
    }
}

/// 一阶 IIR 低通：`L_out += (L_raw - L_out) * dt / (τ + dt)`。
#[derive(Debug, Clone)]
pub struct LowPass {
    tau_s: f64,
    emit_delta: f64,
    value: Option<f64>,
    last_emit: Option<f64>,
}

impl LowPass {
    pub fn new(tau_s: f64, emit_delta: f64) -> Self {
        Self {
            tau_s: tau_s.max(0.0),
            emit_delta: emit_delta.max(0.0),
            value: None,
            last_emit: None,
        }
    }

    pub fn value(&self) -> Option<f64> {
        self.value
    }

    /// 喂入一帧原始亮度，返回需要广播的新值（被抑制时返回 `None`）。
    ///
    /// 首帧直接对齐到原始值并广播。`dt_s` 为负（时钟回拨）按 0 处理。
    pub fn update(&mut self, raw: f64, dt_s: f64) -> Option<f64> {
        let raw = raw.clamp(0.0, 1.0);
        let dt = if dt_s.is_finite() && dt_s > 0.0 {
            dt_s
        } else {
            0.0
        };
        let next = match self.value {
            None => raw,
            Some(prev) => prev + (raw - prev) * (dt / (self.tau_s + dt)),
        };
        self.value = Some(next);

        let should_emit = match self.last_emit {
            None => true,
            Some(last) => (next - last).abs() >= self.emit_delta,
        };
        if should_emit {
            self.last_emit = Some(next);
            Some(next)
        } else {
            None
        }
    }

    /// 立即对齐到给定值（配置重载 / 时间旅行退出时用），并重置抑制基准。
    pub fn reset(&mut self, value: Option<f64>) {
        self.value = value;
        self.last_emit = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries() {
        assert_eq!(luminance_from_altitude(6.0), 0.0);
        assert_eq!(luminance_from_altitude(90.0), 0.0);
        assert_eq!(luminance_from_altitude(-6.0), 1.0);
        assert_eq!(luminance_from_altitude(-90.0), 1.0);
    }

    #[test]
    fn midpoint_is_half() {
        let v = luminance_from_altitude(0.0);
        assert!((v - 0.5).abs() < 1e-12, "L(0)={v}");
        // smoothstep(0.5) = 0.5
    }

    #[test]
    fn monotonic_and_bounded() {
        let mut prev = luminance_from_altitude(10.0);
        assert_eq!(prev, 0.0);
        let mut h = 10.0;
        while h > -10.0 {
            h -= 0.05;
            let v = luminance_from_altitude(h);
            assert!((0.0..=1.0).contains(&v), "L({h})={v} 越界");
            assert!(v >= prev - 1e-12, "L 随高度角下降应单调不减：h={h}");
            prev = v;
        }
        assert_eq!(prev, 1.0);
    }

    #[test]
    fn smooth_around_boundaries() {
        // 边界处连续：h=+6.05 与 h=+5.95 的差极小
        let a = luminance_from_altitude(6.05);
        let b = luminance_from_altitude(5.95);
        assert!(a.abs() < 1e-6, "a={a}");
        assert!((b - a).abs() < 0.01, "跳变过大 a={a} b={b}");
    }

    #[test]
    fn lowpass_first_frame_passes_through() {
        let mut lp = LowPass::new(60.0, 0.002);
        assert_eq!(lp.update(0.7, 10.0), Some(0.7));
        assert_eq!(lp.value(), Some(0.7));
    }

    #[test]
    fn lowpass_converges_to_step_input() {
        let mut lp = LowPass::new(60.0, 0.0);
        lp.update(0.0, 10.0);
        let mut samples = Vec::new();
        for _ in 0..36 {
            // 6 分钟，τ=60s → 6τ
            let v = lp.update(1.0, 10.0).unwrap();
            samples.push(v);
        }
        // 一阶 IIR：α = dt/(τ+dt) = 10/70
        let alpha = 10.0f64 / 70.0;
        let expected = 1.0 - (1.0 - alpha).powi(36);
        let last = *samples.last().unwrap();
        assert!(
            (last - expected).abs() < 1e-9,
            "last={last} expected={expected}"
        );
        assert!(last > 0.99);
        // 单调上升
        for w in samples.windows(2) {
            assert!(w[1] >= w[0]);
        }
    }

    #[test]
    fn emit_suppression() {
        let mut lp = LowPass::new(60.0, 0.002);
        lp.update(0.5, 10.0); // 首帧广播
                              // 微小变化被抑制
        assert_eq!(lp.update(0.5001, 10.0), None);
        // 足够大的变化放行
        assert!(lp.update(0.9, 10.0).is_some());
    }

    #[test]
    fn negative_dt_is_treated_as_zero() {
        let mut lp = LowPass::new(60.0, 0.0);
        lp.update(0.0, 10.0);
        let v = lp.update(1.0, -5.0).unwrap();
        assert_eq!(v, 0.0, "负 dt 不应推进滤波状态");
    }

    #[test]
    fn reset_realigns() {
        let mut lp = LowPass::new(60.0, 0.002);
        lp.update(1.0, 10.0);
        lp.reset(Some(0.2));
        assert_eq!(lp.value(), Some(0.2));
        // reset 后第一次变化仍受抑制基准约束
        assert_eq!(lp.update(0.2001, 10.0), None);
    }
}
