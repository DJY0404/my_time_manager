//! 할 일과 작업 구간의 저장, 상태 전환, 시간 계산. 시각은 모두 UTC 초로 저장한다.

use rusqlite::{params, Connection, OptionalExtension, Result, Row, Transaction};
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
    pub must_do: bool,
    /// 전에 못 끝내서 오늘로 가져온 일
    pub carried: bool,
    pub extended_minutes: i64,
    /// 시작하기로 한 시각
    pub start_at: Option<i64>,
    /// 시작하기로 한 시각이 아직 안 됐는지
    pub later: bool,
}

/// 시작하기로 한 시각이 됐는데 아직 답하지 않은 일
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StartDue {
    pub id: i64,
    pub title: String,
    pub start_at: i64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub session_id: i64,
    pub task_id: i64,
    pub title: String,
    pub session_seconds: i64,
    pub worked_seconds: i64,
    pub estimate_minutes: i64,
    pub extended_minutes: i64,
    /// 자리를 비운 상태라면 그 시작 시각
    pub away_since: Option<i64>,
    /// 비운 동안 일했는지 아직 답하지 않은 시간
    pub unanswered_seconds: i64,
}

/// 한 구간(s)의 작업 시간. 일했다고 답하지 않은 자리 비움은 뺀다. 미응답도 쉰 것으로 계산한다.
const SPAN: &str = "MAX(0, COALESCE(s.ended_at, ?1) - s.started_at - \
                    (SELECT COALESCE(SUM(MAX(0, COALESCE(b.ended_at, ?1) - b.started_at)), 0) FROM breaks b \
                     WHERE b.session_id = s.id AND b.counted_as_work IS NOT 1))";

fn worked() -> String {
    format!("(SELECT COALESCE(SUM({SPAN}), 0) FROM sessions s WHERE s.task_id = t.id)")
}

const LATEST: i64 = 6;

/// 하루 기록의 한 줄
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecordRow {
    pub id: i64,
    pub title: String,
    pub estimate_minutes: i64,
    pub extended_minutes: i64,
    /// done, failed, running, left, deleted
    pub status: String,
    /// 그날 시작한 구간의 작업 시간 합
    pub worked_seconds: i64,
    pub unanswered_seconds: i64,
    pub finished_at: Option<i64>,
    /// 못한 이유
    pub fail_reason: Option<String>,
    /// (시작, 종료, 중단 사유). 진행 중이면 종료가 없다.
    pub spans: Vec<(i64, Option<i64>, Option<String>)>,
    /// 남은 일이면 남은 예상 시간
    pub left_minutes: i64,
}

/// ?1은 지금 시각이어야 한다.
const TASK: &str = "t.id, t.title, t.estimate_minutes, t.status, t.must_do, t.carried, t.extended_minutes, \
                    t.start_at, COALESCE(t.start_at > ?1, 0)";

