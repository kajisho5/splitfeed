//! 再接続までの待ち時間。
//!
//! 1、2、4、8、16 秒と倍にしていき、上限（初期値 30 秒）で頭打ちにする。
//! 毎回、0〜20% のでたらめな上乗せ（揺らぎ）を足して、
//! 複数の配信先が同じ瞬間にいっせいに入り直すのを避ける。

use std::time::Duration;

/// 揺らぎの最大の割合。
pub const MAX_JITTER: f64 = 0.2;

/// `attempt` 回目（1から数える）の待ち時間の基準値。
pub fn base_delay(attempt: u32, base: Duration, max: Duration) -> Duration {
    let doublings = attempt.saturating_sub(1).min(31);
    base.saturating_mul(1u32 << doublings).min(max)
}

/// 基準値に揺らぎを足した待ち時間。`jitter` は 0 以上 1 未満のでたらめな数。
pub fn delay(attempt: u32, base: Duration, max: Duration, jitter: f64) -> Duration {
    let unit = jitter.clamp(0.0, 1.0);
    base_delay(attempt, base, max).mul_f64(1.0 + MAX_JITTER * unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Duration = Duration::from_secs(1);
    const MAX: Duration = Duration::from_secs(30);

    #[test]
    fn doubles_until_the_cap() {
        let secs: Vec<u64> = (1..=8)
            .map(|a| base_delay(a, BASE, MAX).as_secs())
            .collect();
        assert_eq!(secs, vec![1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(base_delay(0, BASE, MAX), BASE);
        assert_eq!(base_delay(u32::MAX, BASE, MAX), MAX);
    }

    #[test]
    fn jitter_adds_at_most_twenty_percent() {
        for attempt in 1..=8 {
            let low = delay(attempt, BASE, MAX, 0.0);
            let high = delay(attempt, BASE, MAX, 0.999_999);
            let base = base_delay(attempt, BASE, MAX);
            assert_eq!(low, base);
            assert!(high > base && high <= base.mul_f64(1.2));
        }
    }
}
