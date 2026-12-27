//! 경과 알림을 언제 띄울지 정한다.

/// 지금까지 지나간 알림 횟수.
pub fn passed(session_seconds: i64, interval_minutes: i64) -> i64 {
    session_seconds.max(0) / (interval_minutes.max(1) * 60)
}

/// 새로 알려야 하면 기록할 횟수를 돌려준다. 여러 번 밀렸어도 한 번만 알린다.
pub fn due(session_seconds: i64, interval_minutes: i64, already_notified: i64) -> Option<i64> {
    let count = passed(session_seconds, interval_minutes);
    (count > already_notified).then_some(count)
}

#[cfg(test)]
mod tests {
    use super::due;

    #[test]
    fn fires_once_per_interval() {
        assert_eq!(due(1799, 30, 0), None);
        assert_eq!(due(1800, 30, 0), Some(1));
        assert_eq!(due(1801, 30, 1), None);
        assert_eq!(due(3600, 30, 1), Some(2));
    }

    #[test]
    fn missed_alerts_collapse_into_one() {
        let count = due(5 * 3600, 30, 1).unwrap();
        assert_eq!(count, 10);
        assert_eq!(due(5 * 3600 + 1, 30, count), None);
    }

    #[test]
    fn clock_moved_backwards_is_harmless() {
        assert_eq!(due(-500, 30, 0), None);
    }
}
