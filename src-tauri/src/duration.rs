//! 사람이 적은 시간("40", "40분", "1시간 30분", "1.5시간")을 분으로 바꾼다.

pub fn parse_minutes(input: &str) -> Option<i64> {
    let text: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let minutes = match text.split_once("시간") {
        Some((hours, "")) => number(hours)? * 60.0,
        Some((hours, rest)) => number(hours)? * 60.0 + whole(rest.strip_suffix('분')?)?,
        None => whole(text.strip_suffix('분').unwrap_or(&text))?,
    };
    let minutes = minutes.round() as i64;
    (minutes > 0).then_some(minutes)
}

fn whole(s: &str) -> Option<f64> {
    if s.is_empty() || s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn number(s: &str) -> Option<f64> {
    match s.split_once('.') {
        Some((a, b)) => {
            whole(a)?;
            whole(b)?;
            s.parse().ok()
        }
        None => whole(s),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_minutes;

    #[test]
    fn understands_every_planned_form() {
        for (text, expected) in [
            ("40", 40),
            ("40분", 40),
            (" 40 분 ", 40),
            ("1시간", 60),
            ("1시간 30분", 90),
            ("1시간30분", 90),
            ("1.5시간", 90),
            ("0시간 5분", 5),
        ] {
            assert_eq!(parse_minutes(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn rejects_what_it_cannot_read() {
        for text in ["", " ", "0", "0분", "분", "시간", "-5", "abc", "40초", "1시간 30", "1.5", "1.시간", "30분 1시간", "1e3", "999999"] {
            assert_eq!(parse_minutes(text), None, "{text}");
        }
    }
}
