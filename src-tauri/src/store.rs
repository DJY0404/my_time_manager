//! 할 일과 작업 구간의 저장, 상태 전환, 시간 계산. 시각은 모두 UTC 초로 저장한다.

use rusqlite::{params, Connection, OptionalExtension, Result, Transaction};
use serde::Serialize;
use std::path::Path;

pub struct Store {
    conn: Connection,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub estimate_minutes: i64,
    pub status: String,
    pub worked_seconds: i64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub session_id: i64,
    pub task_id: i64,
    pub title: String,
    pub session_seconds: i64,
    pub worked_seconds: i64,
}

const WORKED: &str = "(SELECT COALESCE(SUM(MAX(0, COALESCE(s.ended_at, ?1) - s.started_at)), 0) \
                      FROM sessions s WHERE s.task_id = t.id)";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS tasks (
                 id INTEGER PRIMARY KEY,
                 title TEXT NOT NULL,
                 estimate_minutes INTEGER NOT NULL CHECK (estimate_minutes > 0),
                 plan_date TEXT NOT NULL,
                 sort_order INTEGER NOT NULL,
                 status TEXT NOT NULL CHECK (status IN ('planned','running','done','postponed','canceled'))
             );
             CREATE TABLE IF NOT EXISTS sessions (
                 id INTEGER PRIMARY KEY,
                 task_id INTEGER NOT NULL REFERENCES tasks(id),
                 started_at INTEGER NOT NULL,
                 ended_at INTEGER
             );
             CREATE UNIQUE INDEX IF NOT EXISTS one_open_session ON sessions ((1)) WHERE ended_at IS NULL;
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(Self { conn })
    }

    pub fn add(&self, title: &str, minutes: i64, day: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tasks (title, estimate_minutes, plan_date, sort_order, status)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM tasks), 'planned')",
            params![title, minutes, day],
        )?;
        Ok(())
    }

    pub fn update(&self, id: i64, title: &str, minutes: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET title = ?2, estimate_minutes = ?3 WHERE id = ?1",
            params![id, title, minutes],
        )?;
        Ok(())
    }

    /// 오늘 목록. 자정을 넘겨 진행 중인 일도 함께 보여준다.
    pub fn tasks(&self, day: &str, now: i64) -> Result<Vec<Task>> {
        let mut query = self.conn.prepare(&format!(
            "SELECT t.id, t.title, t.estimate_minutes, t.status, {WORKED} FROM tasks t
             WHERE t.status = 'running' OR (t.plan_date = ?2 AND t.status IN ('planned','done'))
             ORDER BY t.sort_order"
        ))?;
        let rows = query.query_map(params![now, day], |r| {
            Ok(Task {
                id: r.get(0)?,
                title: r.get(1)?,
                estimate_minutes: r.get(2)?,
                status: r.get(3)?,
                worked_seconds: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn running(&self, now: i64) -> Result<Option<Running>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT o.id, t.id, t.title, MAX(0, ?1 - o.started_at), {WORKED}
                     FROM sessions o JOIN tasks t ON t.id = o.task_id WHERE o.ended_at IS NULL"
                ),
                [now],
                |r| {
                    Ok(Running {
                        session_id: r.get(0)?,
                        task_id: r.get(1)?,
                        title: r.get(2)?,
                        session_seconds: r.get(3)?,
                        worked_seconds: r.get(4)?,
                    })
                },
            )
            .optional()
    }

    /// 다른 일을 하고 있었으면 그 일은 중단하고 새로 시작한다.
    pub fn start(&mut self, id: i64, now: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let status: String = tx.query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))?;
        if status == "planned" {
            close_open_session(&tx, now)?;
            tx.execute("INSERT INTO sessions (task_id, started_at) VALUES (?1, ?2)", [id, now])?;
            tx.execute("UPDATE tasks SET status = 'running' WHERE id = ?1", [id])?;
        }
        tx.commit()
    }

    pub fn stop(&mut self, now: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        close_open_session(&tx, now)?;
        tx.commit()
    }

    pub fn complete(&mut self, id: i64, now: i64) -> Result<()> {
        self.finish(id, now, "done")
    }

    /// 목록에서만 빼고 일한 기록은 남긴다.
    pub fn delete(&mut self, id: i64, now: i64) -> Result<()> {
        self.finish(id, now, "canceled")
    }

    fn finish(&mut self, id: i64, now: i64, status: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let running: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sessions WHERE task_id = ?1 AND ended_at IS NULL)",
            [id],
            |r| r.get(0),
        )?;
        if running {
            close_open_session(&tx, now)?;
        }
        tx.execute("UPDATE tasks SET status = ?2 WHERE id = ?1", params![id, status])?;
        tx.commit()
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// 이 구간에서 이미 알린 횟수. 앱을 껐다 켜도 같은 알림을 반복하지 않게 저장한다.
    pub fn notified(&self, session_id: i64) -> Result<i64> {
        Ok(self
            .setting("notified")?
            .and_then(|v| {
                let (id, count) = v.split_once(':')?;
                (id.parse() == Ok(session_id)).then(|| count.parse().ok())?
            })
            .unwrap_or(0))
    }

    pub fn set_notified(&self, session_id: i64, count: i64) -> Result<()> {
        self.set_setting("notified", &format!("{session_id}:{count}"))
    }
}

