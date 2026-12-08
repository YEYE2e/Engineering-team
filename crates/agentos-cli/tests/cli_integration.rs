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
fn agentos_cmd_with_repo(repo: &std::path::Path, home: &TempDir, target_home: &TempDir) -> Command {
    let mut cmd = Command::cargo_bin("agentos").unwrap();
    cmd.arg("--repo")
        .arg(repo)
        .arg("--home")
        .arg(home.path())
        .arg("--target-home")
        .arg(target_home.path());
    cmd
}

#[allow(deprecated)]
fn agentos_cmd(home: &TempDir, target_home: &TempDir) -> Command {
    agentos_cmd_with_repo(&repo_root(), home, target_home)
}

fn setup_verified_test_repo() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("config")).unwrap();
    std::fs::create_dir_all(root.join("profiles/execution")).unwrap();
    std::fs::create_dir_all(root.join("bots")).unwrap();
    std::fs::write(
        root.join("config/defaults.toml"),
        include_str!("../../../config/defaults.toml"),
    )
    .unwrap();
    std::fs::write(
        root.join("config/budgets.toml"),
        include_str!("../../../config/budgets.toml"),
    )
    .unwrap();
    std::fs::write(
        root.join("config/providers.toml"),
        include_str!("../../../config/providers.toml"),
    )
    .unwrap();
    std::fs::write(
        root.join("config/routing.toml"),
        include_str!("../../../config/routing.toml"),
    )
    .unwrap();
    std::fs::write(
        root.join("profiles/execution/economy.toml"),
        include_str!("../../../profiles/execution/economy.toml"),
    )
    .unwrap();
    std::fs::write(
        root.join("profiles/execution/balanced.toml"),
        include_str!("../../../profiles/execution/balanced.toml"),
    )
    .unwrap();
    std::fs::write(
        root.join("config/models.toml"),
        r#"[tiers.fast]
description = "fast"
default_thinking = "low"
max_context_hint = 128000

[tiers.standard]
description = "standard"
default_thinking = "medium"
max_context_hint = 256000

[tiers.advanced]
description = "advanced"
default_thinking = "high"
max_context_hint = 256000

[[models]]
id = "openai-codex/gpt-5.3-codex"
provider = "openai-codex"
harness = "omp"
access_method = "subscription_oauth"
tier = "fast"
capabilities = ["rpc", "streaming", "sessions", "json-stream"]
supported_reasoning_levels = ["low", "medium", "high"]
financial_restriction = "included_in_subscription"
auth_status = "verified"
verification_evidence = "test-fixture"
known_availability = "available"

[[models]]
id = "gpt-5.3-codex"
provider = "openai-codex"
harness = "codex"
access_method = "subscription_oauth"
tier = "advanced"
capabilities = ["exec-json", "json-stream", "review", "worktrees"]
supported_reasoning_levels = ["low", "medium", "high"]
financial_restriction = "included_in_subscription"
auth_status = "verified"
verification_evidence = "test-fixture"
known_availability = "available"

[[models]]
id = "commandcode-default"
provider = "command-code"
harness = "commandcode"
access_method = "subscription_cli"
tier = "standard"
capabilities = ["headless-print", "json-stream", "max-turns", "worktrees"]
supported_reasoning_levels = ["low", "medium", "high"]
financial_restriction = "included_in_subscription"
auth_status = "verified"
verification_evidence = "test-fixture"
known_availability = "available"
"#,
    )
    .unwrap();
    tmp
}

