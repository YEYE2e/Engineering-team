use assert_cmd::Command;
use predicates::prelude::*;
use std::path::PathBuf;
use tempfile::TempDir;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[allow(deprecated)]
fn agentos_cmd(home: &TempDir, target_home: &TempDir) -> Command {
    let mut cmd = Command::cargo_bin("agentos").unwrap();
    cmd.arg("--repo")
        .arg(repo_root())
        .arg("--home")
        .arg(home.path())
        .arg("--target-home")
        .arg(target_home.path());
    cmd
}

#[test]
fn cli_help_version_and_catalog_commands() {
    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();

    agentos_cmd(&home, &target)
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("0.1.1"));

    agentos_cmd(&home, &target)
        .args(["skills", "validate", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"issues\": []"));

    agentos_cmd(&home, &target)
        .args(["agents", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("atlas"))
        .stdout(predicate::str::contains("sentinel"));

    agentos_cmd(&home, &target)
        .args(["profiles", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("balanced"))
        .stdout(predicate::str::contains("backend"));

    agentos_cmd(&home, &target)
        .args(["tools", "list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("rtk"));
}

#[test]
fn cli_init_use_context_sync_and_rollback_isolated() {
    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let proj = TempDir::new().unwrap();
    std::fs::write(
        proj.path().join("Cargo.toml"),
        "[package]\nname=\"sample\"\n",
    )
    .unwrap();

    agentos_cmd(&home, &target)
        .args(["install"])
        .assert()
        .success();

    agentos_cmd(&home, &target)
        .arg("init")
        .arg("--path")
        .arg(proj.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Rust"));

    agentos_cmd(&home, &target)
        .args([
            "use",
            "--domain",
            "backend",
            "--execution",
            "economy",
            "--path",
        ])
        .arg(proj.path())
        .assert()
        .success();

    agentos_cmd(&home, &target)
        .args(["context", "--path"])
        .arg(proj.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("domain=backend"))
        .stdout(predicate::str::contains("execution-profile"));

    agentos_cmd(&home, &target)
        .args(["sync", "--dry-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("CREATE"));

    agentos_cmd(&home, &target)
        .args(["sync", "--apply"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Sync applied:"));

    assert!(target
        .path()
        .join(".agents/skills/orchestrate/SKILL.md")
        .is_file());

    agentos_cmd(&home, &target)
        .args(["rollback"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Rolled back sync backup"));

    assert!(!target
        .path()
        .join(".agents/skills/orchestrate/SKILL.md")
        .exists());
}

#[test]
fn cli_resume_distinguishes_completed_reopen_vs_interrupted_recovery() {
    use agentos_core::state::StateStore;

    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();

    // Seed two sessions in SQLite: one completed, one interrupted with a failure checkpoint.
    let store = StateStore::open(&home.path().join("state.db")).unwrap();
    store
        .upsert_session(
            "sess-completed",
            "omp",
            ".",
            Some("openai-codex/gpt-5.3-codex"),
            Some("balanced"),
            "completed",
            Some("Finished cleanly"),
        )
        .unwrap();
    store
        .record_run_start("run-c1", "sess-completed", "done task")
        .unwrap();
    store
        .record_run_end("run-c1", "completed", Some("completed"), None)
        .unwrap();
    store
        .save_checkpoint(
            "cp-c1",
            "sess-completed",
            "run-c1",
            "turn-complete",
            r#"{"status":"completed"}"#,
        )
        .unwrap();

    store
        .upsert_session(
            "sess-interrupted",
            "omp",
            ".",
            Some("openai-codex/gpt-5.3-codex"),
            Some("balanced"),
            "interrupted",
            None,
        )
        .unwrap();
    store
        .record_run_start("run-i1", "sess-interrupted", "aborted task")
        .unwrap();
    store
        .record_run_end("run-i1", "interrupted", Some("error"), Some("cancelled"))
        .unwrap();
    store
        .save_checkpoint(
            "cp-i1",
            "sess-interrupted",
            "run-i1",
            "run-interrupted",
            r#"{"status":"interrupted"}"#,
        )
        .unwrap();
    drop(store);

    // Create a minimal cross-platform mock OMP binary that answers open_session + get_state.
    let mock_omp = create_mock_omp_script(&bin_dir);

    // 1. Reopening a completed session MUST report recovery_mode == "reopen_completed"
    let out_completed = agentos_cmd(&home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args(["resume", "sess-completed", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v_comp: serde_json::Value = serde_json::from_slice(&out_completed).unwrap();
    assert_eq!(v_comp["recovery_mode"], "reopen_completed");
    assert_eq!(v_comp["previous_status"], "completed");
    assert_eq!(v_comp["last_checkpoint"]["label"], "turn-complete");

    // 2. Recovering an interrupted session MUST report recovery_mode == "recover_interrupted"
    let out_interrupted = agentos_cmd(&home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args(["resume", "sess-interrupted", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v_int: serde_json::Value = serde_json::from_slice(&out_interrupted).unwrap();
    assert_eq!(v_int["recovery_mode"], "recover_interrupted");
    assert_eq!(v_int["previous_status"], "interrupted");
    assert_eq!(v_int["last_checkpoint"]["label"], "run-interrupted");
    assert_eq!(v_int["last_run"]["status"], "interrupted");
}

#[test]
fn controlled_worker_flow_commandcode_and_codex_persist_session_and_handoff() {
    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();

    // Test both Command Code and Codex through the 7-step controlled worker workflow:
    // 1) temp workspace -> 2) authorized worker -> 3) worker writes verifiable file ->
    // 4) verification check -> 5) result recorded -> 6) session persisted -> 7) handoff generated.
    for (runtime, env_key, expected_sid, marker_file) in [
        (
            "commandcode",
            "AGENTOS_COMMANDCODE_BIN",
            "cc-worker-sess-101",
            "worker_cc.txt",
        ),
        (
            "codex",
            "AGENTOS_CODEX_BIN",
            "th_codex_worker_202",
            "worker_codex.txt",
        ),
    ] {
        let work_repo = TempDir::new().unwrap();
        let handoff_path = work_repo.path().join("HANDOFF.md");
        let mock_worker = create_mock_worker_script(
            &bin_dir,
            runtime,
            expected_sid,
            work_repo.path(),
            marker_file,
        );

        let out = agentos_cmd(&home, &target)
            .env(env_key, &mock_worker)
            .args([
                "run",
                "--runtime",
                runtime,
                "--cwd",
                &work_repo.path().to_string_lossy(),
                "--max-turns",
                "3",
                "--timeout",
                "30",
                "--handoff",
                &handoff_path.to_string_lossy(),
                "--json",
                "Implement verifiable marker change",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();

        let json_out: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(json_out["runtime"], runtime);
        assert_eq!(json_out["session_id"], expected_sid);
        assert_eq!(json_out["status"], "completed");

        // Verify worker actually mutated workspace file
        let marker_content = std::fs::read_to_string(work_repo.path().join(marker_file)).unwrap();
        assert!(marker_content.contains("verified_change=ok"));

        // Verify session persisted in SQLite via `agentos sessions list --json`
        let sess_out = agentos_cmd(&home, &target)
            .args(["sessions", "list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let sess_str = String::from_utf8(sess_out).unwrap();
        assert!(sess_str.contains(expected_sid));

        // Verify structured handoff generated
        let handoff_md = std::fs::read_to_string(&handoff_path).unwrap();
        assert!(handoff_md.contains("# AgentOS Task Handoff"));
        assert!(handoff_md.contains(expected_sid));
        assert!(handoff_md.contains(runtime));
    }
}

fn create_mock_omp_script(dir: &TempDir) -> PathBuf {
    let script_js = dir.path().join("mock_omp.mjs");
    std::fs::write(
        &script_js,
        r#"import readline from 'node:readline';
console.log(JSON.stringify({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 }));
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.type === 'open_session') {
    console.log(JSON.stringify({ id: req.id, type: 'response', command: 'open_session', success: true, data: { sessionId: req.sessionId } }));
  } else if (req.type === 'get_state') {
    console.log(JSON.stringify({ id: req.id, type: 'response', command: 'get_state', success: true, data: { isStreaming: false } }));
  } else {
    console.log(JSON.stringify({ id: req.id, type: 'response', command: req.type, success: true }));
  }
});
"#,
    )
    .unwrap();
    wrap_node_script(dir, "mock-omp", &script_js)
}

fn create_mock_worker_script(
    dir: &TempDir,
    runtime: &str,
    session_id: &str,
    work_dir: &std::path::Path,
    marker_file: &str,
) -> PathBuf {
    let script_js = dir.path().join(format!("mock_{runtime}.mjs"));
    let target_file = work_dir.join(marker_file);
    let target_json = serde_json::to_string(&target_file.to_string_lossy().to_string()).unwrap();
    let code = if runtime == "commandcode" {
        format!(
            r#"import fs from 'node:fs';
fs.writeFileSync({target_json}, 'verified_change=ok\n');
console.log(JSON.stringify({{ type: 'system', session_id: '{session_id}' }}));
console.log(JSON.stringify({{ type: 'result', session_id: '{session_id}', result: 'Applied marker change and verified.' }}));
"#
        )
    } else {
        format!(
            r#"import fs from 'node:fs';
fs.writeFileSync({target_json}, 'verified_change=ok\n');
console.log(JSON.stringify({{ type: 'thread.started', thread_id: '{session_id}' }}));
console.log(JSON.stringify({{ type: 'item.completed', item: {{ id: 'm1', type: 'agent_message', text: 'Applied marker change and verified.' }} }}));
"#
        )
    };
    std::fs::write(&script_js, code).unwrap();
    wrap_node_script(dir, &format!("mock-{runtime}"), &script_js)
}

fn wrap_node_script(dir: &TempDir, name: &str, script_js: &std::path::Path) -> PathBuf {
    #[cfg(windows)]
    {
        let p = dir.path().join(format!("{name}.cmd"));
        std::fs::write(
            &p,
            format!("@echo off\r\nnode \"{}\"\r\n", script_js.display()),
        )
        .unwrap();
        p
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.path().join(format!("{name}.sh"));
        std::fs::write(
            &p,
            format!("#!/bin/sh\nexec node \"{}\"\n", script_js.display()),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    }
}
