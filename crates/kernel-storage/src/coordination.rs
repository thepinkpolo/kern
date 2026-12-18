use std::collections::HashSet;

use rusqlite::{params, OptionalExtension, Row};

use kernel_core::ids::{new_id, now_rfc3339, timestamp_after_seconds};
use kernel_core::models::{
    Lock, LockMode, Message, MessageKind, NewTask, Task, TaskPriority, TaskStatus,
};
use kernel_core::{KernelError, Result};

use crate::{map_sqlite, parse_enum, parse_string_vec, Store};

const TASK_COLUMNS: &str = "id, title, description, status, priority, owner_session, created_by, files, evidence, created_at, updated_at, completed_at";
const LOCK_COLUMNS: &str =
    "resource, session_id, mode, reason, acquired_at, expires_at, heartbeat_at";
const MESSAGE_COLUMNS: &str =
    "id, from_session, to_session, task_id, kind, body, created_at, read_at";

#[derive(Debug, Clone, Default)]
pub struct TaskFilter {
    pub status: Option<TaskStatus>,
    pub owner: Option<String>,
    /// Include done and abandoned tasks. Defaults to `true` for listings.
    pub include_terminal: bool,
}

fn row_to_task_base(row: &Row<'_>) -> rusqlite::Result<Task> {
    let files: String = row.get(7)?;
    Ok(Task {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        status: parse_enum(row.get::<_, String>(3)?, "task status")?,
        priority: parse_enum(row.get::<_, String>(4)?, "task priority")?,
        owner_session: row.get(5)?,
        created_by: row.get(6)?,
        files: parse_string_vec(files)?,
        evidence: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        completed_at: row.get(11)?,
        dependencies: Vec::new(),
    })
}

fn row_to_lock(row: &Row<'_>) -> rusqlite::Result<Lock> {
    Ok(Lock {
        resource: row.get(0)?,
        session_id: row.get(1)?,
        mode: parse_enum(row.get::<_, String>(2)?, "lock mode")?,
        reason: row.get(3)?,
        acquired_at: row.get(4)?,
        expires_at: row.get(5)?,
        heartbeat_at: row.get(6)?,
    })
}

fn row_to_message(row: &Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        from_session: row.get(1)?,
        to_session: row.get(2)?,
        task_id: row.get(3)?,
        kind: parse_enum(row.get::<_, String>(4)?, "message kind")?,
        body: row.get(5)?,
        created_at: row.get(6)?,
        read_at: row.get(7)?,
    })
}

