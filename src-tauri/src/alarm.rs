//! 어떤 알림을 언제 띄울지 정한다.

#[derive(serde::Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// 30분마다
    Interval,
    /// 예상 시간이 됨
    Estimate,
    /// 자리를 비웠다 돌아옴
    Return,
    /// 일하던 중에 앱이 꺼졌다 다시 켜짐
    Restart,
    /// 시작하기로 한 시각이 됨. 일하는 중이 아니어도 뜬다.
    Start,
}

/// 시작 시각 알림을 지금 띄워도 되는지. 30분 알림보다는 먼저지만, 꼭 답해야 하는 다른 알림은 기다린다.
pub fn start_fits(away: bool, other: Option<Kind>) -> bool {
    !away && matches!(other, None | Some(Kind::Interval | Kind::Start))
}

pub struct Facts {
    pub away: bool,
    pub restarted: bool,
    pub unanswered: bool,
    pub estimate_reached: bool,
    pub interval_due: bool,
}

/// 지금 떠 있어야 하는 알림 하나. open은 이미 떠 있는 알림이다.
pub fn choose(facts: &Facts, open: Option<Kind>) -> Option<Kind> {
    if facts.away {
        None
    } else if facts.restarted {
        Some(Kind::Restart)
    } else if facts.unanswered {
        Some(Kind::Return)
    } else if facts.estimate_reached {
        Some(Kind::Estimate)
    } else if facts.interval_due || open == Some(Kind::Interval) {
        Some(Kind::Interval)
    } else {
        None
    }
}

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
    use super::{choose, due, start_fits, estimate_reached, extend, Facts, Kind};

    const NOTHING: Facts =
        Facts { away: false, restarted: false, unanswered: false, estimate_reached: false, interval_due: false };

    #[test]
    fn only_the_most_important_alert_is_shown() {
        let all = Facts { away: false, restarted: true, unanswered: true, estimate_reached: true, interval_due: true };
        assert_eq!(choose(&Facts { away: true, ..all }, Some(Kind::Interval)), None);
        assert_eq!(choose(&all, None), Some(Kind::Restart));
        assert_eq!(choose(&Facts { restarted: false, ..all }, None), Some(Kind::Return));
        assert_eq!(choose(&Facts { restarted: false, unanswered: false, ..all }, None), Some(Kind::Estimate));
        assert_eq!(choose(&Facts { interval_due: true, ..NOTHING }, None), Some(Kind::Interval));
    }

    #[test]
    fn start_alert_waits_for_important_ones_only() {
        assert!(start_fits(false, None) && start_fits(false, Some(Kind::Interval)));
        assert!(!start_fits(false, Some(Kind::Estimate)) && !start_fits(false, Some(Kind::Return)) && !start_fits(false, Some(Kind::Restart)));
        assert!(!start_fits(true, None));
    }

    #[test]
    fn interval_alert_stays_until_answered_but_estimate_closes_when_extended() {
        assert_eq!(choose(&NOTHING, Some(Kind::Interval)), Some(Kind::Interval));
        assert_eq!(choose(&NOTHING, Some(Kind::Estimate)), None);
        assert_eq!(choose(&NOTHING, None), None);
    }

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