#[test]
fn cli_help_version_and_catalog_commands() {
    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();

    agentos_cmd(&home, &target)
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(env!("CARGO_PKG_VERSION")));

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
    let test_repo = setup_verified_test_repo();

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
    let out_completed = agentos_cmd_with_repo(test_repo.path(), &home, &target)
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
    let out_interrupted = agentos_cmd_with_repo(test_repo.path(), &home, &target)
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
    let test_repo = setup_verified_test_repo();

    // Test both Command Code and Codex through the 7-step controlled worker workflow:
    // 1) temp workspace -> 2) authorized worker -> 3) worker writes verifiable file ->
    // 4) verification check -> 5) result recorded -> 6) session persisted -> 7) handoff generated.
    for (runtime, env_key, model_id, expected_sid, marker_file) in [
        (
            "commandcode",
            "AGENTOS_COMMANDCODE_BIN",
            "commandcode-default",
            "cc-worker-sess-101",
            "worker_cc.txt",
        ),
        (
            "codex",
            "AGENTOS_CODEX_BIN",
            "gpt-5.3-codex",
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

        let out = agentos_cmd_with_repo(test_repo.path(), &home, &target)
            .env(env_key, &mock_worker)
            .args([
                "run",
                "--runtime",
                runtime,
                "--model",
                model_id,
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
        assert_eq!(json_out["runtime_session_id"], expected_sid);
        let stable_sid = json_out["session_id"].as_str().unwrap().to_string();
        assert_ne!(stable_sid, expected_sid);
        assert_eq!(json_out["status"], "completed");

        // Verify worker actually mutated workspace file
        let marker_content = std::fs::read_to_string(work_repo.path().join(marker_file)).unwrap();
        assert!(marker_content.contains("verified_change=ok"));

        // Verify single stable session row in SQLite (no duplicate rows) with runtime_session_id reference
        let sess_out = agentos_cmd(&home, &target)
            .args(["sessions", "list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let sess_arr: Vec<serde_json::Value> = serde_json::from_slice(&sess_out).unwrap();
        let matching: Vec<_> = sess_arr
            .iter()
            .filter(|s| s["runtime"] == runtime)
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0]["id"], stable_sid);
        assert_eq!(matching[0]["runtime_session_id"], expected_sid);

        // Verify structured handoff generated
        let handoff_md = std::fs::read_to_string(&handoff_path).unwrap();
        assert!(handoff_md.contains("# AgentOS Task Handoff"));
        assert!(handoff_md.contains(&stable_sid));
        assert!(handoff_md.contains(expected_sid));
        assert!(handoff_md.contains(runtime));
    }
}

#[test]
fn run_dry_run_displays_effective_policy_and_blocks_cli_relaxation() {
    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let test_repo = setup_verified_test_repo();
    let mock_omp = create_mock_omp_script(&bin_dir);

    let out = agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args([
            "run",
            "--runtime",
            "omp",
            "--profile",
            "economy",
            "--cwd",
            &work.path().to_string_lossy(),
            "--read-only",
            "--dry-run",
            "--json",
            "Inspect policy",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["policy"]["profile"], "economy");
    assert_eq!(v["policy"]["max_time_secs"], 300);
    assert_eq!(v["policy"]["budget"]["mode"]["kind"], "subscription_quota");
    assert_eq!(v["policy"]["write_restrictions"]["read_only"], true);
    assert!(v["policy"]["provenance"]["max_time_secs"].is_string());

    // Attempting to relax timeout above economy's 300s cap MUST fail with exit code 2
    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args([
            "run",
            "--runtime",
            "omp",
            "--profile",
            "economy",
            "--cwd",
            &work.path().to_string_lossy(),
            "--timeout",
            "9999",
            "--dry-run",
            "Exceed budget",
        ])
        .assert()
        .code(2);
}

#[test]
fn resume_restores_directory_requires_confirm_and_blocks_non_omp() {
    use agentos_core::state::StateStore;

    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let orig_dir = TempDir::new().unwrap();
    let other_dir = TempDir::new().unwrap();
    let test_repo = setup_verified_test_repo();
    let mock_omp = create_mock_omp_script(&bin_dir);

    let store = StateStore::open(&home.path().join("state.db")).unwrap();
    store
        .upsert_session(
            "sess-omp-dir",
            "omp",
            &orig_dir.path().to_string_lossy(),
            Some("openai-codex/gpt-5.3-codex"),
            Some("balanced"),
            "completed",
            None,
        )
        .unwrap();
    store
        .upsert_session(
            "sess-codex-1",
            "codex",
            &orig_dir.path().to_string_lossy(),
            Some("gpt-5.3-codex"),
            Some("balanced"),
            "completed",
            None,
        )
        .unwrap();
    drop(store);

    // 1. Resuming from another directory without --cwd restores original directory
    let out = agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .current_dir(other_dir.path())
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args(["resume", "sess-omp-dir", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["recovery_mode"], "reopen_completed");
    let expected_orig = std::fs::canonicalize(orig_dir.path()).unwrap();
    assert_eq!(
        std::path::PathBuf::from(v["restored_cwd"].as_str().unwrap()),
        expected_orig
    );

    // 2. Overriding --cwd to a different dir without --confirm-cwd MUST fail
    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args([
            "resume",
            "sess-omp-dir",
            "--cwd",
            &other_dir.path().to_string_lossy(),
        ])
        .assert()
        .code(2);

    // 3. Overriding --cwd WITH --confirm-cwd succeeds
    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args([
            "resume",
            "sess-omp-dir",
            "--cwd",
            &other_dir.path().to_string_lossy(),
            "--confirm-cwd",
            "--json",
        ])
        .assert()
        .success();

    // 4. Resuming a non-OMP session (codex) MUST fail with unsupported error (never spawn OMP)
    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .args(["resume", "sess-codex-1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unsupported"));
}

#[test]
fn run_failure_modes_finalize_session_and_run_state() {
    use agentos_core::state::StateStore;

    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let test_repo = setup_verified_test_repo();

    // 1. Pre-handshake exit (mock exits immediately without emitting `ready`)
    let crash_js = bin_dir.path().join("crash_omp.mjs");
    std::fs::write(&crash_js, "process.exit(1);\n").unwrap();
    let crash_omp = wrap_node_script(&bin_dir, "crash-omp", &crash_js);

    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &crash_omp)
        .args([
            "run",
            "--runtime",
            "omp",
            "--model",
            "openai-codex/gpt-5.3-codex",
            "--cwd",
            &work.path().to_string_lossy(),
            "--session-id",
            "sess-fail-handshake",
            "hello",
        ])
        .assert()
        .failure();

    // 2. Auth error (401 from commandcode) -> exit code 4
    let auth_js = bin_dir.path().join("auth_cc.mjs");
    std::fs::write(
        &auth_js,
        "console.error('401 Unauthorized'); process.exit(1);\n",
    )
    .unwrap();
    let auth_cc = wrap_node_script(&bin_dir, "auth-cc", &auth_js);

    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_COMMANDCODE_BIN", &auth_cc)
        .args([
            "run",
            "--runtime",
            "commandcode",
            "--model",
            "commandcode-default",
            "--cwd",
            &work.path().to_string_lossy(),
            "--session-id",
            "sess-fail-auth",
            "hello",
        ])
        .assert()
        .code(4);

    // 3. Timeout on codex
    let slow_js = bin_dir.path().join("slow_codex.mjs");
    std::fs::write(&slow_js, "setTimeout(() => {}, 10000);\n").unwrap();
    let slow_codex = wrap_node_script(&bin_dir, "slow-codex", &slow_js);

    agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_CODEX_BIN", &slow_codex)
        .args([
            "run",
            "--runtime",
            "codex",
            "--model",
            "gpt-5.3-codex",
            "--cwd",
            &work.path().to_string_lossy(),
            "--timeout",
            "1",
            "--session-id",
            "sess-fail-timeout",
            "hello",
        ])
        .assert()
        .failure();

    // Verify NONE of the failed sessions/runs were left in `running` or `active` state
    let store = StateStore::open(&home.path().join("state.db")).unwrap();
    for sid in ["sess-fail-handshake", "sess-fail-auth", "sess-fail-timeout"] {
        let sess = store.get_session(sid).unwrap().unwrap();
        assert_eq!(
            sess.status, "failed",
            "session {sid} stuck in {}",
            sess.status
        );
        let run = store.get_latest_run(sid).unwrap().unwrap();
        assert_eq!(
            run.status, "failed",
            "run for {sid} stuck in {}",
            run.status
        );
    }
}

#[test]
fn route_and_run_dry_run_agree_on_fallback_harness_model_and_reasoning() {
    let home = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let test_repo = setup_verified_test_repo();
    // Override models.toml so commandcode has no authorized model while omp has an advertised standard model.
    std::fs::write(
        test_repo.path().join("config/models.toml"),
        r#"[tiers.fast]
description = "fast"
default_thinking = "low"
max_context_hint = 128000

[tiers.standard]
description = "standard"
default_thinking = "medium"
max_context_hint = 256000

[[models]]
id = "deepseek/deepseek-v4.1-flash"
provider = "command-code"
harness = "commandcode"
access_method = "subscription_cli"
tier = "fast"
capabilities = ["headless-print", "json-stream"]
supported_reasoning_levels = ["low"]
financial_restriction = "included_in_subscription"
auth_status = "advertised"
known_availability = "unknown"

[[models]]
id = "openai-codex/gpt-5.3-codex"
provider = "openai-codex"
harness = "omp"
access_method = "subscription_oauth"
tier = "standard"
capabilities = ["rpc", "streaming", "sessions", "json-stream"]
supported_reasoning_levels = ["low", "medium", "high"]
financial_restriction = "included_in_subscription"
auth_status = "advertised"
known_availability = "unknown"
"#,
    )
    .unwrap();

    // Only authorize omp standard model (not commandcode), so worker+balanced must fall back from commandcode -> omp coherently.
    std::fs::write(
        home.path().join("authorized-models.toml"),
        r#"
[[authorized_models]]
id = "openai-codex/gpt-5.3-codex"
provider = "openai-codex"
harness = "omp"
access_method = "subscription_oauth"
financial_restriction = "included_in_subscription"
status = "authorized"
evidence = "cli integration fallback coherence test"
"#,
    )
    .unwrap();

    let mock_omp = create_mock_omp_script(&bin_dir);
    let mock_cc = create_mock_worker_script(&bin_dir, "commandcode", "cc-1", work.path(), "m1.txt");
    let mock_codex = create_mock_worker_script(&bin_dir, "codex", "cx-1", work.path(), "m2.txt");

    let route_out = agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .env("AGENTOS_COMMANDCODE_BIN", &mock_cc)
        .env("AGENTOS_CODEX_BIN", &mock_codex)
        .args([
            "route",
            "--role",
            "worker",
            "--profile",
            "balanced",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let route_json: serde_json::Value = serde_json::from_slice(&route_out).unwrap();
    assert_eq!(route_json["resolution_status"], "resolved");
    assert_eq!(route_json["selected_harness"], "omp");
    assert_eq!(route_json["selected_provider"], "openai-codex");
    assert_eq!(route_json["selected_model"], "openai-codex/gpt-5.3-codex");
    assert_eq!(route_json["reasoning_level"], "medium");

    let run_out = agentos_cmd_with_repo(test_repo.path(), &home, &target)
        .env("AGENTOS_OMP_BIN", &mock_omp)
        .env("AGENTOS_COMMANDCODE_BIN", &mock_cc)
        .env("AGENTOS_CODEX_BIN", &mock_codex)
        .args([
            "run",
            "--dry-run",
            "--json",
            "--role",
            "worker",
            "--profile",
            "balanced",
            "--cwd",
            &work.path().to_string_lossy(),
            "verify consistency",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let run_json: serde_json::Value = serde_json::from_slice(&run_out).unwrap();
    assert_eq!(
        run_json["policy"]["runtime"],
        route_json["selected_harness"]
    );
    assert_eq!(
        run_json["policy"]["provider"],
        route_json["selected_provider"]
    );
    assert_eq!(run_json["policy"]["model"], route_json["selected_model"]);
    assert_eq!(
        run_json["policy"]["reasoning"],
        route_json["reasoning_level"]
    );
}

fn create_mock_omp_script(dir: &TempDir) -> PathBuf {
    let script_js = dir.path().join("mock_omp.mjs");
    std::fs::write(
        &script_js,
        r#"import readline from 'node:readline';
const argv = process.argv.slice(2);
if (argv[0] === 'usage' && argv[1] === 'accounts') {
  console.log('openai-codex');
  process.exit(0);
}
if (argv[0] === 'models') {
  console.log(JSON.stringify({
    models: [{
      provider: 'openai-codex',
      id: 'gpt-5.3-codex',
      selector: 'openai-codex/gpt-5.3-codex',
      name: 'GPT-5.3 Codex',
      contextWindow: 256000
    }]
  }));
  process.exit(0);
}
console.log(JSON.stringify({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 }));
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.type === 'open_session') {
    console.log(JSON.stringify({ id: req.id, type: 'response', command: 'open_session', success: true, data: { sessionId: req.sessionId } }));
  } else if (req.type === 'get_state') {
    console.log(JSON.stringify({ id: req.id, type: 'response', command: 'get_state', success: true, data: { isStreaming: false, dumpTools: [{ name: 'read' }, { name: 'grep' }, { name: 'glob' }] } }));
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
const argv = process.argv.slice(2);
if (argv[0] === 'status') {{
  console.log('authenticated');
  process.exit(0);
}}
fs.writeFileSync({target_json}, 'verified_change=ok\n');
console.log(JSON.stringify({{ type: 'system', session_id: '{session_id}' }}));
console.log(JSON.stringify({{ type: 'result', session_id: '{session_id}', result: 'Applied marker change and verified.' }}));
"#
        )
    } else {
        format!(
            r#"import fs from 'node:fs';
const argv = process.argv.slice(2);
if (argv[0] === 'login' && argv[1] === 'status') {{
  console.error('logged in');
  process.exit(0);
}}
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
            format!("@echo off\r\nnode \"{}\" %*\r\n", script_js.display()),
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
            format!("#!/bin/sh\nexec node \"{}\" \"$@\"\n", script_js.display()),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    }
}