fn normalize_title(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Store {
    // ------------------------------------------------------------------
    // Tasks
    // ------------------------------------------------------------------

    /// Create a task and its dependencies atomically.
    pub fn create_task(&mut self, input: &NewTask) -> Result<Task> {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(KernelError::InvalidInput(
                "task title must not be empty".into(),
            ));
        }
        let id = new_id("task");
        let now = now_rfc3339();
        let files: Vec<String> = input
            .files
            .iter()
            .map(|f| kernel_core::action::normalize_rel_path(f))
            .filter(|f| !f.is_empty())
            .collect();
        let mut deps: Vec<String> = Vec::new();
        for dep in &input.dependencies {
            if dep == &id {
                return Err(KernelError::InvalidInput(
                    "a task cannot depend on itself".into(),
                ));
            }
            if !deps.contains(dep) {
                deps.push(dep.clone());
            }
        }
        let tx = self.conn.transaction().map_err(map_sqlite)?;
        for dep in &deps {
            let exists: Option<i64> = tx
                .query_row("SELECT 1 FROM tasks WHERE id = ?1", [dep], |row| row.get(0))
                .optional()
                .map_err(map_sqlite)?;
            if exists.is_none() {
                return Err(KernelError::NotFound(format!("dependency task `{dep}`")));
            }
        }
        tx.execute(
            "INSERT INTO tasks (id, title, description, status, priority, owner_session, created_by, files, evidence, created_at, updated_at, completed_at)
             VALUES (?1,?2,?3,'open',?4,NULL,?5,?6,NULL,?7,?7,NULL)",
            params![
                id,
                title,
                input.description,
                input.priority.as_str(),
                input.created_by,
                serde_json::to_string(&files)?,
                now,
            ],
        )
        .map_err(map_sqlite)?;
        for dep in &deps {
            tx.execute(
                "INSERT INTO task_dependencies (task_id, depends_on) VALUES (?1, ?2)",
                params![id, dep],
            )
            .map_err(map_sqlite)?;
        }
        tx.commit().map_err(map_sqlite)?;
        self.get_task(&id)?
            .ok_or_else(|| KernelError::Storage("inserted task disappeared".into()))
    }

    fn load_task_dependencies(&self, task_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT depends_on FROM task_dependencies WHERE task_id = ?1 ORDER BY depends_on",
            )
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([task_id], |row| row.get(0))
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    pub fn get_task(&self, id: &str) -> Result<Option<Task>> {
        let mut task = self
            .conn
            .query_row(
                &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
                [id],
                row_to_task_base,
            )
            .optional()
            .map_err(map_sqlite)?;
        if let Some(task) = task.as_mut() {
            task.dependencies = self.load_task_dependencies(&task.id)?;
        }
        Ok(task)
    }

    pub fn list_tasks(&self, filter: &TaskFilter, limit: usize) -> Result<Vec<Task>> {
        let mut sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(status) = filter.status {
            values.push(status.as_str().to_string().into());
            sql.push_str(&format!(" AND status = ?{}", values.len()));
        } else if !filter.include_terminal {
            sql.push_str(" AND status NOT IN ('done','abandoned')");
        }
        if let Some(owner) = &filter.owner {
            values.push(owner.clone().into());
            sql.push_str(&format!(" AND owner_session = ?{}", values.len()));
        }
        sql.push_str(
            " ORDER BY CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END, updated_at DESC, id ASC",
        );
        sql.push_str(&format!(" LIMIT {limit}"));
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), row_to_task_base)
            .map_err(map_sqlite)?;
        let mut tasks = Vec::new();
        for row in rows {
            let mut task = row.map_err(map_sqlite)?;
            task.dependencies = self.load_task_dependencies(&task.id)?;
            tasks.push(task);
        }
        Ok(tasks)
    }

    /// Find a non-terminal task with the same normalized title.
    pub fn find_active_by_title(&self, title: &str) -> Result<Option<Task>> {
        let normalized = normalize_title(title);
        let tasks = self.list_tasks(
            &TaskFilter {
                include_terminal: false,
                ..TaskFilter::default()
            },
            500,
        )?;
        Ok(tasks
            .into_iter()
            .find(|task| normalize_title(&task.title) == normalized))
    }

    /// Non-terminal tasks that declare any of the given files.
    pub fn find_overlapping_tasks(
        &self,
        files: &[String],
        exclude_id: Option<&str>,
    ) -> Result<Vec<Task>> {
        let wanted: HashSet<String> = files
            .iter()
            .map(|f| kernel_core::action::normalize_rel_path(f))
            .filter(|f| !f.is_empty())
            .collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let tasks = self.list_tasks(
            &TaskFilter {
                include_terminal: false,
                ..TaskFilter::default()
            },
            500,
        )?;
        Ok(tasks
            .into_iter()
            .filter(|task| Some(task.id.as_str()) != exclude_id)
            .filter(|task| task.files.iter().any(|file| wanted.contains(file)))
            .collect())
    }

    /// Claim a task for a session. Fails when another session owns it.
    ///
    /// The transition is a single conditional UPDATE so two concurrent
    /// claimants can never both succeed.
    pub fn claim_task(&self, id: &str, session_id: &str) -> Result<Task> {
        let changed = self
            .conn
            .execute(
                "UPDATE tasks
                 SET owner_session = ?2,
                     status = CASE WHEN status = 'open' THEN 'in_progress' ELSE status END,
                     updated_at = ?3
                 WHERE id = ?1
                   AND status NOT IN ('done', 'abandoned')
                   AND (owner_session IS NULL OR owner_session = ?2)",
                params![id, session_id, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = self
                .get_task(id)?
                .ok_or_else(|| KernelError::NotFound(format!("task `{id}`")))?;
            if task.status.is_terminal() {
                return Err(KernelError::Conflict(format!(
                    "task `{id}` is already {}",
                    task.status
                )));
            }
            if let Some(owner) = &task.owner_session {
                if owner != session_id {
                    return Err(KernelError::Conflict(format!(
                        "task `{id}` is already owned by session `{owner}`"
                    )));
                }
            }
            return Err(KernelError::Conflict(format!(
                "task `{id}` could not be claimed; state changed concurrently"
            )));
        }
        self.get_task(id)?
            .ok_or_else(|| KernelError::Storage("claimed task disappeared".into()))
    }

    /// Release ownership of a task back to the pool.
    pub fn release_task(&self, id: &str, session_id: &str) -> Result<Task> {
        let changed = self
            .conn
            .execute(
                "UPDATE tasks
                 SET owner_session = NULL, status = 'open', updated_at = ?3
                 WHERE id = ?1
                   AND status NOT IN ('done', 'abandoned')
                   AND owner_session = ?2",
                params![id, session_id, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = self
                .get_task(id)?
                .ok_or_else(|| KernelError::NotFound(format!("task `{id}`")))?;
            if task.status.is_terminal() {
                return Err(KernelError::Conflict(format!(
                    "task `{id}` is {} and cannot be released",
                    task.status
                )));
            }
            match &task.owner_session {
                None => return Ok(task),
                Some(owner) => {
                    return Err(KernelError::Conflict(format!(
                        "task `{id}` is owned by session `{owner}`, not `{session_id}`"
                    )))
                }
            }
        }
        self.get_task(id)?
            .ok_or_else(|| KernelError::Storage("released task disappeared".into()))
    }

    /// Unfinished dependencies blocking a task.
    pub fn task_blockers(&self, id: &str) -> Result<Vec<Task>> {
        let task = self
            .get_task(id)?
            .ok_or_else(|| KernelError::NotFound(format!("task `{id}`")))?;
        let mut blockers = Vec::new();
        for dep in &task.dependencies {
            if let Some(dep_task) = self.get_task(dep)? {
                if !dep_task.status.is_terminal() {
                    blockers.push(dep_task);
                }
            }
        }
        Ok(blockers)
    }

    /// Update mutable task fields (description, priority, files).
    pub fn update_task(
        &self,
        id: &str,
        description: Option<&str>,
        priority: Option<TaskPriority>,
        files: Option<&[String]>,
    ) -> Result<Task> {
        let files_json = match files {
            Some(files) => {
                let normalized: Vec<String> = files
                    .iter()
                    .map(|f| kernel_core::action::normalize_rel_path(f))
                    .filter(|f| !f.is_empty())
                    .collect();
                Some(serde_json::to_string(&normalized)?)
            }
            None => None,
        };
        let changed = self
            .conn
            .execute(
                "UPDATE tasks
                 SET description = COALESCE(?2, description),
                     priority = COALESCE(?3, priority),
                     files = COALESCE(?4, files),
                     updated_at = ?5
                 WHERE id = ?1 AND status NOT IN ('done', 'abandoned')",
                params![
                    id,
                    description,
                    priority.map(|p| p.as_str()),
                    files_json,
                    now_rfc3339()
                ],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = self
                .get_task(id)?
                .ok_or_else(|| KernelError::NotFound(format!("task `{id}`")))?;
            return Err(KernelError::Conflict(format!(
                "task `{id}` is {} and cannot be edited",
                task.status
            )));
        }
        self.get_task(id)?
            .ok_or_else(|| KernelError::Storage("updated task disappeared".into()))
    }

    /// Transition a task to a non-terminal status (open, in_progress, blocked,
    /// abandoned), enforcing ownership when an actor is supplied.
    pub fn set_task_status(
        &self,
        id: &str,
        status: TaskStatus,
        actor_session: Option<&str>,
        note: Option<&str>,
    ) -> Result<Task> {
        if status == TaskStatus::Done {
            return Err(KernelError::InvalidInput(
                "use complete_task to mark a task done with evidence".into(),
            ));
        }
        let changed = self
            .conn
            .execute(
                "UPDATE tasks
                 SET status = ?2, evidence = COALESCE(?3, evidence), updated_at = ?4
                 WHERE id = ?1
                   AND status NOT IN ('done', 'abandoned')
                   AND (?5 IS NULL OR owner_session IS NULL OR owner_session = ?5)",
                params![id, status.as_str(), note, now_rfc3339(), actor_session],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = self
                .get_task(id)?
                .ok_or_else(|| KernelError::NotFound(format!("task `{id}`")))?;
            if task.status.is_terminal() {
                return Err(KernelError::Conflict(format!(
                    "task `{id}` is {} and cannot change status",
                    task.status
                )));
            }
            if let (Some(owner), Some(actor)) = (&task.owner_session, actor_session) {
                if owner != actor {
                    return Err(KernelError::Conflict(format!(
                        "task `{id}` is owned by session `{owner}`, not `{actor}`"
                    )));
                }
            }
            return Err(KernelError::Conflict(format!(
                "task `{id}` state changed concurrently"
            )));
        }
        self.get_task(id)?
            .ok_or_else(|| KernelError::Storage("updated task disappeared".into()))
    }

    /// Mark a task done. Requires non-empty completion evidence and no
    /// unfinished dependencies.
    pub fn complete_task(
        &self,
        id: &str,
        actor_session: Option<&str>,
        evidence: &str,
    ) -> Result<Task> {
        let evidence = evidence.trim();
        if evidence.is_empty() {
            return Err(KernelError::InvalidInput(
                "completion evidence must not be empty".into(),
            ));
        }
        let now = now_rfc3339();
        // Single conditional UPDATE: enforces ownership and checks unfinished
        // dependencies atomically (no read-then-write window).
        let changed = self
            .conn
            .execute(
                "UPDATE tasks
                 SET status = 'done', evidence = ?2, updated_at = ?3, completed_at = ?3
                 WHERE id = ?1
                   AND status NOT IN ('done', 'abandoned')
                   AND (owner_session IS NULL OR (?4 IS NOT NULL AND owner_session = ?4))
                   AND NOT EXISTS (
                       SELECT 1 FROM task_dependencies d
                       JOIN tasks dep ON dep.id = d.depends_on
                       WHERE d.task_id = ?1
                         AND dep.status NOT IN ('done', 'abandoned')
                   )",
                params![id, evidence, now, actor_session],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = self
                .get_task(id)?
                .ok_or_else(|| KernelError::NotFound(format!("task `{id}`")))?;
            if task.status == TaskStatus::Done {
                return Ok(task);
            }
            if task.status == TaskStatus::Abandoned {
                return Err(KernelError::Conflict(format!(
                    "task `{id}` is abandoned and cannot be completed"
                )));
            }
            match (&task.owner_session, actor_session) {
                (Some(owner), Some(actor)) if owner != actor => {
                    return Err(KernelError::Conflict(format!(
                        "task `{id}` is owned by session `{owner}`, not `{actor}`"
                    )));
                }
                (Some(owner), None) => {
                    return Err(KernelError::Conflict(format!(
                        "task `{id}` is owned by session `{owner}`; pass a matching session or release it first"
                    )));
                }
                _ => {}
            }
            let blockers = self.task_blockers(id)?;
            if !blockers.is_empty() {
                let list: Vec<String> = blockers
                    .iter()
                    .map(|t| format!("{} ({})", t.id, t.status))
                    .collect();
                return Err(KernelError::Conflict(format!(
                    "task `{id}` has unfinished dependencies: {}",
                    list.join(", ")
                )));
            }
            return Err(KernelError::Conflict(format!(
                "task `{id}` state changed concurrently"
            )));
        }
        self.get_task(id)?
            .ok_or_else(|| KernelError::Storage("completed task disappeared".into()))
    }

    /// Atomically transfer task ownership from one session to another and
    /// append the handoff message inside one immediate transaction.
    pub fn transfer_task_with_message(
        &mut self,
        id: &str,
        from_session: &str,
        to_session: &str,
        body: &str,
    ) -> Result<(Task, Message)> {
        let now = now_rfc3339();
        let tx = self.conn.transaction().map_err(map_sqlite)?;
        let target_active: Option<String> = tx
            .query_row(
                "SELECT status FROM sessions WHERE id = ?1",
                [to_session],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite)?;
        match target_active.as_deref() {
            None => return Err(KernelError::NotFound(format!("session `{to_session}`"))),
            Some("active") => {}
            Some(_) => {
                return Err(KernelError::Conflict(format!(
                    "target session `{to_session}` is ended and cannot receive a handoff"
                )))
            }
        }
        let changed = tx
            .execute(
                "UPDATE tasks
                 SET owner_session = ?3,
                     status = CASE WHEN status = 'open' THEN 'in_progress' ELSE status END,
                     updated_at = ?4
                 WHERE id = ?1
                   AND owner_session = ?2
                   AND status NOT IN ('done', 'abandoned')",
                params![id, from_session, to_session, now],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let existing: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT status, owner_session FROM tasks WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(map_sqlite)?;
            return match existing {
                None => Err(KernelError::NotFound(format!("task `{id}`"))),
                Some((status, _)) if status == "done" || status == "abandoned" => {
                    Err(KernelError::Conflict(format!(
                        "task `{id}` is {status} and cannot be handed off"
                    )))
                }
                Some((_, owner)) => Err(KernelError::Conflict(format!(
                    "task `{id}` is owned by `{}`, not `{from_session}`",
                    owner.as_deref().unwrap_or("nobody")
                ))),
            };
        }
        let message_id = new_id("msg");
        tx.execute(
            "INSERT INTO messages (id, from_session, to_session, task_id, kind, body, created_at, read_at)
             VALUES (?1, ?2, ?3, ?4, 'handoff', ?5, ?6, NULL)",
            params![message_id, from_session, to_session, id, body, now],
        )
        .map_err(map_sqlite)?;
        let task = tx
            .query_row(
                &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
                [id],
                row_to_task_base,
            )
            .map_err(map_sqlite)?;
        let message = tx
            .query_row(
                &format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = ?1"),
                [&message_id],
                row_to_message,
            )
            .map_err(map_sqlite)?;
        tx.commit().map_err(map_sqlite)?;
        let mut task = task;
        task.dependencies = self.load_task_dependencies(&task.id)?;
        Ok((task, message))
    }

    pub fn add_task_dependency(&self, task_id: &str, depends_on: &str) -> Result<Task> {
        if task_id == depends_on {
            return Err(KernelError::InvalidInput(
                "a task cannot depend on itself".into(),
            ));
        }
        for (id, label) in [(task_id, "task"), (depends_on, "dependency task")] {
            if self.get_task(id)?.is_none() {
                return Err(KernelError::NotFound(format!("{label} `{id}`")));
            }
        }
        if self.reaches(depends_on, task_id)? {
            return Err(KernelError::Conflict(format!(
                "adding dependency {task_id} -> {depends_on} would create a cycle"
            )));
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO task_dependencies (task_id, depends_on) VALUES (?1, ?2)",
                params![task_id, depends_on],
            )
            .map_err(map_sqlite)?;
        self.conn
            .execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![task_id, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        self.get_task(task_id)?
            .ok_or_else(|| KernelError::Storage("task disappeared".into()))
    }

    pub fn remove_task_dependency(&self, task_id: &str, depends_on: &str) -> Result<Task> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM task_dependencies WHERE task_id = ?1 AND depends_on = ?2",
                params![task_id, depends_on],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            return Err(KernelError::NotFound(format!(
                "dependency {task_id} -> {depends_on}"
            )));
        }
        self.conn
            .execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![task_id, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        self.get_task(task_id)?
            .ok_or_else(|| KernelError::Storage("task disappeared".into()))
    }

    /// Depth-first search: does `from` transitively depend on `target`?
    fn reaches(&self, from: &str, target: &str) -> Result<bool> {
        let mut stack = vec![from.to_string()];
        let mut seen = HashSet::new();
        while let Some(current) = stack.pop() {
            if current == target {
                return Ok(true);
            }
            if !seen.insert(current.clone()) {
                continue;
            }
            for dep in self.load_task_dependencies(&current)? {
                stack.push(dep);
            }
        }
        Ok(false)
    }

    // ------------------------------------------------------------------
    // Cooperative locks
    // ------------------------------------------------------------------

    /// Acquire or renew a cooperative lock. Shared locks are compatible with
    /// other shared locks; an exclusive lock conflicts with any other holder.
    pub fn acquire_lock(
        &mut self,
        resource: &str,
        session_id: &str,
        mode: LockMode,
        reason: Option<&str>,
        ttl_seconds: u64,
    ) -> Result<Lock> {
        let resource = resource.trim();
        if resource.is_empty() {
            return Err(KernelError::InvalidInput(
                "lock resource must not be empty".into(),
            ));
        }
        if ttl_seconds == 0 {
            return Err(KernelError::InvalidInput(
                "lock ttl must be greater than zero".into(),
            ));
        }
        let now = now_rfc3339();
        let tx = self.conn.transaction().map_err(map_sqlite)?;
        tx.execute(
            "DELETE FROM locks WHERE resource = ?1 AND expires_at <= ?2",
            params![resource, now],
        )
        .map_err(map_sqlite)?;

        let holders: Vec<(String, String, String)> = {
            let mut stmt = tx
                .prepare("SELECT session_id, mode, expires_at FROM locks WHERE resource = ?1 AND session_id != ?2")
                .map_err(map_sqlite)?;
            let rows = stmt
                .query_map(params![resource, session_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(map_sqlite)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(map_sqlite)?);
            }
            out
        };
        for (holder, holder_mode, expires_at) in &holders {
            if holder_mode == "exclusive" || mode == LockMode::Exclusive {
                return Err(KernelError::Conflict(format!(
                    "resource `{resource}` is locked {} by session `{holder}` until {expires_at}",
                    if holder_mode == "exclusive" {
                        "exclusively"
                    } else {
                        "shared"
                    }
                )));
            }
        }

        let expires_at = timestamp_after_seconds(ttl_seconds as i64);
        tx.execute(
            "INSERT INTO locks (resource, session_id, mode, reason, acquired_at, expires_at, heartbeat_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5)
             ON CONFLICT(resource, session_id) DO UPDATE SET
                mode = excluded.mode,
                reason = COALESCE(excluded.reason, locks.reason),
                expires_at = excluded.expires_at,
                heartbeat_at = excluded.heartbeat_at",
            params![
                resource,
                session_id,
                mode.as_str(),
                reason,
                now,
                expires_at
            ],
        )
        .map_err(map_sqlite)?;
        let lock = tx
            .query_row(
                &format!(
                    "SELECT {LOCK_COLUMNS} FROM locks WHERE resource = ?1 AND session_id = ?2"
                ),
                params![resource, session_id],
                row_to_lock,
            )
            .map_err(map_sqlite)?;
        tx.commit().map_err(map_sqlite)?;
        Ok(lock)
    }

    /// Extend the expiry of an existing, unexpired lock held by `session_id`.
    pub fn renew_lock(&self, resource: &str, session_id: &str, ttl_seconds: u64) -> Result<Lock> {
        if ttl_seconds == 0 {
            return Err(KernelError::InvalidInput(
                "lock ttl must be greater than zero".into(),
            ));
        }
        let now = now_rfc3339();
        let expires_at = timestamp_after_seconds(ttl_seconds as i64);
        let changed = self
            .conn
            .execute(
                "UPDATE locks SET expires_at = ?3, heartbeat_at = ?4
                 WHERE resource = ?1 AND session_id = ?2 AND expires_at > ?4",
                params![resource, session_id, expires_at, now],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            return Err(KernelError::NotFound(format!(
                "active lock on `{resource}` held by `{session_id}`"
            )));
        }
        self.conn
            .query_row(
                &format!(
                    "SELECT {LOCK_COLUMNS} FROM locks WHERE resource = ?1 AND session_id = ?2"
                ),
                params![resource, session_id],
                row_to_lock,
            )
            .map_err(map_sqlite)
    }

    pub fn release_lock(&self, resource: &str, session_id: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM locks WHERE resource = ?1 AND session_id = ?2",
                params![resource, session_id],
            )
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }

    /// Remove every holder of a resource (used by administrative commands).
    pub fn force_release_lock(&self, resource: &str) -> Result<usize> {
        let changed = self
            .conn
            .execute("DELETE FROM locks WHERE resource = ?1", [resource])
            .map_err(map_sqlite)?;
        Ok(changed)
    }

    /// Delete expired locks and return how many were removed.
    pub fn expire_locks(&self) -> Result<usize> {
        let changed = self
            .conn
            .execute("DELETE FROM locks WHERE expires_at <= ?1", [now_rfc3339()])
            .map_err(map_sqlite)?;
        Ok(changed)
    }

    pub fn list_locks(&self, include_expired: bool) -> Result<Vec<Lock>> {
        let now = now_rfc3339();
        let sql = if include_expired {
            format!("SELECT {LOCK_COLUMNS} FROM locks ORDER BY resource ASC, session_id ASC")
        } else {
            format!(
                "SELECT {LOCK_COLUMNS} FROM locks WHERE expires_at > ?1 ORDER BY resource ASC, session_id ASC"
            )
        };
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let mut out = Vec::new();
        if include_expired {
            let rows = stmt.query_map([], row_to_lock).map_err(map_sqlite)?;
            for row in rows {
                out.push(row.map_err(map_sqlite)?);
            }
        } else {
            let rows = stmt.query_map([now], row_to_lock).map_err(map_sqlite)?;
            for row in rows {
                out.push(row.map_err(map_sqlite)?);
            }
        }
        Ok(out)
    }

    pub fn lock_holders(&self, resource: &str) -> Result<Vec<Lock>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {LOCK_COLUMNS} FROM locks WHERE resource = ?1 ORDER BY session_id ASC"
            ))
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([resource], row_to_lock)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    // ------------------------------------------------------------------
    // Messages
    // ------------------------------------------------------------------

    /// Send a project-scoped message. `to_session = None` broadcasts to all
    /// other sessions in this project.
    pub fn send_message(
        &self,
        from_session: &str,
        to_session: Option<&str>,
        task_id: Option<&str>,
        kind: MessageKind,
        body: &str,
    ) -> Result<Message> {
        let body = body.trim();
        if body.is_empty() {
            return Err(KernelError::InvalidInput(
                "message body must not be empty".into(),
            ));
        }
        if self.get_session(from_session)?.is_none() {
            return Err(KernelError::NotFound(format!(
                "sender session `{from_session}`"
            )));
        }
        if let Some(to) = to_session {
            if self.get_session(to)?.is_none() {
                return Err(KernelError::NotFound(format!("recipient session `{to}`")));
            }
        }
        if let Some(task_id) = task_id {
            if self.get_task(task_id)?.is_none() {
                return Err(KernelError::NotFound(format!("task `{task_id}`")));
            }
        }
        let id = new_id("msg");
        let now = now_rfc3339();
        self.conn
            .execute(
                "INSERT INTO messages (id, from_session, to_session, task_id, kind, body, created_at, read_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,NULL)",
                params![id, from_session, to_session, task_id, kind.as_str(), body, now],
            )
            .map_err(map_sqlite)?;
        self.conn
            .query_row(
                &format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = ?1"),
                [&id],
                row_to_message,
            )
            .map_err(map_sqlite)
    }

    /// List messages. When `for_session` is supplied, returns messages
    /// addressed to that session plus broadcasts from other sessions, and
    /// never messages addressed to someone else.
    pub fn list_messages(
        &self,
        for_session: Option<&str>,
        unread_only: bool,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let mut sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(session) = for_session {
            values.push(session.to_string().into());
            let idx = values.len();
            values.push(session.to_string().into());
            sql.push_str(&format!(
                " AND (to_session = ?{idx} OR (to_session IS NULL AND from_session != ?{}))",
                values.len()
            ));
        }
        if unread_only {
            sql.push_str(" AND read_at IS NULL");
        }
        sql.push_str(&format!(" ORDER BY created_at ASC, id ASC LIMIT {limit}"));
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), row_to_message)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    /// Mark a message read. Direct messages can only be marked read by their
    /// recipient (when `reader_session` is supplied); broadcasts by anyone.
    pub fn mark_message_read(&self, id: &str, reader_session: Option<&str>) -> Result<bool> {
        let message = self
            .conn
            .query_row(
                &format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = ?1"),
                [id],
                row_to_message,
            )
            .optional()
            .map_err(map_sqlite)?
            .ok_or_else(|| KernelError::NotFound(format!("message `{id}`")))?;
        if let (Some(to), Some(reader)) = (&message.to_session, reader_session) {
            if to != reader {
                return Err(KernelError::Conflict(format!(
                    "message `{id}` is addressed to session `{to}`, not `{reader}`"
                )));
            }
        }
        if message.read_at.is_some() {
            return Ok(false);
        }
        let changed = self
            .conn
            .execute(
                "UPDATE messages SET read_at = ?2 WHERE id = ?1 AND read_at IS NULL",
                params![id, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;

    #[test]
    fn task_lifecycle_with_evidence_and_dependencies() {
        let mut store = mem();
        let mut first = NewTask::new("Design storage");
        first.files = vec!["crates/storage/src/lib.rs".into()];
        let a = store.create_task(&first).unwrap();
        assert_eq!(a.status, TaskStatus::Open);

        let mut second = NewTask::new("Implement CLI");
        second.dependencies = vec![a.id.clone()];
        let b = store.create_task(&second).unwrap();

        // Cannot complete while dependency is unfinished.
        assert!(store.complete_task(&b.id, None, "done").is_err());

        // Evidence is mandatory.
        assert!(store.complete_task(&a.id, None, "   ").is_err());
        let done = store
            .complete_task(&a.id, None, "cargo test -p kernel-storage")
            .unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        assert!(done.completed_at.is_some());

        // Terminal tasks cannot change.
        assert!(store
            .set_task_status(&a.id, TaskStatus::Open, None, None)
            .is_err());

        let done = store.complete_task(&b.id, None, "cli added").unwrap();
        assert_eq!(done.status, TaskStatus::Done);
    }

    #[test]
    fn claim_ownership_and_overlap_detection() {
        let mut store = mem();
        let s1 = store
            .register_session(&kernel_core::models::NewSession::new("claude-code"))
            .unwrap();
        let s2 = store
            .register_session(&kernel_core::models::NewSession::new("codex"))
            .unwrap();
        let mut input = NewTask::new("Edit index");
        input.files = vec!["src/index.rs".into()];
        let task = store.create_task(&input).unwrap();

        let claimed = store.claim_task(&task.id, &s1.id).unwrap();
        assert_eq!(claimed.status, TaskStatus::InProgress);
        assert_eq!(claimed.owner_session.as_deref(), Some(s1.id.as_str()));
        assert!(store.claim_task(&task.id, &s2.id).is_err());
        assert!(store.complete_task(&task.id, Some(&s2.id), "x").is_err());

        let overlaps = store
            .find_overlapping_tasks(&["src/index.rs".into()], None)
            .unwrap();
        assert_eq!(overlaps.len(), 1);

        let released = store.release_task(&task.id, &s1.id).unwrap();
        assert_eq!(released.status, TaskStatus::Open);
        assert!(released.owner_session.is_none());
        assert!(store.claim_task(&task.id, &s2.id).is_ok());
    }

    #[test]
    fn dependency_cycles_are_rejected() {
        let mut store = mem();
        let a = store.create_task(&NewTask::new("A")).unwrap();
        let b = store.create_task(&NewTask::new("B")).unwrap();
        store.add_task_dependency(&b.id, &a.id).unwrap();
        assert!(store.add_task_dependency(&a.id, &b.id).is_err());
        assert!(store.add_task_dependency(&a.id, &a.id).is_err());
        let updated = store.add_task_dependency(&b.id, &a.id).unwrap();
        assert_eq!(updated.dependencies, vec![a.id.clone()]);
    }

    #[test]
    fn concurrent_claims_have_exactly_one_winner() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("kernel.db");
        let mut store = Store::open(&db_path).unwrap();
        let task = store.create_task(&NewTask::new("Contended task")).unwrap();
        let task_id = task.id.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for index in 0..8 {
            let db_path = db_path.clone();
            let task_id = task_id.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let store = Store::open(&db_path).unwrap();
                barrier.wait();
                store
                    .claim_task(&task_id, &format!("ses_{index}"))
                    .map(|claimed| claimed.owner_session)
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let winners: Vec<_> = results.iter().filter(|r| r.is_ok()).collect();
        assert_eq!(winners.len(), 1, "exactly one claimant must win");
        for result in &results {
            if let Err(err) = result {
                assert!(
                    matches!(err, KernelError::Conflict(_)),
                    "losers should get Conflict, got {err:?}"
                );
            }
        }
        let final_task = store.get_task(&task_id).unwrap().unwrap();
        assert!(final_task.owner_session.is_some());
        assert_eq!(
            final_task.owner_session,
            winners[0].as_ref().unwrap().clone()
        );
    }

    #[test]
    fn duplicate_title_detection() {
        let mut store = mem();
        store
            .create_task(&NewTask::new("Fix  Login   Bug"))
            .unwrap();
        assert!(store
            .find_active_by_title("fix login bug")
            .unwrap()
            .is_some());
    }

    #[test]
    fn locks_allow_shared_and_block_conflicts() {
        let mut store = mem();
        let shared = store
            .acquire_lock("file:src/lib.rs", "ses_a", LockMode::Shared, None, 60)
            .unwrap();
        assert_eq!(shared.mode, LockMode::Shared);
        store
            .acquire_lock("file:src/lib.rs", "ses_b", LockMode::Shared, None, 60)
            .unwrap();
        let err = store
            .acquire_lock("file:src/lib.rs", "ses_c", LockMode::Exclusive, None, 60)
            .unwrap_err();
        assert!(err.to_string().contains("ses_a"));

        // Same session re-acquiring stays idempotent.
        store
            .acquire_lock("file:src/lib.rs", "ses_a", LockMode::Shared, None, 60)
            .unwrap();
        assert_eq!(store.lock_holders("file:src/lib.rs").unwrap().len(), 2);

        // Release both shared holders, then exclusive succeeds.
        store.release_lock("file:src/lib.rs", "ses_a").unwrap();
        store.release_lock("file:src/lib.rs", "ses_b").unwrap();
        let exclusive = store
            .acquire_lock(
                "file:src/lib.rs",
                "ses_c",
                LockMode::Exclusive,
                Some("edit"),
                60,
            )
            .unwrap();
        assert_eq!(exclusive.mode, LockMode::Exclusive);
        assert!(store
            .acquire_lock("file:src/lib.rs", "ses_a", LockMode::Shared, None, 60)
            .is_err());
    }

    #[test]
    fn expired_locks_are_reaped_on_acquire() {
        let mut store = mem();
        store
            .acquire_lock("file:a", "ses_a", LockMode::Exclusive, None, 60)
            .unwrap();
        store
            .conn
            .execute("UPDATE locks SET expires_at = '2000-01-01T00:00:00Z'", [])
            .unwrap();
        assert!(store.list_locks(false).unwrap().is_empty());
        assert_eq!(store.lock_holders("file:a").unwrap().len(), 1);
        store
            .acquire_lock("file:a", "ses_b", LockMode::Exclusive, None, 60)
            .unwrap();
        assert_eq!(store.lock_holders("file:a").unwrap().len(), 1);
        assert_eq!(store.expire_locks().unwrap(), 0);
    }

    #[test]
    fn renew_lock_requires_active_ownership() {
        let mut store = mem();
        store
            .acquire_lock("file:a", "ses_a", LockMode::Exclusive, None, 60)
            .unwrap();
        let renewed = store.renew_lock("file:a", "ses_a", 120).unwrap();
        assert_eq!(renewed.resource, "file:a");
        assert!(store.renew_lock("file:a", "ses_b", 120).is_err());
    }

    #[test]
    fn project_scoped_messaging() {
        let store = mem();
        let a = store
            .register_session(&kernel_core::models::NewSession::new("claude-code"))
            .unwrap();
        let b = store
            .register_session(&kernel_core::models::NewSession::new("codex"))
            .unwrap();
        let c = store
            .register_session(&kernel_core::models::NewSession::new("opencode"))
            .unwrap();

        let dm = store
            .send_message(
                &a.id,
                Some(&b.id),
                None,
                MessageKind::Finding,
                "Found bug in parser",
            )
            .unwrap();
        store
            .send_message(
                &a.id,
                None,
                None,
                MessageKind::Update,
                "Heads up: API changed",
            )
            .unwrap();

        let inbox_b = store.list_messages(Some(&b.id), true, 20).unwrap();
        assert_eq!(inbox_b.len(), 2);
        let inbox_c = store.list_messages(Some(&c.id), true, 20).unwrap();
        assert_eq!(inbox_c.len(), 1);
        assert_eq!(inbox_c[0].kind, MessageKind::Update);
        let inbox_a = store.list_messages(Some(&a.id), true, 20).unwrap();
        assert!(inbox_a.is_empty());

        // Only recipient can mark a direct message read.
        assert!(store.mark_message_read(&dm.id, Some(&c.id)).is_err());
        assert!(store.mark_message_read(&dm.id, Some(&b.id)).unwrap());
        assert!(!store.mark_message_read(&dm.id, Some(&b.id)).unwrap());
        assert_eq!(store.list_messages(Some(&b.id), true, 20).unwrap().len(), 1);
    }
}
