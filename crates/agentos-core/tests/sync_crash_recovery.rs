use agentos_core::error::AgentOsError;
use agentos_core::paths::AgentOsPaths;
use agentos_core::state::{PreviousSyncState, StateStore};
use agentos_core::sync::{
    apply_sync, list_interrupted_syncs, plan_sync, recover_interrupted_sync, sha256_hex,
    JournalEntryState, SyncJournal, SyncJournalEntry, SyncLock, SyncTxStatus,
};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Helper child test entrypoint invoked by `real_child_process_abrupt_kill_releases_lock_and_recovers`.
/// Acquires `SyncLock::acquire_for_paths`, writes partial sync transaction + journal to disk,
/// signals readiness, and sleeps indefinitely so the parent can kill it abruptly (`TerminateProcess`/`SIGKILL`).
#[test]
#[ignore = "invoked as a child process by real_child_process_abrupt_kill_releases_lock_and_recovers"]
fn crash_child_holder() {
    let repo = PathBuf::from(std::env::var("AGENTOS_TEST_REPO").expect("AGENTOS_TEST_REPO"));
    let home = PathBuf::from(std::env::var("AGENTOS_TEST_HOME").expect("AGENTOS_TEST_HOME"));
    let target = PathBuf::from(std::env::var("AGENTOS_TEST_TARGET").expect("AGENTOS_TEST_TARGET"));
    let ready =
        PathBuf::from(std::env::var("AGENTOS_TEST_READY_FILE").expect("AGENTOS_TEST_READY_FILE"));

    let paths = AgentOsPaths {
        repo_root: repo,
        agentos_home: home,
        target_home: target,
    };
    let store = StateStore::open(&paths.state_db_path()).unwrap();
    let _lock = SyncLock::acquire_for_paths(&paths).unwrap();

    let alpha_dest = paths.target_home.join(".agents/skills/alpha/SKILL.md");
    let beta_dest = paths.target_home.join(".agents/skills/beta/SKILL.md");
    let alpha_orig = std::fs::read(&alpha_dest).unwrap();
    let alpha_orig_sha = sha256_hex(&alpha_orig);

    let tx_id = "sync-crash-child-001";
    let backup_dir = paths.backups_dir().join(tx_id);
    std::fs::create_dir_all(&backup_dir).unwrap();
    let bak_path = backup_dir.join("0.bak");
    std::fs::write(&bak_path, &alpha_orig).unwrap();

    let alpha_new = b"---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n";
    let beta_new = b"---\nname: beta\ndescription: B.\n---\n# Beta v1\n";
    std::fs::write(&alpha_dest, alpha_new).unwrap();
    std::fs::create_dir_all(beta_dest.parent().unwrap()).unwrap();
    std::fs::write(&beta_dest, beta_new).unwrap();

    let journal = SyncJournal {
        tx_id: tx_id.to_string(),
        status: SyncTxStatus::Applying,
        backup_dir: backup_dir.clone(),
        entries: vec![
            SyncJournalEntry {
                target_path: alpha_dest.to_string_lossy().to_string(),
                source_path: paths
                    .repo_root
                    .join("skills/global/alpha/SKILL.md")
                    .to_string_lossy()
                    .to_string(),
                backup_path: Some(bak_path.to_string_lossy().to_string()),
                was_created: false,
                previous_sha256: Some(alpha_orig_sha),
                new_sha256: sha256_hex(alpha_new),
                state: JournalEntryState::Written,
                previous_sync_state: PreviousSyncState::Absent,
            },
            SyncJournalEntry {
                target_path: beta_dest.to_string_lossy().to_string(),
                source_path: paths
                    .repo_root
                    .join("skills/global/beta/SKILL.md")
                    .to_string_lossy()
                    .to_string(),
                backup_path: None,
                was_created: true,
                previous_sha256: None,
                new_sha256: sha256_hex(beta_new),
                state: JournalEntryState::Written,
                previous_sync_state: PreviousSyncState::Absent,
            },
        ],
    };

    let j_bytes = serde_json::to_vec_pretty(&journal).unwrap();
    std::fs::write(backup_dir.join("journal.json"), &j_bytes).unwrap();
    store
        .upsert_sync_transaction(
            tx_id,
            "applying",
            &backup_dir.to_string_lossy(),
            &String::from_utf8(j_bytes).unwrap(),
        )
        .unwrap();

    std::fs::write(&ready, "ready").unwrap();

    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[test]
fn real_child_process_abrupt_kill_releases_lock_and_recovers() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let home = tmp.path().join("home");
    let target = tmp.path().join("target");
    let ready = tmp.path().join("child.ready");

    std::fs::create_dir_all(repo.join("config")).unwrap();
    std::fs::write(
        repo.join("config/defaults.toml"),
        "[general]\ndefault_profile=\"balanced\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(repo.join("bots")).unwrap();
    std::fs::create_dir_all(repo.join("skills/global/alpha")).unwrap();
    std::fs::write(
        repo.join("skills/global/alpha/SKILL.md"),
        "---\nname: alpha\ndescription: A.\n---\n# Alpha v2\n",
    )
    .unwrap();
    std::fs::create_dir_all(repo.join("skills/global/beta")).unwrap();
    std::fs::write(
        repo.join("skills/global/beta/SKILL.md"),
        "---\nname: beta\ndescription: B.\n---\n# Beta v1\n",
    )
    .unwrap();

    let alpha_dest = target.join(".agents/skills/alpha/SKILL.md");
    std::fs::create_dir_all(alpha_dest.parent().unwrap()).unwrap();
    std::fs::write(&alpha_dest, "original alpha").unwrap();

    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(exe)
        .args(["--exact", "crash_child_holder", "--ignored", "--nocapture"])
        .env("AGENTOS_TEST_REPO", &repo)
        .env("AGENTOS_TEST_HOME", &home)
        .env("AGENTOS_TEST_TARGET", &target)
        .env("AGENTOS_TEST_READY_FILE", &ready)
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("child exited prematurely with status {status}");
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for child process to acquire lock"
        );
        std::thread::sleep(Duration::from_millis(25));
    }

    let paths = AgentOsPaths {
        repo_root: repo,
        agentos_home: home,
        target_home: target,
    };

    // While child is alive and holding the OS lock, another process MUST be rejected.
    let err = SyncLock::acquire_for_paths(&paths).unwrap_err();
    assert!(matches!(err, AgentOsError::SyncConflict(_)));

    // Abruptly terminate child process without running Rust Drop destructors.
    child.kill().unwrap();
    let _ = child.wait().unwrap();

    // OS kernel released the lock upon process termination; recovery can proceed immediately.
    let store = StateStore::open(&paths.state_db_path()).unwrap();
    let incomplete = list_interrupted_syncs(&paths, &store).unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].tx_id, "sync-crash-child-001");

    let plan = plan_sync(&paths, &store, true).unwrap();
    let blocked = apply_sync(&paths, &store, &plan, true).unwrap_err();
    assert!(matches!(blocked, AgentOsError::SyncConflict(_)));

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
fn lock_prevents_concurrent_runs_with_different_agentos_home_for_same_target() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let target = tmp.path().join("shared_target");
    let home_a = tmp.path().join("home_a");
    let home_b = tmp.path().join("home_b");

    let paths_a = AgentOsPaths {
        repo_root: repo.clone(),
        agentos_home: home_a,
        target_home: target.clone(),
    };
    let paths_b = AgentOsPaths {
        repo_root: repo,
        agentos_home: home_b,
        target_home: target,
    };

    let _lock_a = SyncLock::acquire_for_paths(&paths_a).unwrap();
    let err = SyncLock::acquire_for_paths(&paths_b).unwrap_err();
    assert!(matches!(err, AgentOsError::SyncConflict(_)));
}
