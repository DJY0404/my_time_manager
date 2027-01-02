//! 할 일 순서를 제안하는 규칙. 내가 정한 순서가 있으면 규칙보다 우선한다.

use crate::store::Task;

/// 진행 중 → 할 일(제안 순서) → 시작 시각이 아직 안 된 일(시각 순서) → 완료. 받은 목록은 적은 순서(sort_order)로 되어 있어야 한다.
pub fn arrange(mut tasks: Vec<Task>, user_ordered: bool) -> Vec<Task> {
    tasks.sort_by_key(|t| match t.status.as_str() {
        "running" => (0, 0),
        "planned" if t.later => (2, t.start_at.unwrap_or(0)),
        "planned" if user_ordered => (1, 0),
        "planned" if t.start_at.is_some() => (1, -1),
        "planned" if t.must_do => (1, 0),
        "planned" if t.carried => (1, 1),
        "planned" => (1, 2),
        _ => (3, 0),
    });
    tasks
}

/// 맨 앞에 제안한 이유 한 줄.
pub fn reason(first: &Task, user_ordered: bool) -> &'static str {
    match (user_ordered, first.must_do, first.carried) {
        _ if first.start_at.is_some() => "시작하기로 한 시간이 됐어.",
        (true, _, _) => "네가 정한 순서야.",
        (_, true, _) => "오늘 꼭 해야 하는 일이야.",
        (_, _, true) => "전에 못 끝낸 일이야.",
        _ => "먼저 적은 일이야.",
    }
}

impl Task {
    /// 지금 시작하자고 제안해도 되는 일
    pub fn ready(&self) -> bool {
        self.status == "planned" && !self.later
    }
}

pub fn to_front(ids: &mut Vec<i64>, id: i64) {
    if let Some(i) = ids.iter().position(|x| *x == id) {
        ids[..=i].rotate_right(1);
    }
}

pub fn shortest(tasks: &[Task]) -> Vec<i64> {
    let mut planned: Vec<&Task> = tasks.iter().filter(|t| t.ready()).collect();
    planned.sort_by_key(|t| t.estimate_minutes);
    planned.iter().map(|t| t.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: i64, minutes: i64, status: &str, must_do: bool, carried: bool) -> Task {
        Task { id, title: String::new(), estimate_minutes: minutes, status: status.into(), worked_seconds: 0, must_do, carried, extended_minutes: 0, start_at: None, later: false }
    }
    fn ids(tasks: &[Task]) -> Vec<i64> {
        tasks.iter().map(|t| t.id).collect()
    }
    fn sample() -> Vec<Task> {
        vec![
            task(1, 30, "planned", false, false),
            task(2, 20, "done", true, false),
            task(3, 40, "planned", false, true),
            task(4, 10, "planned", true, false),
            task(5, 10, "planned", false, false),
            task(6, 50, "running", false, false),
            task(7, 60, "planned", true, true),
        ]
    }

    #[test]
    fn must_then_carried_then_rest_in_written_order() {
        assert_eq!(ids(&arrange(sample(), false)), [6, 4, 7, 3, 1, 5, 2]);
    }

    #[test]
    fn timed_tasks_wait_at_the_end_and_come_first_when_due() {
        let timed = |id, at, later| Task { start_at: Some(at), later, ..task(id, 5, "planned", true, false) };
        let mut list = sample();
        list.insert(0, timed(8, 900, true));
        list.insert(1, timed(9, 800, true));
        list.push(timed(10, 100, false));
        let sorted = arrange(list.clone(), false);
        assert_eq!(ids(&sorted), [6, 10, 4, 7, 3, 1, 5, 9, 8, 2]);
        assert!(reason(&sorted[1], false).contains("시작하기로 한"));
        assert_eq!(shortest(&sorted), [10, 4, 5, 1, 3, 7]);
        assert_eq!(ids(&arrange(list, true)), [6, 1, 3, 4, 5, 7, 10, 9, 8, 2]);
    }

    #[test]
    fn my_order_beats_the_rules() {
        assert_eq!(ids(&arrange(sample(), true)), [6, 1, 3, 4, 5, 7, 2]);
    }

    #[test]
    fn shortest_keeps_order_for_ties() {
        assert_eq!(shortest(&sample()), [4, 5, 1, 3, 7]);
    }

    #[test]
    fn to_front_keeps_the_others_in_order() {
        let mut v = vec![1, 2, 3, 4];
        to_front(&mut v, 3);
        assert_eq!(v, [3, 1, 2, 4]);
        to_front(&mut v, 99);
        assert_eq!(v, [3, 1, 2, 4]);
    }

    #[test]
    fn reason_matches_the_rule_used() {
        assert!(reason(&task(1, 1, "planned", true, true), false).contains("꼭"));
        assert!(reason(&task(1, 1, "planned", false, true), false).contains("못 끝낸"));
        assert!(reason(&task(1, 1, "planned", true, false), true).contains("네가"));
    }
}
