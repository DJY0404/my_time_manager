//! 자리 비움과 절전을 판단한다. 시각은 모두 초 단위.

#[derive(Debug, PartialEq)]
pub enum Change {
    /// 자리를 비웠다. 시작은 마지막 입력 시각이다.
    Left { at: i64 },
    /// 돌아왔다.
    Back { at: i64 },
    /// 그사이 PC가 절전이었다.
    Slept { from: i64, to: i64 },
}

/// 이보다 오래 확인하지 못했으면 절전이었거나 앱이 꺼져 있던 것으로 본다.
pub const GAP_SECONDS: i64 = 60;

/// away_since: 이미 자리를 비운 상태라면 그 시작 시각
pub fn observe(now: i64, last_check: i64, idle: i64, away_since: Option<i64>, away_limit: i64) -> Option<Change> {
    let last_input = now - idle;
    match away_since {
        // 초 단위 반올림 때문에 같은 입력이 1초쯤 다르게 보일 수 있다.
        Some(since) => (last_input > since + 2).then_some(Change::Back { at: last_input }),
        None if idle >= away_limit => Some(Change::Left { at: last_input }),
        None if now - last_check >= GAP_SECONDS => Some(Change::Slept { from: last_check, to: now }),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn away_starts_at_the_last_input_not_after_five_minutes() {
        assert_eq!(observe(1299, 1298, 299, None, 300), None);
        assert_eq!(observe(1300, 1299, 300, None, 300), Some(Change::Left { at: 1000 }));
    }

    #[test]
    fn comes_back_on_new_input_only() {
        assert_eq!(observe(2000, 1999, 1000, Some(1000), 300), None);
        assert_eq!(observe(2000, 1999, 999, Some(1000), 300), None);
        assert_eq!(observe(2000, 1999, 1, Some(1000), 300), Some(Change::Back { at: 1999 }));
    }

    #[test]
    fn sleep_is_noticed_even_if_input_woke_the_pc() {
        assert_eq!(observe(5000, 1000, 0, None, 300), Some(Change::Slept { from: 1000, to: 5000 }));
        assert_eq!(observe(1030, 1000, 0, None, 300), None);
    }

    #[test]
    fn sleeping_while_already_away_stays_one_break() {
        assert_eq!(observe(9000, 2000, 8000, Some(1000), 300), None);
        assert_eq!(observe(9000, 2000, 0, Some(1000), 300), Some(Change::Back { at: 9000 }));
    }
}
