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

/// 예상 시간(연장 포함)만큼 일했는지. 나눠서 한 일은 합친 시간으로 본다.
pub fn estimate_reached(worked_seconds: i64, limit_minutes: i64) -> bool {
    worked_seconds >= limit_minutes * 60
}

/// 연장한 뒤의 총 연장 시간. 이미 예상 시간을 훌쩍 넘겼으면 지금부터 15분을 준다.
pub fn extend(estimate_minutes: i64, extended_minutes: i64, worked_seconds: i64) -> i64 {
    (estimate_minutes + extended_minutes).max(worked_seconds / 60) + 15 - estimate_minutes
}

#[cfg(test)]
mod tests {
    use super::{due, estimate_reached, extend};

    #[test]
    fn estimate_is_reached_at_the_exact_minute() {
        assert!(!estimate_reached(40 * 60 - 1, 40));
        assert!(estimate_reached(40 * 60, 40));
    }

    #[test]
    fn extending_always_gives_fifteen_more_minutes() {
        assert_eq!(extend(40, 0, 40 * 60), 15);
        assert_eq!(extend(40, 15, 55 * 60), 30);
        // 40분 예상인 일을 100분 했으면 115분에 다시 묻는다.
        assert_eq!(40 + extend(40, 0, 100 * 60), 115);
    }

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
