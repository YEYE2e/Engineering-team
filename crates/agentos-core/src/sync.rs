use crate::adapters::{
    load_adapters, render_managed_block_merge, AdapterTargetKind, AdapterTargetRoot,
    ImplementationStatus, MANAGED_BLOCK_START,
};
use crate::error::{AgentOsError, Result};
use crate::paths::{ensure_not_symlink, ensure_path_within_root, safe_join, AgentOsPaths};
use crate::skills::discover_skill_resources;
use crate::state::{BackupManifestEntry, PreviousSyncState, StateStore};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncActionKind {
    Create,
    Update,
    Skip,
    Conflict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncItem {
    pub source_path: PathBuf,
    pub target_path: PathBuf,
    pub action: SyncActionKind,
    pub source_sha256: String,
    pub target_sha256: Option<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_content: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_strategy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPlan {
    pub items: Vec<SyncItem>,
    pub conflicts: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncApplyResult {
    pub backup_id: Option<String>,
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncTxStatus {
    Prepared,
    Applying,
    Committed,
    RolledBack,
    RecoveryRequired,
}

impl SyncTxStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Applying => "applying",
            Self::Committed => "committed",
            Self::RolledBack => "rolled_back",
            Self::RecoveryRequired => "recovery_required",
        }
    }

    pub fn is_incomplete(&self) -> bool {
        matches!(
            self,
            Self::Prepared | Self::Applying | Self::RecoveryRequired
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalEntryState {
    Pending,
    WriteStarted,
    Written,
    StateUpdated,
    Reverted,
}

impl JournalEntryState {
    fn rank(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::WriteStarted => 1,
            Self::Written => 2,
            Self::StateUpdated => 3,
            Self::Reverted => 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncJournalEntry {
    pub target_path: String,
    pub source_path: String,
    pub backup_path: Option<String>,
    pub was_created: bool,
    pub previous_sha256: Option<String>,
    pub new_sha256: String,
    pub state: JournalEntryState,
    #[serde(default)]
    pub previous_sync_state: PreviousSyncState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncJournal {
    pub tx_id: String,
    pub status: SyncTxStatus,
    pub backup_dir: PathBuf,
    pub entries: Vec<SyncJournalEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncRecoveryResult {
    pub tx_id: String,
    pub restored_entries: usize,
    pub removed_entries: usize,
    pub backup_dir_cleaned: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Exclusive OS-level filesystem lock preventing concurrent `sync` or `rollback` mutations
/// across processes, including different `AGENTOS_HOME` instances targeting the same `target_home`.
///
/// Uses `std::fs::File::try_lock()` (`LockFileEx` on Windows, `flock` on Unix/macOS) so the OS
/// kernel automatically releases the lock if the owning process terminates abruptly without running
/// destructors. Lock files are intentionally not unlinked on `Drop` to avoid inode race conditions.
#[derive(Debug)]
pub struct SyncLock {
    locks: Vec<(PathBuf, File)>,
}

impl SyncLock {
    /// Acquires an exclusive OS lock on `<agentos_home>/sync.lock`.
    pub fn acquire(agentos_home: &Path) -> Result<Self> {
        let lock_path = agentos_home.join("sync.lock");
        let entry = acquire_lock_file(&lock_path, agentos_home, None)?;
        Ok(Self { locks: vec![entry] })
    }

    /// Acquires exclusive OS locks on both `<agentos_home>/sync.lock` and
    /// `<target_home>/.agentos-sync.lock` in deterministic sorted order to prevent AB-BA deadlocks
    /// and block concurrent mutations from different `AGENTOS_HOME` directories to the same target.
    pub fn acquire_for_paths(paths: &AgentOsPaths) -> Result<Self> {
        let mut lock_paths = vec![
            paths.agentos_home.join("sync.lock"),
            paths.target_home.join(".agentos-sync.lock"),
        ];
        lock_paths.sort();
        lock_paths.dedup();

        let mut locks = Vec::with_capacity(lock_paths.len());
        for lp in lock_paths {
            locks.push(acquire_lock_file(
                &lp,
                &paths.agentos_home,
                Some(&paths.target_home),
            )?);
        }
        Ok(Self { locks })
    }
}

fn acquire_lock_file(
    lock_path: &Path,
    agentos_home: &Path,
    target_home: Option<&Path>,
) -> Result<(PathBuf, File)> {
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    ensure_not_symlink(lock_path)?;

    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;

    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let mut holder_meta = String::new();
            let _ = file.seek(SeekFrom::Start(0));
            let _ = file.read_to_string(&mut holder_meta);
            let compact = holder_meta
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let hint = if compact.is_empty() {
                String::new()
            } else {
                format!("; {compact}")
            };
            return Err(AgentOsError::SyncConflict(format!(
                "another sync or rollback operation is already in progress (OS lock held at {}{hint})",
                lock_path.display()
            )));
        }
        Err(TryLockError::Error(e)) => return Err(AgentOsError::Io(e)),
    }

    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    let target_line = target_home
        .map(|p| format!("target_home={}\n", p.display()))
        .unwrap_or_default();
    let meta = format!(
        "pid={}\nstarted_at={}\nagentos_home={}\n{target_line}",
        std::process::id(),
        Utc::now().to_rfc3339(),
        agentos_home.display(),
    );
    file.write_all(meta.as_bytes())?;
    file.sync_all()?;
    Ok((lock_path.to_path_buf(), file))
}

impl Drop for SyncLock {
    fn drop(&mut self) {
        for (_, file) in &self.locks {
            let _ = file.unlock();
        }
    }
}

/// Builds a deterministic sync plan for skills and AgentOS managed config without mutating disk.
pub fn plan_sync(paths: &AgentOsPaths, store: &StateStore, skills_only: bool) -> Result<SyncPlan> {
    let mut items = Vec::new();

    // 1. Full skill trees (SKILL.md, references/, scripts/, assets/) -> <target_home>/.agents/skills/<name>/...
    let resources = discover_skill_resources(&paths.repo_root)?;
    let target_skills_base = paths.target_home.join(".agents").join("skills");
    for res in resources {
        let rel = Path::new(&res.skill_name).join(&res.relative_path);
        let target = safe_join(&target_skills_base, &rel)?;
        items.push(evaluate_target(&res.source_path, &target, store)?);
    }

    // 2. Managed global instructions copy & client config adapters
    if !skills_only {
        let global_inst = paths.repo_root.join("instructions").join("global.md");
        if global_inst.is_file() {
            let meta = std::fs::metadata(&global_inst)?;
            if meta.len() > 4096 {
                return Err(AgentOsError::Validation(format!(
                    "instructions/global.md exceeds 4096 bytes ({} bytes)",
                    meta.len()
                )));
            }
            let target = safe_join(&paths.agentos_home, Path::new("instructions/global.md"))?;
            items.push(evaluate_target(&global_inst, &target, store)?);
        }

        for adapter in load_adapters(&paths.repo_root)? {
            if adapter.implementation_status != ImplementationStatus::Active {
                continue;
            }
            for t in &adapter.targets {
                let base = match t.root {
                    AdapterTargetRoot::TargetHome => &paths.target_home,
                    AdapterTargetRoot::AgentosHome => &paths.agentos_home,
                };
                let target = safe_join(base, Path::new(&t.path))?;
                let source = safe_join(&paths.repo_root, Path::new(&t.source))?;
                if !source.is_file() {
                    continue;
                }
                match t.kind {
                    AdapterTargetKind::ManagedBlock => {
                        let managed_body = std::fs::read_to_string(&source)?;
                        items.push(evaluate_managed_block_target(
                            &source,
                            &managed_body,
                            &target,
                            store,
                            &adapter.id,
                        )?);
                    }
                    AdapterTargetKind::SeparateFile => {
                        let bytes = std::fs::read(&source)?;
                        items.push(evaluate_target_bytes(
                            &source,
                            &bytes,
                            &target,
                            store,
                            Some(adapter.id.clone()),
                            Some("separate_file".into()),
                        )?);
                    }
                    AdapterTargetKind::SkillsDir | AdapterTargetKind::ReferenceOnly => {}
                }
            }
        }
    }

    let conflicts = items
        .iter()
        .filter(|i| i.action == SyncActionKind::Conflict)
        .count();
    Ok(SyncPlan { items, conflicts })
}

fn evaluate_managed_block_target(
    source: &Path,
    managed_body: &str,
    target: &Path,
    store: &StateStore,
    adapter_id: &str,
) -> Result<SyncItem> {
    ensure_not_symlink(target)?;
    let target_key = target.to_string_lossy().to_string();
    let last_synced = store.get_sync_sha(&target_key)?;

    if !target.exists() {
        let rendered = render_managed_block_merge(None, managed_body)?;
        let bytes = rendered.into_bytes();
        let src_sha = sha256_hex(&bytes);
        return Ok(SyncItem {
            source_path: source.to_path_buf(),
            target_path: target.to_path_buf(),
            action: SyncActionKind::Create,
            source_sha256: src_sha,
            target_sha256: None,
            reason: "target does not exist".into(),
            rendered_content: Some(bytes),
            adapter_id: Some(adapter_id.to_string()),
            merge_strategy: Some("managed_block".into()),
        });
    }

    let existing_text = std::fs::read_to_string(target)?;
    let dst_sha = sha256_hex(existing_text.as_bytes());
    let merged = render_managed_block_merge(Some(&existing_text), managed_body)?;
    let bytes = merged.into_bytes();
    let src_sha = sha256_hex(&bytes);

    if dst_sha == src_sha {
        return Ok(SyncItem {
            source_path: source.to_path_buf(),
            target_path: target.to_path_buf(),
            action: SyncActionKind::Skip,
            source_sha256: src_sha,
            target_sha256: Some(dst_sha),
            reason: "up to date".into(),
            rendered_content: Some(bytes),
            adapter_id: Some(adapter_id.to_string()),
            merge_strategy: Some("managed_block".into()),
        });
    }

    let safe_initial_append = !existing_text.contains(MANAGED_BLOCK_START);
    let matches_last = last_synced.as_deref() == Some(dst_sha.as_str());
    let (action, reason) = if matches_last || safe_initial_append {
        (
            SyncActionKind::Update,
            "managed block merge preserving user instructions".into(),
        )
    } else {
        (
            SyncActionKind::Conflict,
            "target modified externally (use --force to re-merge managed block with backup)".into(),
        )
    };

    Ok(SyncItem {
        source_path: source.to_path_buf(),
        target_path: target.to_path_buf(),
        action,
        source_sha256: src_sha,
        target_sha256: Some(dst_sha),
        reason,
        rendered_content: Some(bytes),
        adapter_id: Some(adapter_id.to_string()),
        merge_strategy: Some("managed_block".into()),
    })
}

fn evaluate_target(source: &Path, target: &Path, store: &StateStore) -> Result<SyncItem> {
    let src_bytes = std::fs::read(source)?;
    evaluate_target_bytes(source, &src_bytes, target, store, None, None)
}

pub(crate) fn evaluate_target_bytes(
    source: &Path,
    content_bytes: &[u8],
    target: &Path,
    store: &StateStore,
    adapter_id: Option<String>,
    merge_strategy: Option<String>,
) -> Result<SyncItem> {
    ensure_not_symlink(target)?;
    let src_sha = sha256_hex(content_bytes);
    let target_key = target.to_string_lossy().to_string();
    let last_synced = store.get_sync_sha(&target_key)?;
    let rendered_content = if adapter_id.is_some() {
        Some(content_bytes.to_vec())
    } else {
        None
    };

    if !target.exists() {
        return Ok(SyncItem {
            source_path: source.to_path_buf(),
            target_path: target.to_path_buf(),
            action: SyncActionKind::Create,
            source_sha256: src_sha,
            target_sha256: None,
            reason: "target does not exist".into(),
            rendered_content,
            adapter_id,
            merge_strategy,
        });
    }

    let dst_bytes = std::fs::read(target)?;
    let dst_sha = sha256_hex(&dst_bytes);

    if dst_sha == src_sha {
        return Ok(SyncItem {
            source_path: source.to_path_buf(),
            target_path: target.to_path_buf(),
            action: SyncActionKind::Skip,
            source_sha256: src_sha,
            target_sha256: Some(dst_sha),
            reason: "up to date".into(),
            rendered_content,
            adapter_id,
            merge_strategy,
        });
    }

    let action = match last_synced {
        Some(ref prev) if prev == &dst_sha => SyncActionKind::Update,
        _ => SyncActionKind::Conflict,
    };
    let reason = if action == SyncActionKind::Update {
        "source updated; target matches last synced hash".into()
    } else {
        "target modified externally or unmanaged (use --force to overwrite with backup)".into()
    };

    Ok(SyncItem {
        source_path: source.to_path_buf(),
        target_path: target.to_path_buf(),
        action,
        source_sha256: src_sha,
        target_sha256: Some(dst_sha),
        reason,
        rendered_content,
        adapter_id,
        merge_strategy,
    })
}

/// Transaction Source-of-Truth & Reconciliation:
/// - SQLite (`sync_backups` + `sync_transactions`) and on-disk `<backup_dir>/journal.json` are
///   reconciled explicitly. Absolute cross-store atomicity is NOT claimed; instead:
///   1. Commit persists `sync_backups` manifest, then SQLite `Committed`, then disk `Committed`.
///      Once `sync_backups` or SQLite `Committed` is durable, the transaction is treated as
///      `Committed` (never recovered as incomplete) even if a crash prevented updating disk `journal.json`.
///   2. Rollback/recovery reverts entries in reverse order (persisting `JournalEntryState::Reverted`
///      to disk after each entry), persists `RolledBack` to SQLite + deletes `sync_backups`, persists
///      `RolledBack` to disk, and only then removes `backup_dir`.
///   3. Corrupt journals in SQLite or on disk return an explicit `Validation` error instead of being ignored.
pub fn list_interrupted_syncs(
    paths: &AgentOsPaths,
    store: &StateStore,
) -> Result<Vec<SyncJournal>> {
    let mut db_by_id: BTreeMap<String, SyncJournal> = BTreeMap::new();
    for row in store.list_all_sync_transactions()? {
        let j: SyncJournal = serde_json::from_str(&row.journal_json).map_err(|e| {
            AgentOsError::Validation(format!("corrupt SQLite sync journal '{}': {e}", row.id))
        })?;
        db_by_id.insert(j.tx_id.clone(), j);
    }

    let mut disk_by_id: BTreeMap<String, SyncJournal> = BTreeMap::new();
    let backups_dir = paths.backups_dir();
    if backups_dir.is_dir() {
        for entry in std::fs::read_dir(&backups_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let jpath = entry.path().join("journal.json");
            if jpath.is_file() {
                let raw = std::fs::read_to_string(&jpath)?;
                let j: SyncJournal = serde_json::from_str(&raw).map_err(|e| {
                    AgentOsError::Validation(format!(
                        "corrupt disk sync journal at {}: {e}",
                        jpath.display()
                    ))
                })?;
                disk_by_id.insert(j.tx_id.clone(), j);
            }
        }
    }

    let mut all_ids: BTreeMap<String, ()> = BTreeMap::new();
    for id in db_by_id.keys().chain(disk_by_id.keys()) {
        all_ids.insert(id.clone(), ());
    }

    let mut incomplete = Vec::new();
    for tx_id in all_ids.keys() {
        let db_j = db_by_id.get(tx_id);
        let disk_j = disk_by_id.get(tx_id);
        let has_manifest = store.get_backup_manifest(Some(tx_id))?.is_some();

        let is_rolled_back = db_j.is_some_and(|j| j.status == SyncTxStatus::RolledBack)
            || disk_j.is_some_and(|j| j.status == SyncTxStatus::RolledBack);
        if is_rolled_back {
            continue;
        }

        let is_committed = db_j.is_some_and(|j| j.status == SyncTxStatus::Committed)
            || disk_j.is_some_and(|j| j.status == SyncTxStatus::Committed)
            || has_manifest;
        if is_committed {
            continue;
        }

        let merged = match (db_j, disk_j) {
            (Some(db), Some(disk)) => merge_incomplete_journals(db, disk),
            (Some(db), None) => db.clone(),
            (None, Some(disk)) => disk.clone(),
            (None, None) => continue,
        };
        if merged.status.is_incomplete() {
            incomplete.push(merged);
        }
    }

    Ok(incomplete)
}

fn merge_incomplete_journals(db: &SyncJournal, disk: &SyncJournal) -> SyncJournal {
    let mut merged = disk.clone();
    merged.status = match (db.status, disk.status) {
        (SyncTxStatus::RecoveryRequired, _) | (_, SyncTxStatus::RecoveryRequired) => {
            SyncTxStatus::RecoveryRequired
        }
        (SyncTxStatus::Applying, _) | (_, SyncTxStatus::Applying) => SyncTxStatus::Applying,
        _ => disk.status,
    };
    if db.entries.len() == merged.entries.len() {
        for (m, d) in merged.entries.iter_mut().zip(db.entries.iter()) {
            if d.state.rank() > m.state.rank() {
                m.state = d.state;
            }
        }
    }
    merged
}

/// Recovers an interrupted sync transaction (or the most recent one if `tx_id` is None).
pub fn recover_interrupted_sync(
    paths: &AgentOsPaths,
    store: &StateStore,
    tx_id: Option<&str>,
) -> Result<SyncRecoveryResult> {
    recover_interrupted_sync_with_options(paths, store, tx_id, false)
}

/// Recovers an interrupted sync transaction with optional `force` to overwrite/remove
/// targets that were modified externally after the interrupted sync.
pub fn recover_interrupted_sync_with_options(
    paths: &AgentOsPaths,
    store: &StateStore,
    tx_id: Option<&str>,
    force: bool,
) -> Result<SyncRecoveryResult> {
    let _lock = SyncLock::acquire_for_paths(paths)?;
    let incomplete = list_interrupted_syncs(paths, store)?;
    let mut journal = match tx_id {
        Some(id) => incomplete
            .into_iter()
            .find(|j| j.tx_id == id)
            .ok_or_else(|| {
                AgentOsError::NotFound(format!("interrupted sync transaction '{id}'"))
            })?,
        None => incomplete.into_iter().next_back().ok_or_else(|| {
            AgentOsError::NotFound("no interrupted sync transaction found to recover".into())
        })?,
    };

    let mut restored_entries = 0usize;
    let mut removed_entries = 0usize;

    let mut revert_hook = |entry: &SyncJournalEntry| -> Result<()> {
        if entry.was_created {
            removed_entries += 1;
        } else {
            restored_entries += 1;
        }
        Ok(())
    };

    let mut warnings = Vec::new();
    if let Err(err) = revert_journal_entries(
        paths,
        store,
        &mut journal,
        force,
        &mut warnings,
        Some(&mut revert_hook),
    ) {
        journal.status = SyncTxStatus::RecoveryRequired;
        let _ = persist_journal(&journal, store);
        return Err(AgentOsError::Runtime(format!(
            "recovery of interrupted sync '{}' failed ({err}); backups preserved in {}",
            journal.tx_id,
            journal.backup_dir.display()
        )));
    }

    journal.status = SyncTxStatus::RolledBack;
    persist_journal_sqlite(&journal, store)?;
    store.delete_backup_record(&journal.tx_id)?;
    persist_journal_disk(&journal)?;

    let backup_dir_cleaned = if journal.backup_dir.exists() {
        std::fs::remove_dir_all(&journal.backup_dir).is_ok()
    } else {
        true
    };

    Ok(SyncRecoveryResult {
        tx_id: journal.tx_id,
        restored_entries,
        removed_entries,
        backup_dir_cleaned,
        warnings,
    })
}

/// Applies `plan` transactionally with exclusive lock, durable write-ahead journal,
/// automatic backup, atomic writes, conflict protection, and automatic rollback on failure.
pub fn apply_sync(
    paths: &AgentOsPaths,
    store: &StateStore,
    plan: &SyncPlan,
    force: bool,
) -> Result<SyncApplyResult> {
    apply_sync_internal(paths, store, plan, force, SyncFaultHooks::default())
}

type BeforeWriteHook<'a> = &'a mut dyn FnMut(usize, &Path, &[u8]) -> Result<()>;
type PathHook<'a> = &'a mut dyn FnMut(usize, &Path) -> Result<()>;
type ManifestHook<'a> = &'a mut dyn FnMut() -> Result<()>;
type JournalEntryHook<'a> = &'a mut dyn FnMut(&SyncJournalEntry) -> Result<()>;
type RollbackEntryHook<'a> = &'a mut dyn FnMut(usize, &BackupManifestEntry) -> Result<()>;

#[derive(Default)]
struct SyncFaultHooks<'a> {
    before_write: Option<BeforeWriteHook<'a>>,
    after_write_before_db: Option<PathHook<'a>>,
    after_db_update: Option<PathHook<'a>>,
    before_manifest_save: Option<ManifestHook<'a>>,
    before_disk_commit: Option<ManifestHook<'a>>,
    on_rollback_entry: Option<JournalEntryHook<'a>>,
    simulate_crash_after_write_idx: Option<usize>,
}

fn apply_sync_internal(
    paths: &AgentOsPaths,
    store: &StateStore,
    plan: &SyncPlan,
    force: bool,
    mut hooks: SyncFaultHooks<'_>,
) -> Result<SyncApplyResult> {
    let _lock = SyncLock::acquire_for_paths(paths)?;

    let interrupted = list_interrupted_syncs(paths, store)?;
    if let Some(first) = interrupted.first() {
        return Err(AgentOsError::SyncConflict(format!(
            "interrupted sync transaction '{}' detected (status={}); run recovery before starting a new sync",
            first.tx_id,
            first.status.as_str()
        )));
    }

    if plan.conflicts > 0 && !force {
        return Err(AgentOsError::SyncConflict(format!(
            "{} sync conflict(s) detected; inspect diffs before using --force",
            plan.conflicts
        )));
    }

    let actionable: Vec<&SyncItem> = plan
        .items
        .iter()
        .filter(|i| match i.action {
            SyncActionKind::Create | SyncActionKind::Update => true,
            SyncActionKind::Conflict => force,
            SyncActionKind::Skip => false,
        })
        .collect();

    if actionable.is_empty() {
        return Ok(SyncApplyResult {
            backup_id: None,
            created: 0,
            updated: 0,
            skipped: plan.items.len(),
        });
    }

    // Phase 1: Pre-flight validation & content reads (no target mutations yet).
    let mut staged: Vec<(&SyncItem, Vec<u8>, bool)> = Vec::with_capacity(actionable.len());
    for item in &actionable {
        ensure_target_in_scope(paths, &item.target_path)?;
        ensure_target_path_safe(paths, &item.target_path)?;

        let content = match &item.rendered_content {
            Some(bytes) => bytes.clone(),
            None => std::fs::read(&item.source_path)?,
        };
        let current_src_sha = sha256_hex(&content);
        if current_src_sha != item.source_sha256 {
            return Err(AgentOsError::SyncConflict(format!(
                "source changed since plan was built: {}",
                item.source_path.display()
            )));
        }

        let exists_now = item.target_path.exists();
        if exists_now {
            let current_dst_sha = sha256_hex(&std::fs::read(&item.target_path)?);
            if item.target_sha256.as_deref() != Some(current_dst_sha.as_str()) {
                return Err(AgentOsError::SyncConflict(format!(
                    "target changed since plan was built: {}",
                    item.target_path.display()
                )));
            }
        } else if item.target_sha256.is_some() {
            return Err(AgentOsError::SyncConflict(format!(
                "target disappeared since plan was built: {}",
                item.target_path.display()
            )));
        }

        staged.push((item, content, !exists_now));
    }

    // Phase 2: Stage all backups on disk before writing any target.
    let backup_id = format!("sync-{}", Utc::now().format("%Y%m%dT%H%M%S%.6fZ"));
    let backup_dir = paths.backups_dir().join(&backup_id);
    std::fs::create_dir_all(&backup_dir)?;

    let mut prepared_backups: Vec<Option<String>> = Vec::with_capacity(staged.len());
    for (idx, (item, _, was_created)) in staged.iter().enumerate() {
        if !*was_created {
            let bpath = backup_dir.join(format!("{idx}.bak"));
            std::fs::copy(&item.target_path, &bpath)?;
            let bak_sha = sha256_hex(&std::fs::read(&bpath)?);
            if item.target_sha256.as_deref() != Some(bak_sha.as_str()) {
                let _ = std::fs::remove_dir_all(&backup_dir);
                return Err(AgentOsError::Validation(format!(
                    "backup integrity mismatch for {}",
                    item.target_path.display()
                )));
            }
            prepared_backups.push(Some(bpath.to_string_lossy().to_string()));
        } else {
            prepared_backups.push(None);
        }
    }

    // Phase 2.5: Capture prior SQLite `sync_state` independently from disk and persist durable
    // write-ahead journal BEFORE mutating any target or SQLite state.
    let mut journal_entries: Vec<SyncJournalEntry> = Vec::with_capacity(staged.len());
    for ((item, _, was_created), backup_path) in staged.iter().zip(prepared_backups.iter()) {
        let target_key = item.target_path.to_string_lossy().to_string();
        let previous_sync_state = match store.get_sync_state(&target_key)? {
            Some(rec) => PreviousSyncState::Present(rec),
            None => PreviousSyncState::Absent,
        };
        journal_entries.push(SyncJournalEntry {
            target_path: target_key,
            source_path: item.source_path.to_string_lossy().to_string(),
            backup_path: backup_path.clone(),
            was_created: *was_created,
            previous_sha256: item.target_sha256.clone(),
            new_sha256: item.source_sha256.clone(),
            state: JournalEntryState::Pending,
            previous_sync_state,
        });
    }

    let mut journal = SyncJournal {
        tx_id: backup_id.clone(),
        status: SyncTxStatus::Prepared,
        backup_dir: backup_dir.clone(),
        entries: journal_entries,
    };
    if let Err(e) = persist_journal(&journal, store) {
        let _ = std::fs::remove_dir_all(&backup_dir);
        return Err(e);
    }

    // Phase 3: Apply writes with write-ahead entry states; revert all started entries on failure.
    journal.status = SyncTxStatus::Applying;
    persist_journal(&journal, store)?;

    let mut created = 0usize;
    let mut updated = 0usize;

    for (idx, (item, content, was_created)) in staged.into_iter().enumerate() {
        let step_result: Result<()> = (|| {
            if let Some(ref mut hook) = hooks.before_write {
                hook(idx, &item.target_path, &content)?;
            }

            // Mark WriteStarted on durable journal BEFORE modifying the filesystem target.
            journal.entries[idx].state = JournalEntryState::WriteStarted;
            persist_journal_disk(&journal)?;

            atomic_write(&item.target_path, &content)?;

            journal.entries[idx].state = JournalEntryState::Written;
            persist_journal_disk(&journal)?;

            if hooks.simulate_crash_after_write_idx == Some(idx) {
                return Err(AgentOsError::Runtime("simulated_crash".into()));
            }

            if let Some(ref mut hook) = hooks.after_write_before_db {
                hook(idx, &item.target_path)?;
            }

            let target_key = item.target_path.to_string_lossy().to_string();
            let source_key = item.source_path.to_string_lossy().to_string();
            store.set_sync_state(&target_key, &source_key, &item.source_sha256)?;

            journal.entries[idx].state = JournalEntryState::StateUpdated;
            persist_journal(&journal, store)?;

            if let Some(ref mut hook) = hooks.after_db_update {
                hook(idx, &item.target_path)?;
            }

            Ok(())
        })();

        if let Err(err) = step_result {
            // If simulating unexpected process crash, stop immediately leaving journal + backups intact for recovery.
            if hooks.simulate_crash_after_write_idx == Some(idx) {
                return Err(err);
            }

            let mut warnings = Vec::new();
            match revert_journal_entries(
                paths,
                store,
                &mut journal,
                force,
                &mut warnings,
                hooks.on_rollback_entry.take(),
            ) {
                Ok(()) => {
                    journal.status = SyncTxStatus::RolledBack;
                    let _ = persist_journal_sqlite(&journal, store);
                    let _ = persist_journal_disk(&journal);
                    let _ = std::fs::remove_dir_all(&backup_dir);
                    return Err(AgentOsError::Runtime(format!(
                        "sync failed at item #{idx} ({}); partial changes were automatically rolled back: {err}",
                        item.target_path.display()
                    )));
                }
                Err(revert_err) => {
                    journal.status = SyncTxStatus::RecoveryRequired;
                    let _ = persist_journal(&journal, store);
                    return Err(AgentOsError::Runtime(format!(
                        "sync failed at item #{idx} ({err}) and automatic rollback failed ({revert_err}); backups preserved as '{backup_id}'"
                    )));
                }
            }
        }

        if was_created {
            created += 1;
        } else {
            updated += 1;
        }
    }

    let applied_manifest: Vec<BackupManifestEntry> = journal
        .entries
        .iter()
        .map(|e| BackupManifestEntry {
            target_path: e.target_path.clone(),
            backup_path: e.backup_path.clone(),
            was_created: e.was_created,
            previous_sha256: e.previous_sha256.clone(),
            new_sha256: e.new_sha256.clone(),
            source_path: e.source_path.clone(),
            previous_sync_state: e.previous_sync_state.clone(),
        })
        .collect();

    let commit_res: Result<()> = (|| {
        if let Some(ref mut hook) = hooks.before_manifest_save {
            hook()?;
        }
        store.save_backup_manifest(&backup_id, &applied_manifest)?;
        Ok(())
    })();

    if let Err(err) = commit_res {
        let mut warnings = Vec::new();
        match revert_journal_entries(
            paths,
            store,
            &mut journal,
            force,
            &mut warnings,
            hooks.on_rollback_entry.take(),
        ) {
            Ok(()) => {
                journal.status = SyncTxStatus::RolledBack;
                let _ = persist_journal_sqlite(&journal, store);
                let _ = persist_journal_disk(&journal);
                let _ = std::fs::remove_dir_all(&backup_dir);
                return Err(AgentOsError::Runtime(format!(
                    "failed to commit sync manifest ({err}); changes were automatically rolled back"
                )));
            }
            Err(revert_err) => {
                journal.status = SyncTxStatus::RecoveryRequired;
                let _ = persist_journal(&journal, store);
                return Err(AgentOsError::Runtime(format!(
                    "failed to commit sync manifest ({err}) and rollback failed ({revert_err}); backups preserved as '{backup_id}'"
                )));
            }
        }
    }

    journal.status = SyncTxStatus::Committed;
    persist_journal_sqlite(&journal, store)?;
    if let Some(ref mut hook) = hooks.before_disk_commit {
        hook()?;
    }
    persist_journal_disk(&journal)?;

    let skipped = plan.items.len().saturating_sub(created + updated);
    Ok(SyncApplyResult {
        backup_id: Some(backup_id),
        created,
        updated,
        skipped,
    })
}

fn persist_journal_disk(journal: &SyncJournal) -> Result<()> {
    let jpath = journal.backup_dir.join("journal.json");
    let json = serde_json::to_vec_pretty(journal)
        .map_err(|e| AgentOsError::Validation(format!("failed to serialize sync journal: {e}")))?;
    atomic_write(&jpath, &json)
}

fn persist_journal_sqlite(journal: &SyncJournal, store: &StateStore) -> Result<()> {
    let json_str = serde_json::to_string(journal)
        .map_err(|e| AgentOsError::Validation(format!("failed to serialize sync journal: {e}")))?;
    store.upsert_sync_transaction(
        &journal.tx_id,
        journal.status.as_str(),
        &journal.backup_dir.to_string_lossy(),
        &json_str,
    )
}

fn persist_journal(journal: &SyncJournal, store: &StateStore) -> Result<()> {
    persist_journal_disk(journal)?;
    persist_journal_sqlite(journal, store)
}

fn restore_previous_sync_state(
    store: &StateStore,
    target_path: &str,
    previous_sync_state: &PreviousSyncState,
    warnings: &mut Vec<String>,
) -> Result<()> {
    match previous_sync_state {
        PreviousSyncState::Present(rec) => store.restore_sync_state(rec),
        PreviousSyncState::Absent => store.remove_sync_state(target_path),
        PreviousSyncState::UnknownLegacy => {
            warnings.push(format!(
                "legacy sync journal/manifest for '{target_path}' lacks prior SQLite sync_state evidence; cleared sync_state instead of assuming prior state"
            ));
            store.remove_sync_state(target_path)
        }
    }
}

fn revert_journal_entries(
    paths: &AgentOsPaths,
    store: &StateStore,
    journal: &mut SyncJournal,
    force: bool,
    warnings: &mut Vec<String>,
    mut hook: Option<JournalEntryHook<'_>>,
) -> Result<()> {
    for idx in (0..journal.entries.len()).rev() {
        if matches!(
            journal.entries[idx].state,
            JournalEntryState::Pending | JournalEntryState::Reverted
        ) {
            continue;
        }
        if let Some(ref mut cb) = hook {
            cb(&journal.entries[idx])?;
        }
        let target_path = journal.entries[idx].target_path.clone();
        let backup_path = journal.entries[idx].backup_path.clone();
        let was_created = journal.entries[idx].was_created;
        let previous_sha256 = journal.entries[idx].previous_sha256.clone();
        let new_sha256 = journal.entries[idx].new_sha256.clone();
        let previous_sync_state = journal.entries[idx].previous_sync_state.clone();

        let target = Path::new(&target_path);
        ensure_target_in_scope(paths, target)?;
        ensure_target_path_safe(paths, target)?;

        if was_created {
            if target.exists() {
                let current_sha = sha256_hex(&std::fs::read(target)?);
                if current_sha != new_sha256 && !force {
                    return Err(AgentOsError::SyncConflict(format!(
                        "file created by interrupted sync was modified externally: {} (pass --force to discard external edits)",
                        target.display()
                    )));
                }
                std::fs::remove_file(target)?;
                if let Some(parent) = target.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
            restore_previous_sync_state(store, &target_path, &previous_sync_state, warnings)?;
        } else if let Some(ref bpath) = backup_path {
            let bp = Path::new(bpath);
            ensure_path_within_root(&paths.backups_dir(), bp)?;
            let bytes = std::fs::read(bp)?;
            if let Some(ref prev_sha) = previous_sha256 {
                let actual = sha256_hex(&bytes);
                if &actual != prev_sha {
                    return Err(AgentOsError::Validation(format!(
                        "backup file corrupted during recovery for {}",
                        bp.display()
                    )));
                }
            }
            if target.exists() {
                let current_sha = sha256_hex(&std::fs::read(target)?);
                let already_original = previous_sha256.as_deref() == Some(current_sha.as_str());
                if !already_original {
                    if current_sha != new_sha256 && !force {
                        return Err(AgentOsError::SyncConflict(format!(
                            "file updated by interrupted sync was modified externally: {} (pass --force to overwrite with backup)",
                            target.display()
                        )));
                    }
                    atomic_write(target, &bytes)?;
                }
            } else if force {
                atomic_write(target, &bytes)?;
            } else {
                return Err(AgentOsError::SyncConflict(format!(
                    "file updated by interrupted sync was deleted externally: {} (pass --force to restore from backup)",
                    target.display()
                )));
            }
            restore_previous_sync_state(store, &target_path, &previous_sync_state, warnings)?;
        } else {
            return Err(AgentOsError::Validation(format!(
                "sync journal entry missing backup_path for updated target {}",
                target_path
            )));
        }

        journal.entries[idx].state = JournalEntryState::Reverted;
        persist_journal_disk(journal)?;
    }
    Ok(())
}

/// Rolls back a previous sync backup (or the latest one if `backup_id` is None).
/// Verifies backup integrity, path scope, symlinks/junctions, and post-sync modifications for
/// ALL targets (both created and updated) before mutating disk.
pub fn rollback_sync(
    paths: &AgentOsPaths,
    store: &StateStore,
    backup_id: Option<&str>,
) -> Result<String> {
    rollback_sync_with_options(paths, store, backup_id, false)
}

pub fn rollback_sync_with_options(
    paths: &AgentOsPaths,
    store: &StateStore,
    backup_id: Option<&str>,
    force: bool,
) -> Result<String> {
    rollback_sync_internal(paths, store, backup_id, force, None)
}

fn rollback_sync_internal(
    paths: &AgentOsPaths,
    store: &StateStore,
    backup_id: Option<&str>,
    force: bool,
    on_entry: Option<RollbackEntryHook<'_>>,
) -> Result<String> {
    let _lock = SyncLock::acquire_for_paths(paths)?;

    let (id, entries) = store
        .get_backup_manifest(backup_id)?
        .ok_or_else(|| AgentOsError::NotFound("no sync backup found to rollback".into()))?;

    // Pre-flight verification of every manifest entry before touching disk.
    for entry in &entries {
        let target = Path::new(&entry.target_path);
        ensure_target_in_scope(paths, target)?;
        ensure_target_path_safe(paths, target)?;

        if !force {
            let already_reverted = if entry.was_created {
                !target.exists()
            } else if target.exists() {
                let current_sha = sha256_hex(&std::fs::read(target)?);
                entry.previous_sha256.as_deref() == Some(current_sha.as_str())
            } else {
                false
            };

            if !already_reverted {
                // Check whether a newer sync transaction has superseded this target.
                if let Some(db_sha) = store.get_sync_sha(&entry.target_path)? {
                    if db_sha != entry.new_sha256 {
                        return Err(AgentOsError::SyncConflict(format!(
                            "target was updated by a newer sync transaction: {} (re-run rollback with --force to override)",
                            target.display()
                        )));
                    }
                }
                if target.exists() {
                    let current_sha = sha256_hex(&std::fs::read(target)?);
                    if current_sha != entry.new_sha256 {
                        let kind = if entry.was_created {
                            "created"
                        } else {
                            "updated"
                        };
                        return Err(AgentOsError::SyncConflict(format!(
                            "file {kind} by sync was modified afterwards: {} (re-run rollback with --force to discard post-sync edits)",
                            target.display()
                        )));
                    }
                } else if !entry.was_created {
                    return Err(AgentOsError::SyncConflict(format!(
                        "file updated by sync was deleted afterwards: {} (re-run rollback with --force to restore from backup)",
                        target.display()
                    )));
                }
            }
        }

        if !entry.was_created {
            let Some(ref bpath) = entry.backup_path else {
                return Err(AgentOsError::Validation(format!(
                    "backup manifest '{id}' missing backup_path for updated target {}",
                    entry.target_path
                )));
            };
            let bp = Path::new(bpath);
            ensure_path_within_root(&paths.backups_dir(), bp)?;
            if !bp.is_file() {
                return Err(AgentOsError::NotFound(format!(
                    "backup file missing for rollback: {}",
                    bp.display()
                )));
            }
            if let Some(ref prev_sha) = entry.previous_sha256 {
                let actual_sha = sha256_hex(&std::fs::read(bp)?);
                if &actual_sha != prev_sha {
                    return Err(AgentOsError::Validation(format!(
                        "backup file corrupted (SHA-256 mismatch) for {}",
                        bp.display()
                    )));
                }
            }
        }
    }

    let mut warnings = Vec::new();
    revert_manifest_entries(paths, store, &entries, &mut warnings, on_entry)?;
    store.delete_backup_record(&id)?;
    let _ = store.delete_sync_transaction(&id);
    let bdir = paths.backups_dir().join(&id);
    if bdir.is_dir() {
        let _ = std::fs::remove_dir_all(&bdir);
    }
    Ok(id)
}

fn revert_manifest_entries(
    paths: &AgentOsPaths,
    store: &StateStore,
    entries: &[BackupManifestEntry],
    warnings: &mut Vec<String>,
    mut on_entry: Option<RollbackEntryHook<'_>>,
) -> Result<()> {
    for (rev_idx, entry) in entries.iter().rev().enumerate() {
        if let Some(ref mut cb) = on_entry {
            cb(rev_idx, entry)?;
        }
        let target = Path::new(&entry.target_path);
        ensure_target_in_scope(paths, target)?;
        ensure_target_path_safe(paths, target)?;
        if entry.was_created {
            if target.exists() {
                std::fs::remove_file(target)?;
                if let Some(parent) = target.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
            restore_previous_sync_state(
                store,
                &entry.target_path,
                &entry.previous_sync_state,
                warnings,
            )?;
        } else if let Some(ref bpath) = entry.backup_path {
            let bp = Path::new(bpath);
            let bytes = std::fs::read(bp)?;
            atomic_write(target, &bytes)?;
            restore_previous_sync_state(
                store,
                &entry.target_path,
                &entry.previous_sync_state,
                warnings,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn ensure_target_in_scope(paths: &AgentOsPaths, target: &Path) -> Result<()> {
    let skills_root = paths.target_home.join(".agents").join("skills");
    let gemini_md = paths.target_home.join(".gemini").join("GEMINI.md");
    let codex_agents = paths.target_home.join(".codex").join("AGENTS.md");
    let home_root = &paths.agentos_home;
    if target.starts_with(&skills_root)
        || target.starts_with(home_root)
        || target == gemini_md
        || target == codex_agents
    {
        Ok(())
    } else {
        Err(AgentOsError::PathSafety(format!(
            "sync target is outside managed AgentOS scope: {}",
            target.display()
        )))
    }
}

fn ensure_target_path_safe(paths: &AgentOsPaths, target: &Path) -> Result<()> {
    if target.starts_with(&paths.agentos_home) {
        ensure_path_within_root(&paths.agentos_home, target)
    } else if target.starts_with(&paths.target_home) {
        ensure_path_within_root(&paths.target_home, target)
    } else {
        Err(AgentOsError::PathSafety(format!(
            "sync target is outside allowed roots: {}",
            target.display()
        )))
    }
}

fn atomic_write(target: &Path, bytes: &[u8]) -> Result<()> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    ensure_not_symlink(target)?;
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp = parent.join(format!(
        ".{}.{}.{}.tmp",
        target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("agentos"),
        pid,
        seq
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut s = String::with_capacity(digest.len() * 2);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup_demo_env(files: &[(&str, &str)]) -> (TempDir, AgentOsPaths, StateStore) {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        let target_home = tmp.path().join("target_home");
        std::fs::create_dir_all(repo.join("config")).unwrap();
        std::fs::write(
            repo.join("config/defaults.toml"),
            "[general]\ndefault_profile=\"balanced\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("bots")).unwrap();
        for (rel, body) in files {
            let p = repo.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let paths = AgentOsPaths {
            repo_root: repo,
            agentos_home: home,
            target_home,
        };
        let store = StateStore::open(&paths.state_db_path()).unwrap();
        (tmp, paths, store)
    }

    #[test]
    fn sync_detects_conflict_and_supports_rollback() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/demo/SKILL.md",
            "---\nname: demo\ndescription: Demo skill.\n---\n\n# Demo v1\n",
        )]);

        let plan1 = plan_sync(&paths, &store, false).unwrap();
        let res1 = apply_sync(&paths, &store, &plan1, false).unwrap();
        assert_eq!(res1.created, 1);

        let dest = paths.target_home.join(".agents/skills/demo/SKILL.md");
        std::fs::write(&dest, "user custom edit").unwrap();
        let plan2 = plan_sync(&paths, &store, false).unwrap();
        assert_eq!(plan2.conflicts, 1);
        assert!(apply_sync(&paths, &store, &plan2, false).is_err());

        let res2 = apply_sync(&paths, &store, &plan2, true).unwrap();
        assert_eq!(res2.updated, 1);
        rollback_sync(&paths, &store, res2.backup_id.as_deref()).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "user custom edit");
    }

    #[test]
    fn fault_before_write_leaves_disk_and_db_clean() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha\n",
        )]);
        let plan = plan_sync(&paths, &store, true).unwrap();
        let mut hook = |idx: usize, _t: &Path, _b: &[u8]| -> Result<()> {
            if idx == 0 {
                return Err(AgentOsError::Runtime("injected before_write".into()));
            }
            Ok(())
        };
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                before_write: Some(&mut hook),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("automatically rolled back"));
        let dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md");
        assert!(!dest.exists());
        assert!(store
            .get_sync_sha(&dest.to_string_lossy())
            .unwrap()
            .is_none());
        assert!(list_interrupted_syncs(&paths, &store).unwrap().is_empty());
    }

    #[test]
    fn fault_after_write_before_sqlite_rolls_back_written_file() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )]);
        let dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, "original").unwrap();

        let plan = plan_sync(&paths, &store, true).unwrap();
        let mut hook = |idx: usize, _t: &Path| -> Result<()> {
            if idx == 0 {
                return Err(AgentOsError::Runtime(
                    "injected after_write_before_db".into(),
                ));
            }
            Ok(())
        };
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                after_write_before_db: Some(&mut hook),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("automatically rolled back"));
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "original");
        assert!(store
            .get_sync_sha(&dest.to_string_lossy())
            .unwrap()
            .is_none());
    }

    #[test]
    fn fault_after_sqlite_update_rolls_back_file_and_db() {
        let (_tmp, paths, store) = setup_demo_env(&[
            (
                "skills/global/alpha/SKILL.md",
                "---\nname: alpha\ndescription: A.\n---\n# Alpha\n",
            ),
            (
                "skills/global/beta/SKILL.md",
                "---\nname: beta\ndescription: B.\n---\n# Beta\n",
            ),
        ]);
        let plan = plan_sync(&paths, &store, true).unwrap();
        let mut hook = |idx: usize, _t: &Path| -> Result<()> {
            if idx == 0 {
                return Err(AgentOsError::Runtime("injected after_db_update".into()));
            }
            Ok(())
        };
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                after_db_update: Some(&mut hook),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("automatically rolled back"));
        let alpha_dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        assert!(!alpha_dest.exists());
        assert!(store
            .get_sync_sha(&alpha_dest.to_string_lossy())
            .unwrap()
            .is_none());
    }

    #[test]
    fn fault_on_manifest_save_rolls_back_and_preserves_backup_if_revert_fails() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha\n",
        )]);
        let plan = plan_sync(&paths, &store, true).unwrap();
        let mut manifest_hook = || -> Result<()> {
            Err(AgentOsError::Runtime(
                "injected manifest save failure".into(),
            ))
        };
        let mut rb_hook = |_e: &SyncJournalEntry| -> Result<()> {
            Err(AgentOsError::Runtime("injected rollback failure".into()))
        };
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                before_manifest_save: Some(&mut manifest_hook),
                on_rollback_entry: Some(&mut rb_hook),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("backups preserved"));
        let interrupted = list_interrupted_syncs(&paths, &store).unwrap();
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].status, SyncTxStatus::RecoveryRequired);
        assert!(interrupted[0].backup_dir.is_dir());
    }

    #[test]
    fn fault_during_rollback_preserves_backups_and_marks_recovery_required() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )]);
        let dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, "original").unwrap();
        let plan = plan_sync(&paths, &store, true).unwrap();

        let mut fail_db = |idx: usize, _t: &Path| -> Result<()> {
            if idx == 0 {
                return Err(AgentOsError::Runtime("injected failure".into()));
            }
            Ok(())
        };
        let mut fail_rb = |_e: &SyncJournalEntry| -> Result<()> {
            Err(AgentOsError::Runtime("injected rollback failure".into()))
        };
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                after_write_before_db: Some(&mut fail_db),
                on_rollback_entry: Some(&mut fail_rb),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("backups preserved"));

        let incomplete = list_interrupted_syncs(&paths, &store).unwrap();
        assert_eq!(incomplete.len(), 1);
        assert_eq!(incomplete[0].status, SyncTxStatus::RecoveryRequired);
        assert!(incomplete[0].backup_dir.join("0.bak").is_file());
    }

    #[test]
    fn unexpected_process_termination_detected_and_recovered() {
        let (_tmp, paths, store) = setup_demo_env(&[
            (
                "skills/global/alpha/SKILL.md",
                "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
            ),
            (
                "skills/global/beta/SKILL.md",
                "---\nname: beta\ndescription: B.\n---\n# Beta v1\n",
            ),
        ]);
        let alpha_dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        std::fs::create_dir_all(alpha_dest.parent().unwrap()).unwrap();
        std::fs::write(&alpha_dest, "original alpha").unwrap();

        let plan = plan_sync(&paths, &store, true).unwrap();
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                simulate_crash_after_write_idx: Some(1),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("simulated_crash"));

        // New sync MUST be blocked until recovery runs.
        let plan_new = plan_sync(&paths, &store, true).unwrap();
        let blocked = apply_sync(&paths, &store, &plan_new, true).unwrap_err();
        assert!(matches!(blocked, AgentOsError::SyncConflict(_)));

        // Recovery restores alpha and removes beta.
        let rec = recover_interrupted_sync(&paths, &store, None).unwrap();
        assert_eq!(rec.restored_entries, 1);
        assert_eq!(rec.removed_entries, 1);
        assert!(rec.backup_dir_cleaned);
        assert_eq!(
            std::fs::read_to_string(&alpha_dest).unwrap(),
            "original alpha"
        );
        assert!(!paths
            .target_home
            .join(".agents/skills/beta/SKILL.md")
            .exists());
    }

    #[test]
    fn concurrent_sync_rejected_by_lock() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha\n",
        )]);
        let _held = SyncLock::acquire(&paths.agentos_home).unwrap();
        let plan = plan_sync(&paths, &store, true).unwrap();
        let err = apply_sync(&paths, &store, &plan, false).unwrap_err();
        assert!(matches!(err, AgentOsError::SyncConflict(_)));
        assert!(err.to_string().contains("sync.lock"));
    }

    #[test]
    fn rollback_protects_post_sync_edits_on_created_and_updated_files() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/newskill/SKILL.md",
            "---\nname: newskill\ndescription: New.\n---\n# New v1\n",
        )]);
        let dest = paths.target_home.join(".agents/skills/newskill/SKILL.md");

        // 1. Created file edited post-sync
        let plan1 = plan_sync(&paths, &store, true).unwrap();
        let res1 = apply_sync(&paths, &store, &plan1, false).unwrap();
        std::fs::write(&dest, "post-sync user edit on created").unwrap();
        let err1 = rollback_sync(&paths, &store, res1.backup_id.as_deref()).unwrap_err();
        assert!(matches!(err1, AgentOsError::SyncConflict(_)));
        assert!(dest.exists());

        // 2. Updated file edited post-sync
        std::fs::write(
            paths.repo_root.join("skills/global/newskill/SKILL.md"),
            "---\nname: newskill\ndescription: New.\n---\n# New v2\n",
        )
        .unwrap();
        let plan2 = plan_sync(&paths, &store, true).unwrap();
        let res2 = apply_sync(&paths, &store, &plan2, true).unwrap();
        std::fs::write(&dest, "post-sync user edit on updated").unwrap();
        let err2 = rollback_sync(&paths, &store, res2.backup_id.as_deref()).unwrap_err();
        assert!(matches!(err2, AgentOsError::SyncConflict(_)));
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "post-sync user edit on updated"
        );

        // Forced rollback restores pre-sync content
        rollback_sync_with_options(&paths, &store, res2.backup_id.as_deref(), true).unwrap();
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "post-sync user edit on created"
        );
    }

    #[test]
    fn rollback_old_tx_rejected_when_superseded_by_newer_tx() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# v1\n",
        )]);
        let plan1 = plan_sync(&paths, &store, true).unwrap();
        let res1 = apply_sync(&paths, &store, &plan1, false).unwrap();

        std::fs::write(
            paths.repo_root.join("skills/global/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: A.\n---\n# v2\n",
        )
        .unwrap();
        let plan2 = plan_sync(&paths, &store, true).unwrap();
        let _res2 = apply_sync(&paths, &store, &plan2, false).unwrap();

        let err = rollback_sync(&paths, &store, res1.backup_id.as_deref()).unwrap_err();
        assert!(matches!(err, AgentOsError::SyncConflict(_)));
    }

    #[test]
    fn rollback_rejects_corrupt_missing_out_of_scope_and_partial_preserves_backup() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# v2\n",
        )]);
        let dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, "v1").unwrap();

        let plan = plan_sync(&paths, &store, true).unwrap();
        let res = apply_sync(&paths, &store, &plan, true).unwrap();
        let bid = res.backup_id.as_deref().unwrap();
        let bpath = paths.backups_dir().join(bid).join("0.bak");

        // Partial rollback failure preserves backup file and DB record
        let mut fail_rb = |_i: usize, _e: &BackupManifestEntry| -> Result<()> {
            Err(AgentOsError::Runtime(
                "injected partial rollback failure".into(),
            ))
        };
        assert!(
            rollback_sync_internal(&paths, &store, Some(bid), false, Some(&mut fail_rb)).is_err()
        );
        assert!(bpath.is_file());
        assert!(store.get_backup_manifest(Some(bid)).unwrap().is_some());

        // Corrupt backup -> Validation error
        std::fs::write(&bpath, "corrupted").unwrap();
        let err_corrupt = rollback_sync(&paths, &store, Some(bid)).unwrap_err();
        assert!(matches!(err_corrupt, AgentOsError::Validation(_)));

        // Missing backup -> NotFound error
        std::fs::remove_file(&bpath).unwrap();
        let err_missing = rollback_sync(&paths, &store, Some(bid)).unwrap_err();
        assert!(matches!(err_missing, AgentOsError::NotFound(_)));

        // Out-of-scope target check
        let outside = paths.repo_root.join("outside.txt");
        let err_scope = ensure_target_in_scope(&paths, &outside).unwrap_err();
        assert!(matches!(err_scope, AgentOsError::PathSafety(_)));
    }

    #[cfg(windows)]
    #[test]
    fn rollback_rejects_windows_junction_ancestor() {
        let (tmp, paths, store) = setup_demo_env(&[]);
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let skills_dir = paths.target_home.join(".agents").join("skills");
        std::fs::create_dir_all(&skills_dir).unwrap();
        let junc = skills_dir.join("evil");
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(out.status.success());

        let target = junc.join("SKILL.md");
        store
            .save_backup_manifest(
                "b-junc",
                &[BackupManifestEntry {
                    target_path: target.to_string_lossy().to_string(),
                    backup_path: None,
                    was_created: true,
                    previous_sha256: None,
                    new_sha256: "abc".into(),
                    source_path: "src".into(),
                    previous_sync_state: PreviousSyncState::Absent,
                }],
            )
            .unwrap();
        let err = rollback_sync(&paths, &store, Some("b-junc")).unwrap_err();
        assert!(matches!(err, AgentOsError::PathSafety(_)));
    }

    #[test]
    fn syncs_full_skill_tree_and_preserves_personal_instructions_via_adapters() {
        let (_tmp, paths, store) = setup_demo_env(&[
            (
                "skills/global/demo/SKILL.md",
                "---\nname: demo\ndescription: Demo.\n---\n# Demo\n",
            ),
            ("skills/global/demo/references/guide.md", "# Ref Guide\n"),
            (
                "skills/global/demo/scripts/helper.sh",
                "#!/bin/sh\nexit 1\n",
            ),
            ("skills/global/demo/assets/schema.json", "{\"ok\":true}\n"),
            ("instructions/global.md", "# AgentOS Global\n- Rule A\n"),
            (
                "adapters/antigravity/adapter.toml",
                include_str!("../../../adapters/antigravity/adapter.toml"),
            ),
            (
                "adapters/codex/adapter.toml",
                include_str!("../../../adapters/codex/adapter.toml"),
            ),
        ]);

        // Pre-existing personal instructions in temp target_home (never real HOME)
        let gemini_md = paths.target_home.join(".gemini/GEMINI.md");
        std::fs::create_dir_all(gemini_md.parent().unwrap()).unwrap();
        std::fs::write(&gemini_md, "# Personal Gemini Rules\nKeep my tone.\n").unwrap();

        let plan = plan_sync(&paths, &store, false).unwrap();
        assert_eq!(plan.conflicts, 0);
        let res = apply_sync(&paths, &store, &plan, false).unwrap();
        assert!(res.created >= 4);
        assert_eq!(res.updated, 1);

        // Full skill tree synced without executing scripts
        assert!(paths
            .target_home
            .join(".agents/skills/demo/references/guide.md")
            .is_file());
        assert!(paths
            .target_home
            .join(".agents/skills/demo/scripts/helper.sh")
            .is_file());
        assert!(paths
            .target_home
            .join(".agents/skills/demo/assets/schema.json")
            .is_file());

        // Personal instructions preserved and managed block added
        let merged = std::fs::read_to_string(&gemini_md).unwrap();
        assert!(merged.contains("# Personal Gemini Rules"));
        assert!(merged.contains("<!-- AGENTOS:BEGIN -->"));
        assert!(merged.contains("# AgentOS Global"));
        assert!(paths.target_home.join(".codex/AGENTS.md").is_file());
    }

    #[test]
    fn rejects_credential_file_inside_skill_tree() {
        let (_tmp, paths, store) = setup_demo_env(&[
            (
                "skills/global/demo/SKILL.md",
                "---\nname: demo\ndescription: Demo.\n---\n# Demo\n",
            ),
            ("skills/global/demo/assets/.env", "API_KEY=secret\n"),
        ]);
        let err = plan_sync(&paths, &store, true).unwrap_err();
        assert!(matches!(err, AgentOsError::SecurityViolation(_)));
    }

    #[test]
    fn corrupt_disk_journal_returns_explicit_validation_error() {
        let (_tmp, paths, store) = setup_demo_env(&[]);
        let bdir = paths.backups_dir().join("sync-corrupt");
        std::fs::create_dir_all(&bdir).unwrap();
        std::fs::write(bdir.join("journal.json"), "{ not valid json").unwrap();

        let err = list_interrupted_syncs(&paths, &store).unwrap_err();
        assert!(matches!(err, AgentOsError::Validation(_)));
    }

    #[test]
    fn fault_between_sqlite_commit_and_disk_commit_not_recovered_as_incomplete() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v1\n",
        )]);
        let plan = plan_sync(&paths, &store, true).unwrap();
        let mut fail_disk_commit = || -> Result<()> {
            Err(AgentOsError::Runtime(
                "injected crash before disk commit".into(),
            ))
        };

        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            false,
            SyncFaultHooks {
                before_disk_commit: Some(&mut fail_disk_commit),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err
            .to_string()
            .contains("injected crash before disk commit"));

        // Because SQLite already persisted Committed + backup manifest, reconciliation MUST NOT
        // treat this transaction as incomplete or revert it.
        assert!(list_interrupted_syncs(&paths, &store).unwrap().is_empty());
        assert!(paths
            .target_home
            .join(".agents/skills/alpha/SKILL.md")
            .is_file());
    }

    #[test]
    fn recovery_protects_external_user_modifications_unless_forced() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )]);
        let dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, "original").unwrap();

        let plan = plan_sync(&paths, &store, true).unwrap();
        let err = apply_sync_internal(
            &paths,
            &store,
            &plan,
            true,
            SyncFaultHooks {
                simulate_crash_after_write_idx: Some(0),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("simulated_crash"));

        // User edits the target file externally after the interrupted sync.
        std::fs::write(&dest, "user external edit").unwrap();

        // Recovery without --force MUST fail and preserve the user's file and backups.
        let rec_err = recover_interrupted_sync(&paths, &store, None).unwrap_err();
        assert!(
            rec_err.to_string().contains("SyncConflict")
                || rec_err.to_string().contains("modified externally")
        );
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "user external edit"
        );
        assert!(!list_interrupted_syncs(&paths, &store).unwrap().is_empty());

        // Recovery with force=true restores the original backup.
        let rec_ok = recover_interrupted_sync_with_options(&paths, &store, None, true).unwrap();
        assert_eq!(rec_ok.restored_entries, 1);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "original");
    }

    #[test]
    fn partial_recovery_and_partial_rollback_are_idempotently_resumable_without_force() {
        let (_tmp, paths, store) = setup_demo_env(&[
            (
                "skills/global/alpha/SKILL.md",
                "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
            ),
            (
                "skills/global/beta/SKILL.md",
                "---\nname: beta\ndescription: B.\n---\n# Beta v2\n",
            ),
        ]);
        let alpha_dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
        let beta_dest = paths.target_home.join(".agents/skills/beta/SKILL.md");
        std::fs::create_dir_all(alpha_dest.parent().unwrap()).unwrap();
        std::fs::create_dir_all(beta_dest.parent().unwrap()).unwrap();
        std::fs::write(&alpha_dest, "alpha orig").unwrap();
        std::fs::write(&beta_dest, "beta orig").unwrap();

        let plan = plan_sync(&paths, &store, true).unwrap();
        let res = apply_sync(&paths, &store, &plan, true).unwrap();
        let bid = res.backup_id.as_deref().unwrap();

        // Fail rollback on the second entry (after beta was already reverted).
        let mut calls = 0usize;
        let mut fail_second = |_i: usize, _e: &BackupManifestEntry| -> Result<()> {
            calls += 1;
            if calls == 2 {
                return Err(AgentOsError::Runtime(
                    "injected mid-rollback failure".into(),
                ));
            }
            Ok(())
        };
        assert!(
            rollback_sync_internal(&paths, &store, Some(bid), false, Some(&mut fail_second))
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&beta_dest).unwrap(), "beta orig");

        // Re-running rollback WITHOUT --force must succeed idempotently.
        rollback_sync(&paths, &store, Some(bid)).unwrap();
        assert_eq!(std::fs::read_to_string(&alpha_dest).unwrap(), "alpha orig");
        assert!(std::fs::read_to_string(&beta_dest).unwrap() == "beta orig");
    }

    #[test]
    fn sync_produces_no_orphan_commandcode_file_and_syncs_omp_overlay() {
        let (_tmp, paths, store) = setup_demo_env(&[
            ("instructions/global.md", "# AgentOS Global\n"),
            (
                "adapters/omp/adapter.toml",
                include_str!("../../../adapters/omp/adapter.toml"),
            ),
            (
                "adapters/omp/minimal-config.yml",
                include_str!("../../../adapters/omp/minimal-config.yml"),
            ),
            (
                "adapters/commandcode/adapter.toml",
                include_str!("../../../adapters/commandcode/adapter.toml"),
            ),
        ]);
        let plan = plan_sync(&paths, &store, false).unwrap();
        apply_sync(&paths, &store, &plan, false).unwrap();

        assert!(paths
            .agentos_home
            .join("adapters/omp/minimal-config.yml")
            .is_file());
        assert!(!paths
            .agentos_home
            .join("adapters/commandcode/instructions.md")
            .exists());
    }

    #[test]
    fn rollback_existing_unmanaged_file_without_prior_sqlite_restores_file_and_keeps_sqlite_none() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )]);
        let dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, "unmanaged original").unwrap();
        let dest_key = dest.to_string_lossy().to_string();
        assert_eq!(store.get_sync_state(&dest_key).unwrap(), None);

        let plan = plan_sync(&paths, &store, true).unwrap();
        assert_eq!(plan.conflicts, 1);
        let res = apply_sync(&paths, &store, &plan, true).unwrap();
        assert!(store.get_sync_state(&dest_key).unwrap().is_some());

        rollback_sync(&paths, &store, res.backup_id.as_deref()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "unmanaged original"
        );
        assert_eq!(store.get_sync_state(&dest_key).unwrap(), None);
    }

    #[test]
    fn rollback_and_fault_on_managed_file_restores_exact_prior_sqlite_record() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v1\n",
        )]);
        let plan1 = plan_sync(&paths, &store, true).unwrap();
        apply_sync(&paths, &store, &plan1, false).unwrap();

        let dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md");
        let dest_key = dest.to_string_lossy().to_string();
        let initial_state = store.get_sync_state(&dest_key).unwrap().unwrap();
        let initial_content = std::fs::read_to_string(&dest).unwrap();

        // Update source and inject fault after write before SQLite update
        std::fs::write(
            paths.repo_root.join("skills/global/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )
        .unwrap();
        let plan2 = plan_sync(&paths, &store, true).unwrap();
        let mut hook = |_idx: usize, _t: &Path| -> Result<()> {
            Err(AgentOsError::Runtime(
                "injected after_write_before_db".into(),
            ))
        };
        apply_sync_internal(
            &paths,
            &store,
            &plan2,
            false,
            SyncFaultHooks {
                after_write_before_db: Some(&mut hook),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), initial_content);
        assert_eq!(
            store.get_sync_state(&dest_key).unwrap(),
            Some(initial_state.clone())
        );

        // Apply v2 cleanly then manually rollback -> exact prior SQLite record restored
        let plan3 = plan_sync(&paths, &store, true).unwrap();
        let res3 = apply_sync(&paths, &store, &plan3, false).unwrap();
        assert_ne!(
            store.get_sync_state(&dest_key).unwrap().unwrap().sha256,
            initial_state.sha256
        );

        rollback_sync(&paths, &store, res3.backup_id.as_deref()).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), initial_content);
        assert_eq!(
            store.get_sync_state(&dest_key).unwrap(),
            Some(initial_state)
        );
    }

    #[test]
    fn rollback_after_external_edit_and_force_sync_restores_external_content_and_prior_sqlite() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v1\n",
        )]);
        let plan1 = plan_sync(&paths, &store, true).unwrap();
        apply_sync(&paths, &store, &plan1, false).unwrap();

        let dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md");
        let dest_key = dest.to_string_lossy().to_string();
        let prior_state = store.get_sync_state(&dest_key).unwrap().unwrap();

        // User edits file externally before an authorized (--force) sync
        std::fs::write(&dest, "user external pre-sync edit").unwrap();
        let plan2 = plan_sync(&paths, &store, true).unwrap();
        assert_eq!(plan2.conflicts, 1);
        let res2 = apply_sync(&paths, &store, &plan2, true).unwrap();

        rollback_sync(&paths, &store, res2.backup_id.as_deref()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "user external pre-sync edit"
        );
        assert_eq!(store.get_sync_state(&dest_key).unwrap(), Some(prior_state));
    }

    #[test]
    fn legacy_journal_without_previous_sync_state_does_not_fabricate_sqlite_row_and_warns() {
        let (_tmp, paths, store) = setup_demo_env(&[(
            "skills/global/alpha/SKILL.md",
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )]);
        let dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let orig = b"legacy unmanaged original";
        let orig_sha = sha256_hex(orig);
        let new_bytes = b"new synced bytes";
        std::fs::write(&dest, new_bytes).unwrap();

        let tx_id = "sync-legacy-001";
        let bdir = paths.backups_dir().join(tx_id);
        std::fs::create_dir_all(&bdir).unwrap();
        let bak_path = bdir.join("0.bak");
        std::fs::write(&bak_path, orig).unwrap();

        // Legacy journal JSON without `previous_sync_state` field
        let legacy_json = serde_json::json!({
            "tx_id": tx_id,
            "status": "applying",
            "backup_dir": bdir,
            "entries": [{
                "target_path": dest.to_string_lossy(),
                "source_path": paths.repo_root.join("skills/global/alpha/SKILL.md").to_string_lossy(),
                "backup_path": bak_path.to_string_lossy(),
                "was_created": false,
                "previous_sha256": orig_sha,
                "new_sha256": sha256_hex(new_bytes),
                "state": "written"
            }]
        });
        std::fs::write(
            bdir.join("journal.json"),
            serde_json::to_vec_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let rec = recover_interrupted_sync(&paths, &store, Some(tx_id)).unwrap();
        assert_eq!(rec.restored_entries, 1);
        assert!(!rec.warnings.is_empty());
        assert!(rec.warnings[0].contains("legacy sync journal"));
        assert_eq!(std::fs::read(&dest).unwrap(), orig);
        // Must NOT fabricate a sync_state row from previous_sha256
        assert_eq!(store.get_sync_state(&dest.to_string_lossy()).unwrap(), None);
    }

    #[test]
    fn partial_recovery_followed_by_second_attempt_restores_exact_sqlite_state() {
        let (_tmp, paths, store) = setup_demo_env(&[
            (
                "skills/global/alpha/SKILL.md",
                "---\nname: alpha\ndescription: A.\n---\n# Alpha v1\n",
            ),
            (
                "skills/global/beta/SKILL.md",
                "---\nname: beta\ndescription: B.\n---\n# Beta v1\n",
            ),
        ]);
        // First sync alpha so alpha has a prior SQLite record, while beta does not exist yet
        let plan1 = plan_sync(&paths, &store, true).unwrap();
        apply_sync(&paths, &store, &plan1, false).unwrap();

        let alpha_dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("SKILL.md");
        let beta_dest = paths
            .target_home
            .join(".agents")
            .join("skills")
            .join("beta")
            .join("SKILL.md");
        let alpha_prior = store
            .get_sync_state(&alpha_dest.to_string_lossy())
            .unwrap()
            .unwrap();

        // Delete beta from disk and sync_state so beta is a newly created target, and update alpha
        std::fs::remove_file(&beta_dest).unwrap();
        store
            .remove_sync_state(&beta_dest.to_string_lossy())
            .unwrap();
        std::fs::write(
            paths.repo_root.join("skills/global/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )
        .unwrap();

        let plan2 = plan_sync(&paths, &store, true).unwrap();
        apply_sync_internal(
            &paths,
            &store,
            &plan2,
            false,
            SyncFaultHooks {
                simulate_crash_after_write_idx: Some(1),
                ..Default::default()
            },
        )
        .unwrap_err();

        // Externally modify alpha so first recovery attempt fails after reverting beta, preserving backups
        std::fs::write(&alpha_dest, "external edit blocking first recovery").unwrap();
        assert!(recover_interrupted_sync(&paths, &store, None).is_err());
        assert!(!beta_dest.exists());
        assert_eq!(
            store.get_sync_state(&beta_dest.to_string_lossy()).unwrap(),
            None
        );

        // Second attempt with force=true completes recovery and restores alpha's exact prior SQLite record
        let rec2 = recover_interrupted_sync_with_options(&paths, &store, None, true).unwrap();
        assert_eq!(rec2.restored_entries, 1);
        assert_eq!(rec2.removed_entries, 0);
        assert_eq!(
            store.get_sync_state(&alpha_dest.to_string_lossy()).unwrap(),
            Some(alpha_prior)
        );
        assert_eq!(
            store.get_sync_state(&beta_dest.to_string_lossy()).unwrap(),
            None
        );
    }
}
