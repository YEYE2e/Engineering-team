use crate::error::{AgentOsError, Result};
use crate::paths::{ensure_not_symlink, safe_join, AgentOsPaths};
use crate::skills::discover_repo_skills;
use crate::state::{BackupManifestEntry, StateStore};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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

/// Builds a deterministic sync plan for skills and AgentOS managed config without mutating disk.
pub fn plan_sync(paths: &AgentOsPaths, store: &StateStore, skills_only: bool) -> Result<SyncPlan> {
    let mut items = Vec::new();

    // 1. Skills from repo/skills/** -> <target_home>/.agents/skills/<name>/SKILL.md
    let skills = discover_repo_skills(&paths.repo_root)?;
    let target_skills_base = paths.target_home.join(".agents").join("skills");
    for skill in skills {
        let rel = Path::new(&skill.name).join("SKILL.md");
        let target = safe_join(&target_skills_base, &rel)?;
        items.push(evaluate_target(&skill.path, &target, store)?);
    }

    // 2. Managed global instructions copy in <agentos_home>/instructions/global.md (respects <= 4096 B cap)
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
    }

    let conflicts = items
        .iter()
        .filter(|i| i.action == SyncActionKind::Conflict)
        .count();
    Ok(SyncPlan { items, conflicts })
}

fn evaluate_target(source: &Path, target: &Path, store: &StateStore) -> Result<SyncItem> {
    ensure_not_symlink(target)?;
    let src_bytes = std::fs::read(source)?;
    let src_sha = sha256_hex(&src_bytes);
    let target_key = target.to_string_lossy().to_string();
    let last_synced = store.get_sync_sha(&target_key)?;

    if !target.exists() {
        return Ok(SyncItem {
            source_path: source.to_path_buf(),
            target_path: target.to_path_buf(),
            action: SyncActionKind::Create,
            source_sha256: src_sha,
            target_sha256: None,
            reason: "target does not exist".into(),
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
    })
}

/// Applies `plan` transactionally with pre-flight re-verification, automatic backup,
/// atomic writes, conflict protection, and automatic rollback on partial failure.
pub fn apply_sync(
    paths: &AgentOsPaths,
    store: &StateStore,
    plan: &SyncPlan,
    force: bool,
) -> Result<SyncApplyResult> {
    apply_sync_internal(paths, store, plan, force, None)
}

type WriteHook<'a> = &'a mut dyn FnMut(usize, &Path, &[u8]) -> Result<()>;

fn apply_sync_internal(
    paths: &AgentOsPaths,
    store: &StateStore,
    plan: &SyncPlan,
    force: bool,
    mut write_hook: Option<WriteHook<'_>>,
) -> Result<SyncApplyResult> {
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

    // Phase 1: Pre-flight validation & source reads (no target mutations yet).
    let mut staged: Vec<(&SyncItem, Vec<u8>, bool)> = Vec::with_capacity(actionable.len());
    for item in &actionable {
        ensure_target_in_scope(paths, &item.target_path)?;
        ensure_not_symlink(&item.target_path)?;

        let content = std::fs::read(&item.source_path)?;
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

    // Phase 3: Apply writes; automatically revert any partial transaction on failure.
    let mut applied_manifest = Vec::new();
    let mut created = 0usize;
    let mut updated = 0usize;

    for (idx, ((item, content, was_created), backup_path)) in
        staged.into_iter().zip(prepared_backups).enumerate()
    {
        let write_result = (|| -> Result<()> {
            if let Some(ref mut hook) = write_hook {
                hook(idx, &item.target_path, &content)?;
            } else {
                atomic_write(&item.target_path, &content)?;
            }
            let target_key = item.target_path.to_string_lossy().to_string();
            let source_key = item.source_path.to_string_lossy().to_string();
            store.set_sync_state(&target_key, &source_key, &item.source_sha256)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let revert_res = revert_manifest_entries(store, &applied_manifest, true);
            return match revert_res {
                Ok(()) => {
                    let _ = std::fs::remove_dir_all(&backup_dir);
                    Err(AgentOsError::Runtime(format!(
                        "sync failed at item #{idx} ({}); partial changes were automatically rolled back: {err}",
                        item.target_path.display()
                    )))
                }
                Err(revert_err) => {
                    // Persist partial manifest so manual rollback can still recover.
                    let _ = store.save_backup_manifest(&backup_id, &applied_manifest);
                    Err(AgentOsError::Runtime(format!(
                        "sync failed at item #{idx} ({err}) and automatic rollback failed ({revert_err}); partial backup saved as '{backup_id}'"
                    )))
                }
            };
        }

        let target_key = item.target_path.to_string_lossy().to_string();
        let source_key = item.source_path.to_string_lossy().to_string();
        applied_manifest.push(BackupManifestEntry {
            target_path: target_key,
            backup_path,
            was_created,
            previous_sha256: item.target_sha256.clone(),
            new_sha256: item.source_sha256.clone(),
            source_path: source_key,
        });

        if was_created {
            created += 1;
        } else {
            updated += 1;
        }
    }

    if let Err(err) = store.save_backup_manifest(&backup_id, &applied_manifest) {
        let _ = revert_manifest_entries(store, &applied_manifest, true);
        let _ = std::fs::remove_dir_all(&backup_dir);
        return Err(err);
    }

    let skipped = plan.items.len().saturating_sub(created + updated);
    Ok(SyncApplyResult {
        backup_id: Some(backup_id),
        created,
        updated,
        skipped,
    })
}

/// Rolls back a previous sync backup (or the latest one if `backup_id` is None).
/// Verifies backup integrity before mutating disk and refuses to delete newly-created files
/// that were modified after sync unless `force` is true.
pub fn rollback_sync(store: &StateStore, backup_id: Option<&str>) -> Result<String> {
    rollback_sync_with_options(store, backup_id, false)
}

pub fn rollback_sync_with_options(
    store: &StateStore,
    backup_id: Option<&str>,
    force: bool,
) -> Result<String> {
    let (id, entries) = store
        .get_backup_manifest(backup_id)?
        .ok_or_else(|| AgentOsError::NotFound("no sync backup found to rollback".into()))?;

    // Pre-flight verification of every manifest entry before touching disk.
    for entry in &entries {
        let target = Path::new(&entry.target_path);
        ensure_not_symlink(target)?;

        if entry.was_created {
            if target.exists() && !force {
                let current_sha = sha256_hex(&std::fs::read(target)?);
                if current_sha != entry.new_sha256 {
                    return Err(AgentOsError::SyncConflict(format!(
                        "file created by sync was modified afterwards: {} (re-run rollback with --force to discard post-sync edits)",
                        target.display()
                    )));
                }
            }
        } else {
            let Some(ref bpath) = entry.backup_path else {
                return Err(AgentOsError::Validation(format!(
                    "backup manifest '{id}' missing backup_path for updated target {}",
                    entry.target_path
                )));
            };
            let bp = Path::new(bpath);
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

    revert_manifest_entries(store, &entries, force)?;
    store.delete_backup_record(&id)?;
    Ok(id)
}

fn revert_manifest_entries(
    store: &StateStore,
    entries: &[BackupManifestEntry],
    _force: bool,
) -> Result<()> {
    for entry in entries.iter().rev() {
        let target = Path::new(&entry.target_path);
        ensure_not_symlink(target)?;
        if entry.was_created {
            if target.exists() {
                std::fs::remove_file(target)?;
                // Remove immediate parent directory if it is now empty.
                if let Some(parent) = target.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
            store.remove_sync_state(&entry.target_path)?;
        } else if let Some(ref bpath) = entry.backup_path {
            let bp = Path::new(bpath);
            let bytes = std::fs::read(bp)?;
            atomic_write(target, &bytes)?;
            if let Some(ref prev_sha) = entry.previous_sha256 {
                store.set_sync_state(&entry.target_path, &entry.source_path, prev_sha)?;
            } else {
                store.remove_sync_state(&entry.target_path)?;
            }
        }
    }
    Ok(())
}

fn ensure_target_in_scope(paths: &AgentOsPaths, target: &Path) -> Result<()> {
    let skills_root = paths.target_home.join(".agents").join("skills");
    let home_root = &paths.agentos_home;
    if target.starts_with(&skills_root) || target.starts_with(home_root) {
        Ok(())
    } else {
        Err(AgentOsError::PathSafety(format!(
            "sync target is outside managed AgentOS scope: {}",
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
    if let Err(e) = std::fs::write(&tmp, bytes) {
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

    #[test]
    fn sync_detects_conflict_and_supports_rollback() {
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
        std::fs::create_dir_all(repo.join("skills/global/demo")).unwrap();
        std::fs::write(
            repo.join("skills/global/demo/SKILL.md"),
            "---\nname: demo\ndescription: Demo skill.\n---\n\n# Demo v1\n",
        )
        .unwrap();

        let paths = AgentOsPaths {
            repo_root: repo.clone(),
            agentos_home: home.clone(),
            target_home: target_home.clone(),
        };
        let store = StateStore::open(&paths.state_db_path()).unwrap();

        let plan1 = plan_sync(&paths, &store, false).unwrap();
        let res1 = apply_sync(&paths, &store, &plan1, false).unwrap();
        assert_eq!(res1.created, 1);

        // Simulate manual edit on target -> conflict
        let dest = target_home.join(".agents/skills/demo/SKILL.md");
        std::fs::write(&dest, "user custom edit").unwrap();
        let plan2 = plan_sync(&paths, &store, false).unwrap();
        assert_eq!(plan2.conflicts, 1);
        assert!(apply_sync(&paths, &store, &plan2, false).is_err());

        // Force overwrite creates backup, then rollback restores user custom edit
        let res2 = apply_sync(&paths, &store, &plan2, true).unwrap();
        assert_eq!(res2.updated, 1);
        rollback_sync(&store, res2.backup_id.as_deref()).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "user custom edit");
    }

    #[test]
    fn partial_failure_auto_rolls_back_created_and_updated_files() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        let target_home = tmp.path().join("target_home");

        std::fs::create_dir_all(repo.join("skills/global/alpha")).unwrap();
        std::fs::create_dir_all(repo.join("skills/global/beta")).unwrap();
        std::fs::write(
            repo.join("skills/global/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("skills/global/beta/SKILL.md"),
            "---\nname: beta\ndescription: B.\n---\n# Beta v1\n",
        )
        .unwrap();

        // Pre-existing user file at alpha, untouched extra file outside transaction
        let alpha_dest = target_home.join(".agents/skills/alpha/SKILL.md");
        let unrelated = target_home.join(".agents/skills/unrelated/SKILL.md");
        std::fs::create_dir_all(alpha_dest.parent().unwrap()).unwrap();
        std::fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        std::fs::write(&alpha_dest, "original alpha content").unwrap();
        std::fs::write(&unrelated, "do not touch").unwrap();

        let paths = AgentOsPaths {
            repo_root: repo,
            agentos_home: home,
            target_home: target_home.clone(),
        };
        let store = StateStore::open(&paths.state_db_path()).unwrap();
        let plan = plan_sync(&paths, &store, true).unwrap();

        // Inject failure on the second item (#1) after #0 succeeds.
        let mut hook = |idx: usize, target: &Path, bytes: &[u8]| -> Result<()> {
            if idx == 1 {
                return Err(AgentOsError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated disk failure",
                )));
            }
            atomic_write(target, bytes)
        };
        let err = apply_sync_internal(&paths, &store, &plan, true, Some(&mut hook)).unwrap_err();
        assert!(err.to_string().contains("automatically rolled back"));

        // Alpha must be restored to original, beta must not exist, unrelated untouched.
        assert_eq!(
            std::fs::read_to_string(&alpha_dest).unwrap(),
            "original alpha content"
        );
        assert!(!target_home.join(".agents/skills/beta/SKILL.md").exists());
        assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "do not touch");
    }

    #[test]
    fn rollback_protects_post_sync_user_edits_and_preserves_unrelated_files() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        let target_home = tmp.path().join("target_home");

        std::fs::create_dir_all(repo.join("skills/global/newskill")).unwrap();
        std::fs::write(
            repo.join("skills/global/newskill/SKILL.md"),
            "---\nname: newskill\ndescription: New.\n---\n# New\n",
        )
        .unwrap();

        let unrelated = target_home.join(".agents/skills/custom/SKILL.md");
        std::fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        std::fs::write(&unrelated, "user owned").unwrap();

        let paths = AgentOsPaths {
            repo_root: repo,
            agentos_home: home,
            target_home: target_home.clone(),
        };
        let store = StateStore::open(&paths.state_db_path()).unwrap();
        let plan = plan_sync(&paths, &store, true).unwrap();
        let res = apply_sync(&paths, &store, &plan, false).unwrap();

        let dest = target_home.join(".agents/skills/newskill/SKILL.md");
        // User modifies newly synced file post-sync
        std::fs::write(&dest, "post-sync user edit").unwrap();
        // Safe rollback must refuse to silently delete post-sync user edit
        let err = rollback_sync(&store, res.backup_id.as_deref()).unwrap_err();
        assert!(matches!(err, AgentOsError::SyncConflict(_)));
        assert!(dest.exists());

        // Forced rollback removes only the transaction's file and leaves unrelated intact
        rollback_sync_with_options(&store, res.backup_id.as_deref(), true).unwrap();
        assert!(!dest.exists());
        assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "user owned");
    }

    #[test]
    fn rejects_out_of_scope_sync_target() {
        let tmp = TempDir::new().unwrap();
        let paths = AgentOsPaths {
            repo_root: tmp.path().join("repo"),
            agentos_home: tmp.path().join("home"),
            target_home: tmp.path().join("target"),
        };
        let outside = tmp.path().join("outside/evil.txt");
        let err = ensure_target_in_scope(&paths, &outside).unwrap_err();
        assert!(matches!(err, AgentOsError::PathSafety(_)));
    }
}
