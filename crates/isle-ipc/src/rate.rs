//! 每连接限流（§5.6.6：每秒 200 条，事件推送与请求合并计入同一限额）。
//!
//! 用「毫 token」整数记账而不是浮点：`200 条/秒 = 200 token/s = 0.2 token/ms`，
//! 换成毫 token 就是**每毫秒恰好 200**，既不丢精度也没有累积漂移 —— 浮点版本
//! 在长连接上会因反复加减产生「第 200 条偶尔被拒」这种查不出来的抖动。
//!
//! 桶容量 = 每秒额度：允许匀速突发一整个窗口的量（对端把 200 条攒到一起发也收），
//! 但不允许「攒 10 秒再一次性 2000 条」（那是另一种流量模型，规格没给）。

/// 规格值：每秒 200 条（§5.6.6）。
pub const MESSAGES_PER_SECOND: u32 = 200;

/// 一条消息消耗的毫 token 数。
const COST_MILLI: u64 = 1000;

/// 单连接限流桶。
///
/// **不读时钟**：`now_ms` 由调用方给（可以是 `GetTickCount64`，也可以是单测里的假时刻），
/// 所以「第 200 条过、第 201 条不过」这种事在 Linux CI 上能精确复现。
#[derive(Debug, Clone)]
pub struct RateLimiter {
    capacity_milli: u64,
    tokens_milli: u64,
    /// 每毫秒补充的毫 token 数（数值上等于每秒条数：`200 token/s × 1000 ÷ 1000`）
    refill_per_ms: u64,
    last_ms: u64,
    primed: bool,
}

impl RateLimiter {
    /// 按每秒额度造桶，开局满桶。
    pub fn new(per_second: u32) -> Self {
        let capacity_milli = u64::from(per_second) * 1000;
        Self {
            capacity_milli,
            tokens_milli: capacity_milli,
            refill_per_ms: u64::from(per_second),
            last_ms: 0,
            primed: false,
        }
    }

    /// 规格桶：每秒 [`MESSAGES_PER_SECOND`] 条。
    pub fn spec() -> Self {
        Self::new(MESSAGES_PER_SECOND)
    }

    /// 记一次消息：放行给 `true`，该断开连接给 `false`。
    ///
    /// 时钟回拨（`now_ms < last_ms`）按「没过去时间」算，不补 token —— 补了就等于
    /// 给对端一个「把时钟拨回去换额度」的口子。
    pub fn allow(&mut self, now_ms: u64) -> bool {
        if !self.primed {
            self.primed = true;
            self.last_ms = now_ms;
        }
        if now_ms > self.last_ms {
            let elapsed = now_ms - self.last_ms;
            let refill = elapsed.saturating_mul(self.refill_per_ms);
            self.tokens_milli = self
                .tokens_milli
                .saturating_add(refill)
                .min(self.capacity_milli);
            self.last_ms = now_ms;
        }
        if self.tokens_milli >= COST_MILLI {
            self.tokens_milli -= COST_MILLI;
            true
        } else {
            false
        }
    }

    /// 每秒额度（断连日志里要写出具体数字，所以留一个取值口）。
    pub fn per_second(&self) -> u32 {
        self.refill_per_ms as u32
    }

    /// 还剩几条（向下取整，诊断用）。
    pub fn remaining(&self) -> u64 {
        self.tokens_milli / COST_MILLI
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::spec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一秒正好放_200_条_第_201_条拒() {
        let mut lim = RateLimiter::spec();
        for i in 0..MESSAGES_PER_SECOND {
            assert!(lim.allow(0), "第 {} 条不该被拒", i + 1);
        }
        assert!(!lim.allow(0), "第 201 条必须拒");
        assert_eq!(lim.remaining(), 0);
    }

    #[test]
    fn 一毫秒补_0_2_条_五毫秒补一条() {
        let mut lim = RateLimiter::spec();
        for _ in 0..MESSAGES_PER_SECOND {
            assert!(lim.allow(1_000));
        }
        assert!(!lim.allow(1_000));
        // 4 ms 只攒了 0.8 条
        assert!(!lim.allow(1_004));
        assert_eq!(lim.remaining(), 0);
        // 5 ms 攒满 1 条
        assert!(lim.allow(1_005));
    }

    #[test]
    fn 攒不到_200_就不许跨窗口累计() {
        let mut lim = RateLimiter::spec();
        assert!(lim.allow(0));
        // 跳过 10 秒：只补到桶容量 200，不是 2000
        assert_eq!(lim.remaining(), MESSAGES_PER_SECOND as u64 - 1);
        let mut allowed = 0;
        for _ in 0..1_000 {
            if lim.allow(10_000) {
                allowed += 1;
            }
        }
        // 补到桶容量 200 为止：正好 200 条，不是 2000 条
        assert_eq!(allowed, 200);
    }

    #[test]
    fn 时钟回拨不补额度() {
        let mut lim = RateLimiter::spec();
        for _ in 0..MESSAGES_PER_SECOND {
            assert!(lim.allow(5_000));
        }
        assert!(!lim.allow(5_000));
        assert!(!lim.allow(1_000), "回拨后不该凭空多出 token");
        assert!(lim.allow(5_005), "回到正常时刻才补");
    }

    #[test]
    fn 满桶不多存() {
        let mut lim = RateLimiter::spec();
        assert!(lim.allow(0));
        assert!(lim.allow(60_000));
        assert_eq!(lim.remaining(), MESSAGES_PER_SECOND as u64 - 1);
    }

    #[test]
    fn 长连接不掉精度() {
        // 每 10 ms 一条，跑 10 万次：匀速 100 条/秒 < 200/秒，全程不该被拒
        let mut lim = RateLimiter::spec();
        let mut t = 0u64;
        for i in 0..100_000u32 {
            if !lim.allow(t) {
                panic!("第 {i} 条在 t={t} ms 被误拒");
            }
            t += 10;
        }
    }

    #[test]
    fn 每秒额度可配() {
        let mut lim = RateLimiter::new(10);
        for _ in 0..10 {
            assert!(lim.allow(0));
        }
        assert!(!lim.allow(0));
        assert!(lim.allow(100), "10 条/秒 ⇒ 100 ms 补一条");
    }
}
