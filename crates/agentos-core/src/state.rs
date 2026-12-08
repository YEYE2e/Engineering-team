use crate::error::{AgentOsError, Result};
use crate::redact::redact_secrets;
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub runtime: String,
    pub project_path: String,
    pub model: Option<String>,
    pub profile: Option<String>,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
    pub summary: Option<String>,
    #[serde(default)]
    pub runtime_session_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub session_dir: Option<String>,
    #[serde(default)]
    pub policy_json: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionMetadata<'a> {
    pub runtime_session_id: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub task_id: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub reasoning: Option<&'a str>,
    pub session_dir: Option<&'a str>,
    pub policy_json: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncTransactionRecord {
    pub id: String,
    pub status: String,
    pub backup_dir: String,
    pub journal_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub session_id: String,
    pub prompt_preview: String,
    pub status: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub exit_reason: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub id: String,
    pub session_id: String,
    pub run_id: String,
    pub label: String,
    pub payload_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStateRecord {
    pub target_path: String,
    pub source_path: String,
    pub sha256: String,
    pub synced_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviousSyncState {
    #[default]
    UnknownLegacy,
    Absent,
    Present(SyncStateRecord),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifestEntry {
    pub target_path: String,
    pub backup_path: Option<String>,
    pub was_created: bool,
    pub previous_sha256: Option<String>,
    pub new_sha256: String,
    pub source_path: String,
    #[serde(default)]
    pub previous_sync_state: PreviousSyncState,
}

pub struct StateStore {
    conn: Connection,
}

impl StateStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                runtime TEXT NOT NULL,
                project_path TEXT NOT NULL,
                model TEXT,
                profile TEXT,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                summary TEXT
            );
            CREATE TABLE IF NOT EXISTS runs (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                prompt_preview TEXT NOT NULL,
                status TEXT NOT NULL,
                started_at TEXT NOT NULL,
                ended_at TEXT,
                exit_reason TEXT,
                error TEXT,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS checkpoints (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                run_id TEXT NOT NULL,
                label TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS tasks (
                id TEXT PRIMARY KEY,
                session_id TEXT,
                role TEXT NOT NULL,
                status TEXT NOT NULL,
                contract_json TEXT NOT NULL,
                result_json TEXT,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_backups (
                id TEXT PRIMARY KEY,
                created_at TEXT NOT NULL,
                manifest_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_state (
                target_path TEXT PRIMARY KEY,
                source_path TEXT NOT NULL,
                sha256 TEXT NOT NULL,
                synced_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_transactions (
                id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                backup_dir TEXT NOT NULL,
                journal_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            ",
        )?;
        self.ensure_session_columns()?;
        Ok(())
    }

    fn ensure_session_columns(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(sessions)")?;
        let existing: std::collections::HashSet<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<std::result::Result<_, _>>()?;
        for col in [
            "runtime_session_id",
            "project_id",
            "task_id",
            "provider",
            "reasoning",
            "session_dir",
            "policy_json",
        ] {
            if !existing.contains(col) {
                self.conn
                    .execute(&format!("ALTER TABLE sessions ADD COLUMN {col} TEXT"), [])?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_session(
        &self,
        id: &str,
        runtime: &str,
        project_path: &str,
        model: Option<&str>,
        profile: Option<&str>,
        status: &str,
        summary: Option<&str>,
    ) -> Result<()> {
        self.upsert_session_with_meta(
            id,
            runtime,
            project_path,
            model,
            profile,
            status,
            summary,
            &SessionMetadata::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_session_with_meta(
        &self,
        id: &str,
        runtime: &str,
        project_path: &str,
        model: Option<&str>,
        profile: Option<&str>,
        status: &str,
        summary: Option<&str>,
        meta: &SessionMetadata<'_>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let clean_summary = summary.map(redact_secrets);
        let clean_policy = meta.policy_json.map(redact_secrets);
        self.conn.execute(
            "INSERT INTO sessions (
                id, runtime, project_path, model, profile, status, created_at, updated_at, summary,
                runtime_session_id, project_id, task_id, provider, reasoning, session_dir, policy_json
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(id) DO UPDATE SET
               status = excluded.status,
               model = COALESCE(excluded.model, sessions.model),
               profile = COALESCE(excluded.profile, sessions.profile),
               updated_at = excluded.updated_at,
               summary = COALESCE(excluded.summary, sessions.summary),
               runtime_session_id = COALESCE(excluded.runtime_session_id, sessions.runtime_session_id),
               project_id = COALESCE(excluded.project_id, sessions.project_id),
               task_id = COALESCE(excluded.task_id, sessions.task_id),
               provider = COALESCE(excluded.provider, sessions.provider),
               reasoning = COALESCE(excluded.reasoning, sessions.reasoning),
               session_dir = COALESCE(excluded.session_dir, sessions.session_dir),
               policy_json = COALESCE(excluded.policy_json, sessions.policy_json)",
            params![
                id,
                runtime,
                project_path,
                model,
                profile,
                status,
                now,
                clean_summary,
                meta.runtime_session_id,
                meta.project_id,
                meta.task_id,
                meta.provider,
                meta.reasoning,
                meta.session_dir,
                clean_policy
            ],
        )?;
        Ok(())
    }

    pub fn set_runtime_session_id(
        &self,
        agentos_session_id: &str,
        runtime_session_id: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE sessions SET runtime_session_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![agentos_session_id, runtime_session_id, now],
        )?;
        Ok(())
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<SessionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, runtime, project_path, model, profile, status, created_at, updated_at, summary,
                    runtime_session_id, project_id, task_id, provider, reasoning, session_dir, policy_json
             FROM sessions ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], Self::map_session_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<SessionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, runtime, project_path, model, profile, status, created_at, updated_at, summary,
                    runtime_session_id, project_id, task_id, provider, reasoning, session_dir, policy_json
             FROM sessions WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], Self::map_session_row)?;
        Ok(rows.next().transpose()?)
    }

    fn map_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
        Ok(SessionRecord {
            id: row.get(0)?,
            runtime: row.get(1)?,
            project_path: row.get(2)?,
            model: row.get(3)?,
            profile: row.get(4)?,
            status: row.get(5)?,
            created_at: row.get(6)?,
            updated_at: row.get(7)?,
            summary: row.get(8)?,
            runtime_session_id: row.get(9)?,
            project_id: row.get(10)?,
            task_id: row.get(11)?,
            provider: row.get(12)?,
            reasoning: row.get(13)?,
            session_dir: row.get(14)?,
            policy_json: row.get(15)?,
        })
    }

    pub fn record_run_start(&self, run_id: &str, session_id: &str, prompt: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let preview = redact_secrets(&prompt.chars().take(160).collect::<String>());
        self.conn.execute(
            "INSERT INTO runs (id, session_id, prompt_preview, status, started_at)
             VALUES (?1, ?2, ?3, 'running', ?4)",
            params![run_id, session_id, preview, now],
        )?;
        Ok(())
    }

    pub fn record_run_end(
        &self,
        run_id: &str,
        status: &str,
        exit_reason: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let clean_err = error.map(redact_secrets);
        self.conn.execute(
            "UPDATE runs SET status = ?2, ended_at = ?3, exit_reason = ?4, error = ?5 WHERE id = ?1",
            params![run_id, status, now, exit_reason, clean_err],
        )?;
        Ok(())
    }

    pub fn save_checkpoint(
        &self,
        checkpoint_id: &str,
        session_id: &str,
        run_id: &str,
        label: &str,
        payload_json: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let clean_payload = redact_secrets(payload_json);
        self.conn.execute(
            "INSERT INTO checkpoints (id, session_id, run_id, label, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![checkpoint_id, session_id, run_id, label, clean_payload, now],
        )?;
        Ok(())
    }

    pub fn get_latest_run(&self, session_id: &str) -> Result<Option<RunRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, prompt_preview, status, started_at, ended_at, exit_reason, error
             FROM runs WHERE session_id = ?1 ORDER BY started_at DESC LIMIT 1",
        )?;
        let mut rows = stmt.query_map(params![session_id], |row| {
            Ok(RunRecord {
                id: row.get(0)?,
                session_id: row.get(1)?,
                prompt_preview: row.get(2)?,
                status: row.get(3)?,
                started_at: row.get(4)?,
                ended_at: row.get(5)?,
                exit_reason: row.get(6)?,
                error: row.get(7)?,
            })
        })?;
        Ok(rows.next().transpose()?)
    }

    pub fn get_latest_checkpoint(&self, session_id: &str) -> Result<Option<CheckpointRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, run_id, label, payload_json, created_at
             FROM checkpoints WHERE session_id = ?1 ORDER BY created_at DESC LIMIT 1",
        )?;
        let mut rows = stmt.query_map(params![session_id], |row| {
            Ok(CheckpointRecord {
                id: row.get(0)?,
                session_id: row.get(1)?,
                run_id: row.get(2)?,
                label: row.get(3)?,
                payload_json: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        Ok(rows.next().transpose()?)
    }

    pub fn upsert_task(
        &self,
        id: &str,
        session_id: Option<&str>,
        role: &str,
        status: &str,
        contract_json: &str,
        result_json: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let clean_contract = redact_secrets(contract_json);
        let clean_result = result_json.map(redact_secrets);
        self.conn.execute(
            "INSERT INTO tasks (id, session_id, role, status, contract_json, result_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
               session_id = COALESCE(excluded.session_id, tasks.session_id),
               status = excluded.status,
               result_json = COALESCE(excluded.result_json, tasks.result_json),
               updated_at = excluded.updated_at",
            params![id, session_id, role, status, clean_contract, clean_result, now],
        )?;
        Ok(())
    }

    pub fn get_sync_sha(&self, target_path: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT sha256 FROM sync_state WHERE target_path = ?1")?;
        let mut rows = stmt.query_map(params![target_path], |row| row.get::<_, String>(0))?;
        Ok(rows.next().transpose()?)
    }

    pub fn get_sync_state(&self, target_path: &str) -> Result<Option<SyncStateRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT target_path, source_path, sha256, synced_at FROM sync_state WHERE target_path = ?1",
        )?;
        let mut rows = stmt.query_map(params![target_path], |row| {
            Ok(SyncStateRecord {
                target_path: row.get(0)?,
                source_path: row.get(1)?,
                sha256: row.get(2)?,
                synced_at: row.get(3)?,
            })
        })?;
        Ok(rows.next().transpose()?)
    }

    pub fn restore_sync_state(&self, record: &SyncStateRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_state (target_path, source_path, sha256, synced_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(target_path) DO UPDATE SET
               source_path = excluded.source_path,
               sha256 = excluded.sha256,
               synced_at = excluded.synced_at",
            params![
                record.target_path,
                record.source_path,
                record.sha256,
                record.synced_at
            ],
        )?;
        Ok(())
    }

    pub fn set_sync_state(&self, target_path: &str, source_path: &str, sha256: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO sync_state (target_path, source_path, sha256, synced_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(target_path) DO UPDATE SET
               source_path = excluded.source_path,
               sha256 = excluded.sha256,
               synced_at = excluded.synced_at",
            params![target_path, source_path, sha256, now],
        )?;
        Ok(())
    }

    pub fn remove_sync_state(&self, target_path: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM sync_state WHERE target_path = ?1",
            params![target_path],
        )?;
        Ok(())
    }

    pub fn save_backup_manifest(
        &self,
        backup_id: &str,
        entries: &[BackupManifestEntry],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(entries).map_err(|e| {
            AgentOsError::Validation(format!("failed to serialize backup manifest: {e}"))
        })?;
        self.conn.execute(
            "INSERT INTO sync_backups (id, created_at, manifest_json) VALUES (?1, ?2, ?3)",
            params![backup_id, now, json],
        )?;
        Ok(())
    }

    pub fn get_backup_manifest(
        &self,
        backup_id: Option<&str>,
    ) -> Result<Option<(String, Vec<BackupManifestEntry>)>> {
        let row = if let Some(id) = backup_id {
            let mut stmt = self
                .conn
                .prepare("SELECT id, manifest_json FROM sync_backups WHERE id = ?1")?;
            let mut rows = stmt.query_map(params![id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.next().transpose()?
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, manifest_json FROM sync_backups ORDER BY created_at DESC LIMIT 1",
            )?;
            let mut rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.next().transpose()?
        };

        match row {
            None => Ok(None),
            Some((id, json)) => {
                let entries: Vec<BackupManifestEntry> =
                    serde_json::from_str(&json).map_err(|e| {
                        AgentOsError::Validation(format!(
                            "corrupt backup manifest JSON for '{id}': {e}"
                        ))
                    })?;
                Ok(Some((id, entries)))
            }
        }
    }

    pub fn delete_backup_record(&self, backup_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM sync_backups WHERE id = ?1", params![backup_id])?;
        Ok(())
    }

    pub fn upsert_sync_transaction(
        &self,
        id: &str,
        status: &str,
        backup_dir: &str,
        journal_json: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO sync_transactions (id, status, backup_dir, journal_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET
               status = excluded.status,
               backup_dir = excluded.backup_dir,
               journal_json = excluded.journal_json,
               updated_at = excluded.updated_at",
            params![id, status, backup_dir, journal_json, now],
        )?;
        Ok(())
    }

    pub fn get_sync_transaction(&self, id: &str) -> Result<Option<SyncTransactionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, status, backup_dir, journal_json, created_at, updated_at
             FROM sync_transactions WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], |r| {
            Ok(SyncTransactionRecord {
                id: r.get(0)?,
                status: r.get(1)?,
                backup_dir: r.get(2)?,
                journal_json: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?;
        Ok(rows.next().transpose()?)
    }

    pub fn list_incomplete_sync_transactions(&self) -> Result<Vec<SyncTransactionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, status, backup_dir, journal_json, created_at, updated_at
             FROM sync_transactions
             WHERE status NOT IN ('committed', 'rolled_back')
             ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SyncTransactionRecord {
                id: r.get(0)?,
                status: r.get(1)?,
                backup_dir: r.get(2)?,
                journal_json: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Lists all sync transactions (including `committed` and `rolled_back`) for journal reconciliation.
    pub fn list_all_sync_transactions(&self) -> Result<Vec<SyncTransactionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, status, backup_dir, journal_json, created_at, updated_at
             FROM sync_transactions
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SyncTransactionRecord {
                id: r.get(0)?,
                status: r.get(1)?,
                backup_dir: r.get(2)?,
                journal_json: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_sync_transaction(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM sync_transactions WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn persists_session_run_and_checkpoint() {
        let tmp = TempDir::new().unwrap();
        let store = StateStore::open(&tmp.path().join("state.db")).unwrap();
        store
            .upsert_session(
                "sess-1",
                "omp",
                "/tmp/proj",
                Some("gpt-test"),
                Some("balanced"),
                "active",
                None,
            )
            .unwrap();
        store.record_run_start("run-1", "sess-1", "hello").unwrap();
        store
            .save_checkpoint("cp-1", "sess-1", "run-1", "turn-end", "{\"ok\":true}")
            .unwrap();
        store
            .record_run_end("run-1", "completed", Some("done"), None)
            .unwrap();

        let list = store.list_sessions(10).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "sess-1");
    }
}
