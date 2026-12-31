use anyhow::{Context, Result};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventActive {
    pub event_id: i32,
    pub event_type: i32,
    pub start_at: i64,
    pub expired_at: i64,
    pub result_at: i64,
    pub end_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventScheduled {
    pub event_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledTask {
    pub time: i64,
    pub task_name: String,
    pub priority: i32,
    pub params: String,
}

pub struct ServerStateStore {
    conn: Mutex<Connection>,
}

impl ServerStateStore {
    pub fn open(db_path: &Path, reset: bool) -> Result<Self> {
        if reset && db_path.exists() {
            fs::remove_file(db_path)?;
        }
        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open serverstate DB {}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS s_event_active (
                 event_id INTEGER PRIMARY KEY,
                 event_type INTEGER NOT NULL,
                 start_at INTEGER NOT NULL,
                 expired_at INTEGER NOT NULL,
                 result_at INTEGER NOT NULL,
                 end_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_event_scheduled (
                 event_id INTEGER PRIMARY KEY
             );
             CREATE TABLE IF NOT EXISTS s_scheduled_task (
                 time INTEGER NOT NULL,
                 task_name TEXT NOT NULL,
                 priority INTEGER NOT NULL,
                 params TEXT NOT NULL
             );",
        )?;

        let count: i64 = conn.query_row("SELECT COUNT(*) FROM s_scheduled_task", [], |r| r.get(0))?;
        if count == 0 {
            conn.execute(
                "INSERT INTO s_scheduled_task (time, task_name, priority, params) VALUES (0, 'event_auto_scheduler', 0, '')",
                [],
            )?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn active_events(&self) -> Result<Vec<EventActive>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT event_id, event_type, start_at, expired_at, result_at, end_at FROM s_event_active",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map([], |row| {
            Ok(EventActive {
                event_id: row.get(0)?,
                event_type: row.get(1)?,
                start_at: row.get(2)?,
                expired_at: row.get(3)?,
                result_at: row.get(4)?,
                end_at: row.get(5)?,
            })
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn scheduled_tasks(&self) -> Result<Vec<ScheduledTask>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT time, task_name, priority, params FROM s_scheduled_task ORDER BY time, priority",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map([], |row| {
            Ok(ScheduledTask {
                time: row.get(0)?,
                task_name: row.get(1)?,
                priority: row.get(2)?,
                params: row.get(3)?,
            })
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn add_scheduled_task(&self, task: &ScheduledTask) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO s_scheduled_task (time, task_name, priority, params) VALUES (?1, ?2, ?3, ?4)",
            params![task.time, task.task_name, task.priority, task.params],
        )?;
        Ok(())
    }

    /// Atomically pops and returns the earliest due scheduled task (`time <= now`) ordered by `(time, priority)`.
    pub fn pop_next_due_task(&self, now: i64) -> Result<Option<ScheduledTask>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let row: Option<(i64, i64, String, i32, String)> = {
            let mut stmt = tx.prepare(
                "SELECT rowid, time, task_name, priority, params \
                 FROM s_scheduled_task \
                 WHERE time <= ?1 \
                 ORDER BY time ASC, priority ASC, rowid ASC \
                 LIMIT 1",
            )?;
            let mut rows = stmt.query_map([now], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            match rows.next() {
                Some(res) => Some(res?),
                None => None,
            }
        };
        if let Some((rowid, time, task_name, priority, params)) = row {
            tx.execute("DELETE FROM s_scheduled_task WHERE rowid = ?1", [rowid])?;
            tx.commit()?;
            Ok(Some(ScheduledTask {
                time,
                task_name,
                priority,
                params,
            }))
        } else {
            tx.commit()?;
            Ok(None)
        }
    }

    pub fn replace_active_event(&self, ev: &EventActive) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM s_event_active", [])?;
        tx.execute(
            "INSERT INTO s_event_active (event_id, event_type, start_at, expired_at, result_at, end_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                ev.event_id,
                ev.event_type,
                ev.start_at,
                ev.expired_at,
                ev.result_at,
                ev.end_at
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn pop_next_scheduled_event_id(&self) -> Result<Option<i32>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let row: Option<(i64, i32)> = {
            let mut stmt = tx.prepare(
                "SELECT rowid, event_id FROM s_event_scheduled ORDER BY rowid ASC LIMIT 1",
            )?;
            let mut rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            match rows.next() {
                Some(res) => Some(res?),
                None => None,
            }
        };
        if let Some((rowid, event_id)) = row {
            tx.execute("DELETE FROM s_event_scheduled WHERE rowid = ?1", [rowid])?;
            tx.commit()?;
            Ok(Some(event_id))
        } else {
            tx.commit()?;
            Ok(None)
        }
    }
}
