//! 설정값을 읽고 검사한다.

use crate::store::Store;
use serde::{Deserialize, Serialize};

pub const DEFAULT_ALERT_MINUTES: i64 = 30;
pub const DEFAULT_AWAY_MINUTES: i64 = 5;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub alert_minutes: i64,
    pub away_minutes: i64,
    pub quiet_on: bool,
    /// "23:00" 형식
    pub quiet_start: String,
    pub quiet_end: String,
}

impl Settings {
    pub fn load(store: &Store) -> rusqlite::Result<Self> {
        let number = |key: &str, default: i64| -> rusqlite::Result<i64> {
            Ok(store.setting(key)?.and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(default))
        };
        // MTM_ALERT_MINUTES 는 시험할 때만 쓴다.
        let default_alert =
            std::env::var("MTM_ALERT_MINUTES").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_ALERT_MINUTES);
        Ok(Settings {
            alert_minutes: number("alert_minutes", default_alert)?,
            away_minutes: number("away_minutes", DEFAULT_AWAY_MINUTES)?,
            quiet_on: store.setting("quiet_on")?.as_deref() == Some("1"),
            quiet_start: store.setting("quiet_start")?.unwrap_or_else(|| "23:00".into()),
            quiet_end: store.setting("quiet_end")?.unwrap_or_else(|| "07:00".into()),
        })
    }

    pub fn save(&self, store: &Store) -> rusqlite::Result<()> {
        store.set_setting("alert_minutes", &self.alert_minutes.to_string())?;
        store.set_setting("away_minutes", &self.away_minutes.to_string())?;
        store.set_setting("quiet_on", if self.quiet_on { "1" } else { "0" })?;
        store.set_setting("quiet_start", &self.quiet_start)?;
        store.set_setting("quiet_end", &self.quiet_end)
    }

    /// 잘못된 값이 있으면 무엇이 잘못됐는지 알려준다.
    pub fn check(&self) -> Result<(), &'static str> {
        if !(1..=480).contains(&self.alert_minutes) {
            return Err("알림 간격은 1분에서 480분 사이로 적어줘");
        }
        if !(1..=120).contains(&self.away_minutes) {
            return Err("자리 비움 기준은 1분에서 120분 사이로 적어줘");
        }
        match (minute_of_day(&self.quiet_start), minute_of_day(&self.quiet_end)) {
            (Some(a), Some(b)) if !self.quiet_on || a != b => Ok(()),
            (Some(_), Some(_)) => Err("조용한 시간대의 시작과 끝을 다르게 정해줘"),
            _ => Err("조용한 시간대를 다시 골라줘"),
        }
    }

    /// 지금(0시부터 지난 분)이 조용한 시간대인지. 자정을 넘기는 시간대도 된다.
    pub fn quiet_at(&self, minute: i64) -> bool {
        match (self.quiet_on, minute_of_day(&self.quiet_start), minute_of_day(&self.quiet_end)) {
            (true, Some(a), Some(b)) if a <= b => (a..b).contains(&minute),
            (true, Some(a), Some(b)) => minute >= a || minute < b,
            _ => false,
        }
    }
}

fn minute_of_day(text: &str) -> Option<i64> {
    let (h, m) = text.split_once(':')?;
    let (h, m) = (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet(start: &str, end: &str) -> Settings {
        Settings { alert_minutes: 30, away_minutes: 5, quiet_on: true, quiet_start: start.into(), quiet_end: end.into() }
    }

    #[test]
    fn quiet_hours_can_cross_midnight() {
        let night = quiet("23:00", "07:00");
        for (minute, expected) in [(23 * 60, true), (0, true), (7 * 60 - 1, true), (7 * 60, false), (12 * 60, false)] {
            assert_eq!(night.quiet_at(minute), expected, "{minute}");
        }
        let lunch = quiet("12:00", "13:00");
        assert!(lunch.quiet_at(12 * 60) && !lunch.quiet_at(13 * 60) && !lunch.quiet_at(0));
        assert!(!Settings { quiet_on: false, ..night }.quiet_at(0));
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(quiet("23:00", "07:00").check().is_ok());
        assert!(quiet("23:00", "23:00").check().is_err());
        assert!(quiet("", "07:00").check().is_err());
        assert!(quiet("25:00", "07:00").check().is_err());
        assert!(Settings { alert_minutes: 0, ..quiet("23:00", "07:00") }.check().is_err());
        assert!(Settings { away_minutes: 121, ..quiet("23:00", "07:00") }.check().is_err());
    }
}