fn read_task(r: &Row) -> Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        title: r.get(1)?,
        estimate_minutes: r.get(2)?,
        status: r.get(3)?,
        must_do: r.get(4)?,
        carried: r.get(5)?,
        extended_minutes: r.get(6)?,
        start_at: r.get(7)?,
        later: r.get(8)?,
        worked_seconds: r.get(9)?,
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        // 저장 형식을 바꾸기 전에 예전 데이터를 따로 남겨둔다.
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let has_data: bool =
            conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'tasks')", [], |r| r.get(0))?;
        let backup = path.with_file_name(format!("data-v{}-backup.db", version.max(1)));
        if has_data && version < LATEST && !backup.exists() {
            conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()])?;
        }
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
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
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 2 {
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE tasks ADD COLUMN must_do INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE tasks ADD COLUMN carried INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE tasks ADD COLUMN extended_minutes INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        if version < 3 {
            // '못했음' 상태를 허용하려면 표를 새로 만들어 옮겨야 한다.
            // 전에 완료한 일은 마지막으로 일한 시각을 완료 시각으로 삼고, 없으면 비워둔다.
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE tasks_new (
                     id INTEGER PRIMARY KEY,
                     title TEXT NOT NULL,
                     estimate_minutes INTEGER NOT NULL CHECK (estimate_minutes > 0),
                     plan_date TEXT NOT NULL,
                     sort_order INTEGER NOT NULL,
                     status TEXT NOT NULL CHECK (status IN ('planned','running','done','failed','postponed','canceled')),
                     must_do INTEGER NOT NULL DEFAULT 0,
                     carried INTEGER NOT NULL DEFAULT 0,
                     extended_minutes INTEGER NOT NULL DEFAULT 0,
                     finished_at INTEGER
                 );
                 INSERT INTO tasks_new
                     SELECT id, title, estimate_minutes, plan_date, sort_order, status, must_do, carried, extended_minutes,
                         CASE WHEN status = 'done' THEN (SELECT MAX(ended_at) FROM sessions WHERE task_id = tasks.id) END
                     FROM tasks;
                 DROP TABLE tasks;
                 ALTER TABLE tasks_new RENAME TO tasks;
                 CREATE TABLE breaks (
                     id INTEGER PRIMARY KEY,
                     session_id INTEGER NOT NULL REFERENCES sessions(id),
                     started_at INTEGER NOT NULL,
                     ended_at INTEGER,
                     counted_as_work INTEGER
                 );
                 CREATE INDEX breaks_by_session ON breaks (session_id);
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
        }
        if version < 4 {
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE sessions ADD COLUMN stop_reason TEXT;
                 PRAGMA user_version = 4;
                 COMMIT;",
            )?;
        }
        if version < 5 {
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE tasks ADD COLUMN fail_reason TEXT;
                 PRAGMA user_version = 5;
                 COMMIT;",
            )?;
        }
        if version < 6 {
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE tasks ADD COLUMN start_at INTEGER;
                 ALTER TABLE tasks ADD COLUMN start_asked INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 6;
                 COMMIT;",
            )?;
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        Ok(Self { conn })
    }

    pub fn add(&self, title: &str, minutes: i64, must_do: bool, day: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO tasks (title, estimate_minutes, must_do, plan_date, sort_order, status)
             VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM tasks), 'planned')",
            params![title, minutes, must_do, day],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_must(&self, id: i64, must_do: bool) -> Result<()> {
        self.conn.execute("UPDATE tasks SET must_do = ?2 WHERE id = ?1", params![id, must_do])?;
        Ok(())
    }

    /// 시작하기로 한 시각을 정하거나 지운다. 시각이 바뀌면 그때 다시 알린다.
    pub fn set_start(&self, id: i64, at: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET start_asked = CASE WHEN start_at IS ?2 THEN start_asked ELSE 0 END, start_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        Ok(())
    }

    /// 시작 알림에 답했다고 남긴다. 시각을 바꾸지 않는 한 다시 알리지 않는다.
    pub fn set_start_asked(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE tasks SET start_asked = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// 할 날짜와 시작하기로 한 시각
    pub fn plan(&self, id: i64) -> Result<(String, Option<i64>)> {
        self.conn.query_row("SELECT plan_date, start_at FROM tasks WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    /// 시작하기로 한 시각이 된 오늘 일 가운데 가장 이른 것
    pub fn start_due(&self, day: &str, now: i64) -> Result<Option<StartDue>> {
        self.conn
            .query_row(
                "SELECT id, title, start_at FROM tasks
                 WHERE plan_date = ?1 AND status = 'planned' AND start_at <= ?2 AND start_asked = 0
                 ORDER BY start_at, sort_order LIMIT 1",
                params![day, now],
                |r| Ok(StartDue { id: r.get(0)?, title: r.get(1)?, start_at: r.get(2)? }),
            )
            .optional()
    }

    pub fn set_extended(&self, id: i64, minutes: i64) -> Result<()> {
        self.conn.execute("UPDATE tasks SET extended_minutes = ?2 WHERE id = ?1", [id, minutes])?;
        Ok(())
    }

    /// 오늘에서 뺀다. 지우지 않고 다음 날 가져올지 묻는다.
    pub fn postpone(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE tasks SET status = 'postponed' WHERE id = ?1 AND status = 'planned'", [id])?;
        Ok(())
    }

    /// 내가 정한 순서를 저장한다. 그날은 제안 규칙 대신 이 순서를 쓴다.
    pub fn save_order(&mut self, ids: &[i64], day: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let base: i64 = tx.query_row("SELECT COALESCE(MAX(sort_order), 0) FROM tasks", [], |r| r.get(0))?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute("UPDATE tasks SET sort_order = ?2 WHERE id = ?1", params![id, base + 1 + i as i64])?;
        }
        put_setting(&tx, "ordered_day", day)?;
        tx.commit()
    }

    pub fn user_ordered(&self, day: &str) -> Result<bool> {
        Ok(self.setting("ordered_day")?.as_deref() == Some(day))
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
            "SELECT {TASK}, {} FROM tasks t
             WHERE t.status = 'running' OR (t.plan_date = ?2 AND t.status IN ('planned','done','failed'))
             ORDER BY t.sort_order",
            worked()
        ))?;
        let rows = query.query_map(params![now, day], read_task)?;
        rows.collect()
    }

    /// 지난 날짜에 끝내지 못했거나 오늘에서 뺐던 일
    pub fn leftovers(&self, day: &str, now: i64) -> Result<Vec<Task>> {
        let mut query = self.conn.prepare(&format!(
            "SELECT {TASK}, {} FROM tasks t
             WHERE t.plan_date < ?2 AND t.status IN ('planned','postponed')
             ORDER BY t.plan_date, t.sort_order",
            worked()
        ))?;
        let rows = query.query_map(params![now, day], read_task)?;
        rows.collect()
    }

    /// day의 기록. from과 to는 그날의 시작과 끝(UTC 초)이다. 자정을 넘긴 구간은 시작한 날에 넣는다.
    pub fn record(&self, day: &str, from: i64, to: i64, now: i64) -> Result<Vec<RecordRow>> {
        let mut query = self.conn.prepare(&format!(
            "WITH x AS (
                 SELECT t.*, {worked} AS total,
                     (SELECT MIN(started_at) FROM sessions WHERE task_id = t.id AND started_at >= ?3 AND started_at < ?4) AS first_start,
                     -- 일하다 끝냈으면 그 구간을 시작한 때를 기준으로 날짜를 정한다.
                     COALESCE((SELECT MAX(started_at) FROM sessions WHERE task_id = t.id AND ended_at = t.finished_at),
                              t.finished_at) AS finish_day
                 FROM tasks t
             )
             SELECT id, title, estimate_minutes, extended_minutes, finished_at, total,
                 CASE
                     WHEN status = 'done' AND (finish_day IS NULL OR finish_day < ?4) THEN 'done'
                     WHEN status = 'failed' AND plan_date <= ?2 THEN 'failed'
                     WHEN status = 'running' AND ?1 < ?4 THEN 'running'
                     WHEN status = 'canceled' THEN 'deleted'
                     ELSE 'left'
                 END,
                 fail_reason
             FROM x
             WHERE first_start IS NOT NULL
                 OR (status = 'done' AND finish_day >= ?3 AND finish_day < ?4)
                 OR (status = 'done' AND finish_day IS NULL AND plan_date = ?2)
                 OR (status IN ('failed','planned','running','postponed') AND plan_date = ?2)
             ORDER BY COALESCE(first_start, CASE WHEN status = 'done' THEN finished_at END, 1 << 60), sort_order",
            worked = worked()
        ))?;
        let mut sessions = self.conn.prepare(&format!(
            "SELECT s.started_at, s.ended_at, {SPAN},
                 (SELECT COALESCE(SUM(b.ended_at - b.started_at), 0) FROM breaks b
                  WHERE b.session_id = s.id AND b.ended_at IS NOT NULL AND b.counted_as_work IS NULL),
                 s.stop_reason
             FROM sessions s WHERE s.task_id = ?2 AND s.started_at >= ?3 AND s.started_at < ?4 ORDER BY s.started_at"
        ))?;
        let mut rows = query.query(params![now, day, from, to])?;
        let mut result = Vec::new();
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let total: i64 = r.get(5)?;
            let mut row = RecordRow {
                id,
                fail_reason: r.get(7)?,
                title: r.get(1)?,
                estimate_minutes: r.get(2)?,
                extended_minutes: r.get(3)?,
                finished_at: r.get(4)?,
                status: r.get(6)?,
                worked_seconds: 0,
                unanswered_seconds: 0,
                spans: Vec::new(),
                left_minutes: 0,
            };
            if row.status != "done" && row.status != "failed" {
                row.finished_at = None;
            }
            if row.status != "failed" {
                row.fail_reason = None;
            }
            if row.status == "left" || row.status == "running" {
                row.left_minutes = (row.estimate_minutes + row.extended_minutes - total / 60).max(0);
            }
            let mut spans = sessions.query(params![now, id, from, to])?;
            while let Some(s) = spans.next()? {
                row.spans.push((s.get(0)?, s.get(1)?, s.get(4)?));
                row.worked_seconds += s.get::<_, i64>(2)?;
                row.unanswered_seconds += s.get::<_, i64>(3)?;
            }
            result.push(row);
        }
        Ok(result)
    }

    /// 고른 일만 오늘로 가져온다. 고르지 않은 일은 그대로 남아 다음 날 다시 묻는다.
    pub fn carry(&mut self, ids: &[i64], day: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE tasks SET plan_date = ?2, status = 'planned', carried = 1, start_at = NULL,
                     sort_order = (SELECT MAX(sort_order) + 1 FROM tasks)
                 WHERE id = ?1 AND plan_date < ?2 AND status IN ('planned','postponed')",
                params![id, day],
            )?;
        }
        put_setting(&tx, "carry_asked_day", day)?;
        tx.commit()
    }

    pub fn running(&self, now: i64) -> Result<Option<Running>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT s.id, t.id, t.title, {SPAN}, {}, t.estimate_minutes, t.extended_minutes,
                         (SELECT started_at FROM breaks WHERE session_id = s.id AND ended_at IS NULL),
                         (SELECT COALESCE(SUM(ended_at - started_at), 0) FROM breaks
                          WHERE session_id = s.id AND ended_at IS NOT NULL AND counted_as_work IS NULL)
                     FROM sessions s JOIN tasks t ON t.id = s.task_id WHERE s.ended_at IS NULL",
                    worked()
                ),
                [now],
                |r| {
                    Ok(Running {
                        session_id: r.get(0)?,
                        task_id: r.get(1)?,
                        title: r.get(2)?,
                        session_seconds: r.get(3)?,
                        worked_seconds: r.get(4)?,
                        estimate_minutes: r.get(5)?,
                        extended_minutes: r.get(6)?,
                        away_since: r.get(7)?,
                        unanswered_seconds: r.get(8)?,
                    })
                },
            )
            .optional()
    }

    /// 자리 비움을 시작한다. 구간 시작이나 앞선 자리 비움보다 앞으로 가지 않게 맞춘다.
    pub fn leave(&self, session_id: i64, at: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO breaks (session_id, started_at)
             SELECT s.id, MAX(?2, s.started_at, COALESCE((SELECT MAX(ended_at) FROM breaks WHERE session_id = s.id), 0))
             FROM sessions s WHERE s.id = ?1
                 AND NOT EXISTS (SELECT 1 FROM breaks WHERE session_id = s.id AND ended_at IS NULL)",
            [session_id, at],
        )?;
        Ok(())
    }

    pub fn come_back(&self, session_id: i64, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE breaks SET ended_at = MAX(started_at, ?2) WHERE session_id = ?1 AND ended_at IS NULL",
            [session_id, at],
        )?;
        Ok(())
    }

    /// 비운 동안 일했는지에 대한 답. 아직 답하지 않은 자리 비움에 모두 적용한다.
    pub fn answer_breaks(&self, session_id: i64, worked: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE breaks SET counted_as_work = ?2
             WHERE session_id = ?1 AND ended_at IS NOT NULL AND counted_as_work IS NULL",
            params![session_id, worked],
        )?;
        Ok(())
    }

    /// 다른 일을 하고 있었으면 그 일은 중단하고 새로 시작한다.
    pub fn start(&mut self, id: i64, now: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let status: String = tx.query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))?;
        if status == "planned" {
            close_open_session(&tx, now)?;
            tx.execute("INSERT INTO sessions (task_id, started_at) VALUES (?1, ?2)", [id, now])?;
            tx.execute("UPDATE tasks SET status = 'running', start_at = NULL WHERE id = ?1", [id])?;
        }
        tx.commit()
    }

    pub fn stop(&mut self, now: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        close_open_session(&tx, now)?;
        tx.commit()
    }

    /// 중단 사유. 비어 있으면 적지 않은 것으로 둔다.
    pub fn set_stop_reason(&self, session_id: i64, reason: &str) -> Result<()> {
        let reason = Some(reason.trim()).filter(|r| !r.is_empty());
        self.conn.execute("UPDATE sessions SET stop_reason = ?2 WHERE id = ?1", params![session_id, reason])?;
        Ok(())
    }

    pub fn set_fail_reason(&self, id: i64, reason: &str) -> Result<()> {
        self.conn.execute("UPDATE tasks SET fail_reason = ?2 WHERE id = ?1", params![id, reason.trim()])?;
        Ok(())
    }

    /// 할 일 이름과 전에 적은 못한 이유
    pub fn title_and_fail_reason(&self, id: i64) -> Result<(String, Option<String>)> {
        self.conn.query_row("SELECT title, fail_reason FROM tasks WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    pub fn complete(&mut self, id: i64, now: i64) -> Result<()> {
        self.finish(id, now, "done")
    }

    /// 못 했다고 기록한다. 다음 날 다시 묻지 않는다.
    pub fn fail(&mut self, id: i64, now: i64) -> Result<()> {
        self.finish(id, now, "failed")
    }

    /// 잘못 누른 완료나 못했음을 되돌린다. 일한 시간은 그대로 남고, 다시 시작하기 전까지 시간은 가지 않는다.
    pub fn undo_finish(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET status = 'planned', finished_at = NULL, fail_reason = NULL WHERE id = ?1 AND status IN ('done', 'failed')",
            [id],
        )?;
        Ok(())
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
        tx.execute("UPDATE tasks SET status = ?2, finished_at = ?3 WHERE id = ?1", params![id, status, now])?;
        tx.commit()
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        put_setting(&self.conn, key, value)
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

fn put_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

fn close_open_session(tx: &Transaction, now: i64) -> Result<()> {
    tx.execute("UPDATE tasks SET status = 'planned' WHERE status = 'running'", [])?;
    tx.execute("UPDATE breaks SET ended_at = MAX(started_at, ?1) WHERE ended_at IS NULL", [now])?;
    tx.execute("UPDATE sessions SET ended_at = MAX(started_at, ?1) WHERE ended_at IS NULL", [now])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "2026-12-28";

    fn store() -> Store {
        let s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        s.add("보고서", 40, false, DAY).unwrap();
        s.add("메일", 90, false, DAY).unwrap();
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
        assert_eq!((task(&s, 1, 500).status.as_str(), task(&s, 1, 500).worked_seconds), ("planned", 60));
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
            s.add("보고서", 40, false, DAY).unwrap();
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
    fn rest_is_excluded_and_work_is_included() {
        let mut s = store();
        s.start(1, 1000).unwrap();
        s.leave(1, 1600).unwrap();
        s.leave(1, 1700).unwrap();
        let r = s.running(2000).unwrap().unwrap();
        assert_eq!((r.session_seconds, r.away_since, r.unanswered_seconds), (600, Some(1600), 0));
        s.come_back(1, 2200).unwrap();
        // 미응답은 쉰 것으로 계산한다.
        let r = s.running(2300).unwrap().unwrap();
        assert_eq!((r.session_seconds, r.worked_seconds, r.away_since, r.unanswered_seconds), (700, 700, None, 600));
        s.answer_breaks(1, true).unwrap();
        assert_eq!(s.running(2300).unwrap().unwrap().worked_seconds, 1300);
        s.leave(1, 2300).unwrap();
        s.come_back(1, 2400).unwrap();
        s.answer_breaks(1, false).unwrap();
        let r = s.running(2500).unwrap().unwrap();
        assert_eq!((r.worked_seconds, r.unanswered_seconds), (1400, 0));
        s.stop(2500).unwrap();
        assert_eq!(task(&s, 1, 9999).worked_seconds, 1400);
    }

    #[test]
    fn stopping_while_away_ends_the_break_too() {
        let mut s = store();
        s.start(1, 1000).unwrap();
        s.leave(1, 500).unwrap();
        s.stop(2000).unwrap();
        assert_eq!(task(&s, 1, 9999).worked_seconds, 0);
        s.start(1, 3000).unwrap();
        assert_eq!(s.running(3100).unwrap().unwrap().away_since, None);
    }

    #[test]
    fn record_shows_times_and_status_of_each_day() {
        // 하루를 1000초로 줄여서 본다. 28일은 0~1000, 29일은 1000~2000.
        let next = "2026-12-29";
        let mut s = store();
        s.add("시작 없이 완료", 10, false, DAY).unwrap();
        s.add("못한 일", 10, false, DAY).unwrap();
        s.start(1, 100).unwrap();
        s.stop(200).unwrap();
        s.set_stop_reason(1, " 전화 옴 ").unwrap();
        s.start(2, 300).unwrap();
        s.leave(2, 350).unwrap();
        s.come_back(2, 400).unwrap();
        s.stop(450).unwrap();
        s.complete(3, 500).unwrap();
        s.fail(4, 1100).unwrap();
        s.set_fail_reason(4, " 시간이 없어서 ").unwrap();
        // 자정을 넘겨 끝낸 일은 시작한 날의 기록이다.
        s.start(1, 900).unwrap();
        s.complete(1, 1300).unwrap();

        let day = s.record(DAY, 0, 1000, 1500).unwrap();
        let brief: Vec<_> = day.iter().map(|r| (r.title.as_str(), r.status.as_str(), r.worked_seconds)).collect();
        assert_eq!(brief, [("보고서", "done", 500), ("메일", "left", 100), ("시작 없이 완료", "done", 0), ("못한 일", "failed", 0)]);
        assert_eq!(day[3].fail_reason.as_deref(), Some("시간이 없어서"));
        assert_eq!(day[0].spans, [(100, Some(200), Some("전화 옴".into())), (900, Some(1300), None)]);
        assert_eq!((day[0].finished_at, day[2].finished_at), (Some(1300), Some(500)));
        assert_eq!((day[1].unanswered_seconds, day[1].left_minutes), (50, 89));
        assert!(s.record(next, 1000, 2000, 1500).unwrap().is_empty());

        // 다음 날로 가져와 끝내면 28일에는 '남음', 29일에는 '완료'로 보인다.
        s.carry(&[2], next).unwrap();
        s.start(2, 1600).unwrap();
        assert_eq!(s.record(next, 1000, 2000, 1700).unwrap()[0].status, "running");
        s.complete(2, 1700).unwrap();
        assert_eq!(s.record(DAY, 0, 1000, 1800).unwrap()[1].status, "left");
        let later = s.record(next, 1000, 2000, 1800).unwrap();
        assert_eq!((later.len(), later[0].status.as_str(), later[0].worked_seconds), (1, "done", 100));
    }

    #[test]
    fn task_written_for_tomorrow_appears_on_that_day_only() {
        let next = "2026-12-29";
        let s = store();
        s.add("내일 일", 10, false, next).unwrap();
        let ids = |v: Vec<Task>| v.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(s.tasks(DAY, 0).unwrap()), [1, 2]);
        assert!(s.leftovers(DAY, 0).unwrap().is_empty());
        assert_eq!(s.record(DAY, 0, 1000, 10).unwrap().len(), 2);
        let tomorrow = s.tasks(next, 0).unwrap();
        assert!(!tomorrow[0].carried);
        assert_eq!(ids(tomorrow), [3]);
        // 그날 앱을 켜지 않았어도 잃어버리지 않는다.
        assert_eq!(ids(s.leftovers("2026-12-30", 0).unwrap()), [1, 2, 3]);
    }

    #[test]
    fn done_before_v3_without_a_time_shows_on_its_planned_day() {
        let mut s = store();
        s.complete(1, 500).unwrap();
        s.conn.execute("UPDATE tasks SET finished_at = NULL", []).unwrap();
        let row = &s.record(DAY, 0, 1000, 5000).unwrap()[0];
        assert_eq!((row.status.as_str(), row.finished_at), ("done", None));
    }

    #[test]
    fn failed_task_is_recorded_and_not_asked_again() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.fail(1, 60).unwrap();
        assert!(s.running(100).unwrap().is_none());
        assert_eq!((task(&s, 1, 100).status.as_str(), task(&s, 1, 100).worked_seconds), ("failed", 60));
        assert_eq!(s.leftovers("2026-12-29", 0).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn undo_brings_back_a_finished_task_with_its_time() {
        let mut s = store();
        s.start(1, 0).unwrap();
        s.complete(1, 60).unwrap();
        s.undo_finish(1).unwrap();
        assert!(s.running(100).unwrap().is_none());
        assert_eq!((task(&s, 1, 100).status.as_str(), task(&s, 1, 100).worked_seconds), ("planned", 60));
        s.start(1, 200).unwrap();
        s.undo_finish(1).unwrap();
        assert_eq!(task(&s, 1, 230).status, "running", "하는 중인 일은 건드리지 않는다");
        s.fail(1, 260).unwrap();
        s.set_fail_reason(1, "바빠서").unwrap();
        s.undo_finish(1).unwrap();
        assert_eq!(s.title_and_fail_reason(1).unwrap().1, None);
        assert_eq!((task(&s, 1, 300).status.as_str(), task(&s, 1, 300).worked_seconds), ("planned", 120));
        s.delete(1, 300).unwrap();
        s.undo_finish(1).unwrap();
        assert!(!s.tasks("2026-12-29", 300).unwrap().iter().any(|t| t.id == 1), "삭제한 일은 살아나지 않는다");
    }

    #[test]
    fn start_time_is_told_once_and_told_again_when_changed() {
        let mut s = store();
        let due = |s: &Store, now| s.start_due(DAY, now).unwrap().map(|d| d.id);
        s.set_start(1, Some(1000)).unwrap();
        assert!(task(&s, 1, 999).later && !task(&s, 1, 1000).later && !task(&s, 2, 0).later);
        assert_eq!((due(&s, 999), due(&s, 1000)), (None, Some(1)));
        assert_eq!(s.start_due("2026-12-29", 1000).unwrap(), None, "다른 날의 일은 알리지 않는다");
        s.set_start_asked(1).unwrap();
        s.set_start(1, Some(1000)).unwrap();
        assert_eq!(due(&s, 2000), None, "이름만 고치면 다시 알리지 않는다");
        s.set_start(1, Some(2600)).unwrap();
        assert_eq!((due(&s, 2599), due(&s, 2600)), (None, Some(1)));
        s.set_start(2, Some(2500)).unwrap();
        assert_eq!(due(&s, 3000), Some(2), "이른 것부터");
        s.start(2, 3000).unwrap();
        s.stop(3100).unwrap();
        assert_eq!((due(&s, 3200), task(&s, 2, 3200).start_at), (Some(1), None), "시작한 일은 시작 시각이 끝난다");
        s.complete(1, 3200).unwrap();
        assert_eq!(due(&s, 3300), None);
    }

    #[test]
    fn start_time_of_another_day_is_dropped_when_carried() {
        let mut s = store();
        s.set_start(1, Some(1000)).unwrap();
        s.carry(&[1], "2026-12-29").unwrap();
        assert_eq!(s.tasks("2026-12-29", 2000).unwrap()[0].start_at, None);
    }

    #[test]
    fn my_order_is_kept_for_that_day_only_and_new_tasks_go_last() {
        let mut s = store();
        s.save_order(&[2, 1], DAY).unwrap();
        s.add("새 일", 10, false, DAY).unwrap();
        assert_eq!(s.tasks(DAY, 0).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), [2, 1, 3]);
        assert!(s.user_ordered(DAY).unwrap());
        assert!(!s.user_ordered("2026-12-29").unwrap());
    }

    #[test]
    fn postponed_task_leaves_today_but_is_not_deleted() {
        let s = store();
        s.postpone(1).unwrap();
        assert_eq!(s.tasks(DAY, 0).unwrap().len(), 1);
        let status: String = s.conn.query_row("SELECT status FROM tasks WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(status, "postponed");
    }

    #[test]
    fn only_chosen_leftovers_come_to_today() {
        let next = "2026-12-29";
        let mut s = store();
        s.add("뺀 일", 10, false, DAY).unwrap();
        s.add("끝낸 일", 10, false, DAY).unwrap();
        s.postpone(3).unwrap();
        s.complete(4, 5).unwrap();
        let ids = |v: Vec<Task>| v.iter().map(|t| t.id).collect::<Vec<_>>();
        assert!(s.leftovers(DAY, 0).unwrap().is_empty());
        assert_eq!(ids(s.leftovers(next, 0).unwrap()), [1, 2, 3]);
        s.carry(&[1, 3, 4], next).unwrap();
        let today = s.tasks(next, 0).unwrap();
        assert!(today.iter().all(|t| t.carried && t.status == "planned"));
        assert_eq!(ids(today), [1, 3]);
        assert_eq!(ids(s.leftovers("2026-12-30", 0).unwrap()), [2, 1, 3]);
    }

    #[test]
    fn v1_data_is_backed_up_and_upgraded() {
        let dir = std::env::temp_dir().join(format!("mtm-upgrade-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, estimate_minutes INTEGER NOT NULL,
                     plan_date TEXT NOT NULL, sort_order INTEGER NOT NULL, status TEXT NOT NULL);
                 INSERT INTO tasks VALUES (1, '어제 적은 일', 40, '2026-12-28', 1, 'planned');",
            )
            .unwrap();
        for _ in 0..2 {
            let s = Store::open(&path).unwrap();
            assert_eq!(task(&s, 1, 0).title, "어제 적은 일");
        }
        assert!(dir.join("data-v1-backup.db").exists());
        assert!(!dir.join("data-v6-backup.db").exists());
        std::fs::remove_dir_all(&dir).unwrap();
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
