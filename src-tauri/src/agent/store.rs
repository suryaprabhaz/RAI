//! SQLite persistence for agent tasks, their event timeline and the audit log.

use super::{AgentEvent, AgentTask, AuditEntry};
use chrono::Utc;
use rusqlite::{params, Connection};
use std::fs;
use std::path::{Path, PathBuf};

fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("rai.sqlite3")
}

fn open(data_dir: &Path) -> Result<Connection, String> {
    let connection = Connection::open(db_path(data_dir)).map_err(|e| e.to_string())?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    connection
        .execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(|e| e.to_string())?;
    Ok(connection)
}

/// Creates the agent tables if they do not exist yet. Safe to call repeatedly.
pub fn init(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let connection = open(data_dir)?;
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS agent_tasks (
                id TEXT PRIMARY KEY,
                goal TEXT NOT NULL,
                status TEXT NOT NULL,
                answer TEXT,
                error TEXT,
                provider TEXT NOT NULL DEFAULT '',
                model TEXT NOT NULL DEFAULT '',
                steps INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                finished_at TEXT
             );
             CREATE TABLE IF NOT EXISTS agent_events (
                task_id TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
                seq INTEGER NOT NULL,
                kind TEXT NOT NULL,
                label TEXT NOT NULL,
                detail TEXT,
                state TEXT,
                step INTEGER NOT NULL DEFAULT 0,
                data TEXT,
                created_at TEXT NOT NULL,
                PRIMARY KEY (task_id, seq)
             );
             CREATE TABLE IF NOT EXISTS agent_audit (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT,
                tool TEXT NOT NULL,
                summary TEXT NOT NULL,
                risk TEXT NOT NULL,
                decision TEXT NOT NULL,
                detail TEXT,
                created_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_agent_tasks_created ON agent_tasks(created_at DESC);
             CREATE INDEX IF NOT EXISTS idx_agent_audit_created ON agent_audit(created_at DESC);",
        )
        .map_err(|e| e.to_string())
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

pub fn insert_task(data_dir: &Path, task: &AgentTask) -> Result<(), String> {
    let connection = open(data_dir)?;
    connection
        .execute(
            "INSERT INTO agent_tasks
             (id, goal, status, answer, error, provider, model, steps, created_at, updated_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                task.id,
                task.goal,
                task.status,
                task.answer,
                task.error,
                task.provider,
                task.model,
                task.steps,
                task.created_at,
                task.updated_at,
                task.finished_at
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Updates the mutable fields of a task. `finished` stamps `finished_at`.
pub fn update_task(
    data_dir: &Path,
    id: &str,
    status: &str,
    answer: Option<&str>,
    error: Option<&str>,
    steps: u32,
    finished: bool,
) -> Result<(), String> {
    let connection = open(data_dir)?;
    let timestamp = now();
    connection
        .execute(
            "UPDATE agent_tasks
             SET status=?2, answer=COALESCE(?3, answer), error=?4, steps=?5, updated_at=?6,
                 finished_at=CASE WHEN ?7 THEN ?6 ELSE finished_at END
             WHERE id=?1",
            params![id, status, answer, error, steps, timestamp, finished],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn append_event(data_dir: &Path, event: &AgentEvent) -> Result<(), String> {
    let connection = open(data_dir)?;
    let data = event.data.as_ref().map(|value| value.to_string());
    connection
        .execute(
            "INSERT OR REPLACE INTO agent_events
             (task_id, seq, kind, label, detail, state, step, data, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                event.task_id,
                event.seq,
                event.kind,
                event.label,
                event.detail,
                event.state,
                event.step,
                data,
                event.at
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn task_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentTask> {
    Ok(AgentTask {
        id: row.get(0)?,
        goal: row.get(1)?,
        status: row.get(2)?,
        answer: row.get(3)?,
        error: row.get(4)?,
        provider: row.get(5)?,
        model: row.get(6)?,
        steps: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        finished_at: row.get(10)?,
    })
}

pub fn list_tasks(data_dir: &Path, limit: u32) -> Result<Vec<AgentTask>, String> {
    let connection = open(data_dir)?;
    let mut statement = connection
        .prepare(
            "SELECT id, goal, status, answer, error, provider, model, steps, created_at, updated_at, finished_at
             FROM agent_tasks ORDER BY created_at DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(params![limit.clamp(1, 200)], task_from_row)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn get_task(data_dir: &Path, id: &str) -> Result<Option<AgentTask>, String> {
    let connection = open(data_dir)?;
    let mut statement = connection
        .prepare(
            "SELECT id, goal, status, answer, error, provider, model, steps, created_at, updated_at, finished_at
             FROM agent_tasks WHERE id=?1",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = statement.query_map(params![id], task_from_row).map_err(|e| e.to_string())?;
    match rows.next() {
        Some(row) => Ok(Some(row.map_err(|e| e.to_string())?)),
        None => Ok(None),
    }
}

pub fn list_events(data_dir: &Path, task_id: &str) -> Result<Vec<AgentEvent>, String> {
    let connection = open(data_dir)?;
    let mut statement = connection
        .prepare(
            "SELECT task_id, seq, kind, label, detail, state, step, data, created_at
             FROM agent_events WHERE task_id=?1 ORDER BY seq",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(params![task_id], |row| {
            let data: Option<String> = row.get(7)?;
            Ok(AgentEvent {
                task_id: row.get(0)?,
                seq: row.get(1)?,
                kind: row.get(2)?,
                label: row.get(3)?,
                detail: row.get(4)?,
                state: row.get(5)?,
                step: row.get(6)?,
                data: data.and_then(|text| serde_json::from_str(&text).ok()),
                at: row.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn delete_task(data_dir: &Path, id: &str) -> Result<(), String> {
    let connection = open(data_dir)?;
    connection
        .execute("DELETE FROM agent_tasks WHERE id=?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Removes finished task history (events cascade) but keeps the audit trail.
pub fn clear_tasks(data_dir: &Path) -> Result<(), String> {
    let connection = open(data_dir)?;
    connection
        .execute_batch("DELETE FROM agent_tasks;")
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Tasks left in a non-terminal state by a previous run (crash, forced quit)
/// can never resume, so mark them cancelled at startup instead of showing them
/// as permanently "running".
pub fn mark_interrupted(data_dir: &Path) -> Result<(), String> {
    let connection = open(data_dir)?;
    connection
        .execute(
            "UPDATE agent_tasks
             SET status = 'cancelled',
                 error = COALESCE(error, 'RAI closed before this task finished.'),
                 finished_at = COALESCE(finished_at, ?1),
                 updated_at = ?1
             WHERE status IN ('queued', 'running')",
            params![now()],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn insert_audit(
    data_dir: &Path,
    task_id: Option<&str>,
    tool: &str,
    summary: &str,
    risk: &str,
    decision: &str,
    detail: Option<&str>,
) -> Result<(), String> {
    let connection = open(data_dir)?;
    connection
        .execute(
            "INSERT INTO agent_audit (task_id, tool, summary, risk, decision, detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![task_id, tool, summary, risk, decision, detail, now()],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn list_audit(data_dir: &Path, limit: u32) -> Result<Vec<AuditEntry>, String> {
    let connection = open(data_dir)?;
    let mut statement = connection
        .prepare(
            "SELECT id, task_id, tool, summary, risk, decision, detail, created_at
             FROM agent_audit ORDER BY id DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(params![limit.clamp(1, 500)], |row| {
            Ok(AuditEntry {
                id: row.get(0)?,
                task_id: row.get(1)?,
                tool: row.get(2)?,
                summary: row.get(3)?,
                risk: row.get(4)?,
                decision: row.get(5)?,
                detail: row.get(6)?,
                created_at: row.get(7)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rai-agent-store-{}", uuid::Uuid::new_v4()));
        init(&dir).unwrap();
        dir
    }

    fn sample_task() -> AgentTask {
        let timestamp = now();
        AgentTask {
            id: "task-1".into(),
            goal: "Open Notepad".into(),
            status: "running".into(),
            answer: None,
            error: None,
            provider: "gemini".into(),
            model: "gemini-test".into(),
            steps: 0,
            created_at: timestamp.clone(),
            updated_at: timestamp,
            finished_at: None,
        }
    }

    #[test]
    fn tasks_events_and_audit_round_trip() {
        let dir = temp_dir();
        let task = sample_task();
        insert_task(&dir, &task).unwrap();
        let event = AgentEvent {
            task_id: task.id.clone(),
            seq: 1,
            kind: "status".into(),
            label: "Thinking".into(),
            detail: None,
            state: Some("running".into()),
            step: 1,
            data: Some(json!({ "k": "v" })),
            at: now(),
        };
        append_event(&dir, &event).unwrap();
        update_task(&dir, &task.id, "done", Some("All done"), None, 3, true).unwrap();
        insert_audit(&dir, Some(&task.id), "click", "Click at (1, 2)", "consequential", "approved", None)
            .unwrap();

        let tasks = list_tasks(&dir, 10).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].status, "done");
        assert_eq!(tasks[0].answer.as_deref(), Some("All done"));
        assert!(tasks[0].finished_at.is_some());

        let events = list_events(&dir, &task.id).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, Some(json!({ "k": "v" })));

        let audit = list_audit(&dir, 10).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].decision, "approved");

        // Deleting a task cascades to its events but keeps the audit log.
        delete_task(&dir, &task.id).unwrap();
        assert!(list_tasks(&dir, 10).unwrap().is_empty());
        assert!(list_events(&dir, &task.id).unwrap().is_empty());
        assert_eq!(list_audit(&dir, 10).unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