fn close_open_session(tx: &Transaction, now: i64) -> Result<()> {
    tx.execute("UPDATE tasks SET status = 'planned' WHERE status = 'running'", [])?;
    tx.execute("UPDATE sessions SET ended_at = MAX(started_at, ?1) WHERE ended_at IS NULL", [now])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "2026-12-28";

    fn store() -> Store {
        let s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        s.add("보고서", 40, DAY).unwrap();
        s.add("메일", 90, DAY).unwrap();
        s
    }

    fn task(s: &Store, id: i64, now: i64) -> Task {
        s.tasks(DAY, now).unwrap().into_iter().find(|t| t.id == id).unwrap()
    }

    #[test]
    fn stop_and_resume_adds_up() {
        let mut s = store();
        s.start(1, 1000).unwrap();
        s.stop(1600).unwrap();
        assert_eq!(task(&s, 1, 9999).status, "planned");
        s.start(1, 5000).unwrap();
        let r = s.running(5100).unwrap().unwrap();
        assert_eq!((r.session_seconds, r.worked_seconds), (100, 700));
    }

    #[test]
    fn starting_another_task_stops_the_current_one() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.start(2, 60).unwrap();
        assert_eq!(task(&s, 1, 500), Task { id: 1, title: "보고서".into(), estimate_minutes: 40, status: "planned".into(), worked_seconds: 60 });
        assert_eq!(s.running(500).unwrap().unwrap().task_id, 2);
    }

    #[test]
    fn starting_the_running_task_again_changes_nothing() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.start(1, 60).unwrap();
        assert_eq!(s.running(100).unwrap().unwrap().session_seconds, 100);
    }

    #[test]
    fn completed_task_cannot_restart() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.complete(1, 30).unwrap();
        s.start(1, 60).unwrap();
        assert!(s.running(100).unwrap().is_none());
        assert_eq!((task(&s, 1, 100).status.as_str(), task(&s, 1, 100).worked_seconds), ("done", 30));
    }

    #[test]
    fn completing_an_idle_task_leaves_the_running_one_alone() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.complete(2, 30).unwrap();
        assert_eq!(s.running(100).unwrap().unwrap().task_id, 1);
    }

    #[test]
    fn deleting_the_running_task_stops_it() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.delete(1, 30).unwrap();
        assert!(s.running(100).unwrap().is_none());
        assert_eq!(s.tasks(DAY, 100).unwrap().len(), 1);
    }

    #[test]
    fn running_task_stays_listed_after_midnight() {
        let mut s = store();
        s.start(1, 0).unwrap();
        let next_day = s.tasks("2026-12-29", 100).unwrap();
        assert_eq!(next_day.iter().map(|t| t.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn elapsed_time_and_alert_count_survive_restart() {
        let path = std::env::temp_dir().join(format!("mtm-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut s = Store::open(&path).unwrap();
            s.add("보고서", 40, DAY).unwrap();
            s.start(1, 1000).unwrap();
            s.set_notified(1, 2).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.running(4600).unwrap().unwrap().session_seconds, 3600);
        assert_eq!((s.notified(1).unwrap(), s.notified(2).unwrap()), (2, 0));
        drop(s);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn clock_moved_backwards_never_gives_negative_time() {
        let mut s = store();
        s.start(1, 1000).unwrap();
        assert_eq!(s.running(500).unwrap().unwrap().worked_seconds, 0);
        s.stop(500).unwrap();
        assert_eq!(task(&s, 1, 2000).worked_seconds, 0);
    }
}
