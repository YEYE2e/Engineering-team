use crate::cli::{ResumeArgs, RunArgs, RunRuntime, SessionsSubcommand};
use crate::commands::diagnostics::read_project_profiles;
use agentos_core::config::resolve_config;
use agentos_core::error::AgentOsError;
use agentos_core::paths::AgentOsPaths;
use agentos_core::redact::redact_secrets;
use agentos_core::state::StateStore;
use agentos_runtime::codex::{self, CodexError, CodexExecConfig};
use agentos_runtime::commandcode::{self, CommandCodeConfig, CommandCodeError};
use agentos_runtime::omp::{OmpError, OmpLaunchConfig, OmpRpcClient};
use agentos_runtime::RunEvent;
use serde_json::json;
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use tokio::sync::watch;
use uuid::Uuid;

pub async fn cmd_run(paths: &AgentOsPaths, args: &RunArgs, json_out: bool) -> anyhow::Result<u8> {
    let cwd = match &args.cwd {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };
    let proj_toml = cwd.join(".agentos").join("project.toml");
    let (machine, domain, proj_exec) = read_project_profiles(&proj_toml);
    let exec_profile = args.profile.as_deref().or(proj_exec.as_deref());
    let resolved = resolve_config(
        &paths.repo_root,
        Some(&paths.user_config_path()),
        machine.as_deref(),
        domain.as_deref(),
        exec_profile,
        proj_toml.is_file().then_some(proj_toml.as_path()),
        None,
    )?;

    let session_id = args
        .session_id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let run_id = Uuid::new_v4().to_string();
    let minimal_cfg = paths.repo_root.join("adapters/omp/minimal-config.yml");

    if args.dry_run {
        if json_out {
            println!(
                "{}",
                json!({
                    "dry_run": true,
                    "runtime": format!("{:?}", args.runtime).to_lowercase(),
                    "cwd": cwd,
                    "session_id": session_id,
                    "minimal": args.minimal,
                    "model": args.model,
                    "effort": args.effort,
                    "max_turns": args.max_turns,
                    "timeout": args.timeout,
                    "profile": resolved.effective.general.default_profile,
                })
            );
        } else {
            println!(
                "Dry-run: runtime={:?}, cwd={}, session_id={}, minimal={}, model={}, max_turns={}, timeout={}s",
                args.runtime,
                cwd.display(),
                session_id,
                args.minimal,
                args.model.as_deref().unwrap_or("default"),
                args.max_turns,
                args.timeout
            );
        }
        return Ok(0);
    }

    let store = StateStore::open(&paths.state_db_path())?;

    match args.runtime {
        RunRuntime::Commandcode => {
            store.upsert_session(
                &session_id,
                "commandcode",
                &cwd.display().to_string(),
                args.model.as_deref(),
                exec_profile,
                "running",
                None,
            )?;
            store.record_run_start(&run_id, &session_id, &args.prompt)?;

            let cfg = CommandCodeConfig {
                binary_path: None,
                cwd: cwd.clone(),
                prompt: args.prompt.clone(),
                max_turns: args.max_turns,
                model: args.model.clone(),
                effort: args.effort.clone(),
                permission_mode: Some("accept-edits".to_string()),
                timeout: Duration::from_secs(args.timeout),
            };

            match commandcode::run_headless_config(&cfg).await {
                Ok(res) => {
                    let effective_sid =
                        res.session_id.clone().unwrap_or_else(|| session_id.clone());
                    let summary: String = res.assistant_text.chars().take(200).collect();
                    store.record_run_end(&run_id, "completed", Some("done"), None)?;
                    store.upsert_session(
                        &effective_sid,
                        "commandcode",
                        &cwd.display().to_string(),
                        args.model.as_deref(),
                        exec_profile,
                        "completed",
                        Some(&summary),
                    )?;
                    if let Some(ref hpath) = args.handoff {
                        write_handoff_file(
                            hpath,
                            "commandcode",
                            &effective_sid,
                            &run_id,
                            &cwd,
                            "completed",
                            &args.prompt,
                            &res.assistant_text,
                        )?;
                    }
                    if json_out {
                        println!(
                            "{}",
                            json!({
                                "runtime": "commandcode",
                                "session_id": effective_sid,
                                "run_id": run_id,
                                "status": "completed",
                                "events_count": res.events_count,
                                "output": res.assistant_text,
                            })
                        );
                    } else {
                        println!("{}", res.assistant_text);
                        println!("\n[session_id: {effective_sid}]");
                    }
                    Ok(0)
                }
                Err(e) => {
                    let _ = store.record_run_end(
                        &run_id,
                        "failed",
                        Some("error"),
                        Some(&e.to_string()),
                    );
                    let _ = store.upsert_session(
                        &session_id,
                        "commandcode",
                        &cwd.display().to_string(),
                        args.model.as_deref(),
                        exec_profile,
                        "failed",
                        None,
                    );
                    if matches!(e, CommandCodeError::Unauthorized(_)) {
                        return Err(AgentOsError::Unauthorized(e.to_string()).into());
                    }
                    Err(e.into())
                }
            }
        }
        RunRuntime::Codex => {
            store.upsert_session(
                &session_id,
                "codex",
                &cwd.display().to_string(),
                args.model.as_deref(),
                exec_profile,
                "running",
                None,
            )?;
            store.record_run_start(&run_id, &session_id, &args.prompt)?;

            let cfg = CodexExecConfig {
                binary_path: None,
                cwd: cwd.clone(),
                prompt: args.prompt.clone(),
                model: args.model.clone(),
                reasoning_effort: args.effort.clone(),
                sandbox: "workspace-write".to_string(),
                ephemeral: false,
                skip_git_repo_check: !cwd.join(".git").exists(),
                timeout: Duration::from_secs(args.timeout),
            };

            match codex::run_exec(&cfg).await {
                Ok(res) => {
                    let effective_sid =
                        res.session_id.clone().unwrap_or_else(|| session_id.clone());
                    let summary: String = res.assistant_text.chars().take(200).collect();
                    store.record_run_end(&run_id, "completed", Some("done"), None)?;
                    store.upsert_session(
                        &effective_sid,
                        "codex",
                        &cwd.display().to_string(),
                        args.model.as_deref(),
                        exec_profile,
                        "completed",
                        Some(&summary),
                    )?;
                    if let Some(ref hpath) = args.handoff {
                        write_handoff_file(
                            hpath,
                            "codex",
                            &effective_sid,
                            &run_id,
                            &cwd,
                            "completed",
                            &args.prompt,
                            &res.assistant_text,
                        )?;
                    }
                    if json_out {
                        println!(
                            "{}",
                            json!({
                                "runtime": "codex",
                                "session_id": effective_sid,
                                "run_id": run_id,
                                "status": "completed",
                                "events_count": res.events_count,
                                "output": res.assistant_text,
                            })
                        );
                    } else {
                        println!("{}", res.assistant_text);
                        println!("\n[session_id: {effective_sid}]");
                    }
                    Ok(0)
                }
                Err(e) => {
                    let _ = store.record_run_end(
                        &run_id,
                        "failed",
                        Some("error"),
                        Some(&e.to_string()),
                    );
                    let _ = store.upsert_session(
                        &session_id,
                        "codex",
                        &cwd.display().to_string(),
                        args.model.as_deref(),
                        exec_profile,
                        "failed",
                        None,
                    );
                    if matches!(e, CodexError::Unauthorized(_)) {
                        return Err(AgentOsError::Unauthorized(e.to_string()).into());
                    }
                    Err(e.into())
                }
            }
        }
        RunRuntime::Omp => {
            store.upsert_session(
                &session_id,
                "omp",
                &cwd.display().to_string(),
                args.model.as_deref(),
                exec_profile,
                "active",
                None,
            )?;
            store.record_run_start(&run_id, &session_id, &args.prompt)?;

            let launch = OmpLaunchConfig {
                binary_path: None,
                cwd: Some(cwd.clone()),
                minimal_config: if args.minimal && minimal_cfg.is_file() {
                    Some(minimal_cfg)
                } else {
                    None
                },
                session_id: Some(session_id.clone()),
                session_dir: args.session_dir.clone(),
                model: args.model.clone(),
                thinking: args.effort.clone(),
                max_time: args.max_time.clone(),
                max_cost: args.max_cost,
                minimal_flags: args.minimal,
                no_session: false,
            };

            let mut client = OmpRpcClient::spawn(&launch, Duration::from_secs(30)).await?;
            let (cancel_tx, mut cancel_rx) = watch::channel(false);
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                let _ = cancel_tx.send(true);
            });

            let res = client
                .prompt_and_wait(
                    &args.prompt,
                    Duration::from_secs(args.timeout),
                    Some(&mut cancel_rx),
                    |evt| {
                        if !json_out {
                            if let RunEvent::TextDelta(d) = evt {
                                print!("{d}");
                                let _ = std::io::stdout().flush();
                            }
                        }
                    },
                )
                .await;

            let _ = client.shutdown().await;

            match res {
                Ok(r) => {
                    let cp_id = Uuid::new_v4().to_string();
                    store.save_checkpoint(
                        &cp_id,
                        &session_id,
                        &run_id,
                        "turn-complete",
                        &json!({ "status": r.status }).to_string(),
                    )?;
                    store.record_run_end(&run_id, "completed", Some(&r.status), None)?;
                    store.upsert_session(
                        &session_id,
                        "omp",
                        &cwd.display().to_string(),
                        args.model.as_deref(),
                        exec_profile,
                        "completed",
                        Some(&r.assistant_text.chars().take(200).collect::<String>()),
                    )?;
                    if let Some(ref hpath) = args.handoff {
                        write_handoff_file(
                            hpath,
                            "omp",
                            &session_id,
                            &run_id,
                            &cwd,
                            &r.status,
                            &args.prompt,
                            &r.assistant_text,
                        )?;
                    }
                    if json_out {
                        println!(
                            "{}",
                            json!({
                                "runtime": "omp",
                                "session_id": session_id,
                                "run_id": run_id,
                                "status": r.status,
                                "assistant_text": r.assistant_text,
                            })
                        );
                    } else {
                        println!("\n\n[session_id: {session_id}]");
                    }
                    Ok(0)
                }
                Err(e) => {
                    let status = if matches!(e, OmpError::Cancelled) {
                        "interrupted"
                    } else {
                        "failed"
                    };
                    let cp_id = Uuid::new_v4().to_string();
                    let _ = store.save_checkpoint(
                        &cp_id,
                        &session_id,
                        &run_id,
                        if status == "interrupted" {
                            "run-interrupted"
                        } else {
                            "run-failed"
                        },
                        &json!({ "status": status, "error": e.to_string() }).to_string(),
                    );
                    let _ =
                        store.record_run_end(&run_id, status, Some("error"), Some(&e.to_string()));
                    let _ = store.upsert_session(
                        &session_id,
                        "omp",
                        &cwd.display().to_string(),
                        args.model.as_deref(),
                        exec_profile,
                        status,
                        None,
                    );
                    if matches!(e, OmpError::AuthFailed(_)) {
                        return Err(AgentOsError::Unauthorized(e.to_string()).into());
                    }
                    Err(e.into())
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn write_handoff_file(
    path: &Path,
    runtime: &str,
    session_id: &str,
    run_id: &str,
    cwd: &Path,
    status: &str,
    prompt: &str,
    output: &str,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let clean_prompt = redact_secrets(prompt);
    let clean_output = redact_secrets(output);
    let body = format!(
        "# AgentOS Task Handoff\n\n- **Runtime**: `{runtime}`\n- **Session ID**: `{session_id}`\n- **Run ID**: `{run_id}`\n- **Workspace**: `{}`\n- **Status**: `{status}`\n\n## Objective\n{clean_prompt}\n\n## Worker Output Summary\n{clean_output}\n",
        cwd.display()
    );
    std::fs::write(path, body)?;
    Ok(())
}

pub fn cmd_sessions(
    paths: &AgentOsPaths,
    action: &SessionsSubcommand,
    json_out: bool,
) -> anyhow::Result<u8> {
    let store = StateStore::open(&paths.state_db_path())?;
    match action {
        SessionsSubcommand::List { limit } => {
            let list = store.list_sessions(*limit)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else if list.is_empty() {
                println!("No persisted AgentOS sessions.");
            } else {
                for s in &list {
                    println!(
                        "{}  [{:<11}] runtime={:<11} updated={}",
                        s.id, s.status, s.runtime, s.updated_at
                    );
                }
            }
            Ok(0)
        }
    }
}

pub async fn cmd_resume(
    paths: &AgentOsPaths,
    args: &ResumeArgs,
    json_out: bool,
) -> anyhow::Result<u8> {
    let store = StateStore::open(&paths.state_db_path())?;
    let existing = store
        .get_session(&args.session_id)?
        .ok_or_else(|| AgentOsError::NotFound(format!("session '{}'", args.session_id)))?;
    let latest_run = store.get_latest_run(&args.session_id)?;
    let latest_checkpoint = store.get_latest_checkpoint(&args.session_id)?;

    // Explicitly distinguish reopening a finished session vs recovering an interrupted/incomplete run.
    let recovery_mode = if existing.status == "completed"
        && latest_run.as_ref().is_none_or(|r| r.status == "completed")
    {
        "reopen_completed"
    } else {
        "recover_interrupted"
    };

    let cwd = std::env::current_dir()?;
    let minimal_cfg = paths.repo_root.join("adapters/omp/minimal-config.yml");
    let launch = OmpLaunchConfig {
        binary_path: None,
        cwd: Some(cwd),
        minimal_config: if args.minimal && minimal_cfg.is_file() {
            Some(minimal_cfg)
        } else {
            None
        },
        session_id: None,
        session_dir: args.session_dir.clone(),
        model: args.model.clone().or(existing.model.clone()),
        thinking: None,
        max_time: None,
        max_cost: None,
        minimal_flags: args.minimal,
        no_session: false,
    };

    let mut client = OmpRpcClient::spawn(&launch, Duration::from_secs(30)).await?;
    let (provider, model_id) =
        split_model_selector(args.model.as_deref().or(existing.model.as_deref()));
    client
        .open_session(
            Some(&args.session_id),
            args.session_dir.as_deref(),
            provider.as_deref(),
            model_id.as_deref(),
        )
        .await?;

    let state = client.get_state().await?;

    let result = if let Some(prompt) = &args.prompt {
        let run_id = Uuid::new_v4().to_string();
        store.record_run_start(&run_id, &args.session_id, prompt)?;
        let res = client
            .prompt_and_wait(prompt, Duration::from_secs(args.timeout), None, |evt| {
                if !json_out {
                    if let RunEvent::TextDelta(d) = evt {
                        print!("{d}");
                        let _ = std::io::stdout().flush();
                    }
                }
            })
            .await;

        match res {
            Ok(r) => {
                let cp_id = Uuid::new_v4().to_string();
                let cp_label = if recovery_mode == "recover_interrupted" {
                    "recovery-turn-complete"
                } else {
                    "reopen-turn-complete"
                };
                store.save_checkpoint(
                    &cp_id,
                    &args.session_id,
                    &run_id,
                    cp_label,
                    &json!({ "status": r.status, "recovery_mode": recovery_mode }).to_string(),
                )?;
                store.record_run_end(&run_id, "completed", Some(&r.status), None)?;
                store.upsert_session(
                    &args.session_id,
                    "omp",
                    &existing.project_path,
                    args.model.as_deref(),
                    existing.profile.as_deref(),
                    "completed",
                    Some(&r.assistant_text.chars().take(200).collect::<String>()),
                )?;
                Some(r)
            }
            Err(e) => {
                let _ = client.shutdown().await;
                let fail_status = if matches!(e, OmpError::Cancelled) {
                    "interrupted"
                } else {
                    "failed"
                };
                let _ =
                    store.record_run_end(&run_id, fail_status, Some("error"), Some(&e.to_string()));
                let _ = store.upsert_session(
                    &args.session_id,
                    "omp",
                    &existing.project_path,
                    args.model.as_deref(),
                    existing.profile.as_deref(),
                    fail_status,
                    None,
                );
                return Err(e.into());
            }
        }
    } else {
        None
    };

    let _ = client.shutdown().await;

    if json_out {
        println!(
            "{}",
            json!({
                "session_id": args.session_id,
                "recovery_mode": recovery_mode,
                "previous_status": existing.status,
                "last_run": latest_run,
                "last_checkpoint": latest_checkpoint,
                "state": state["data"],
                "result": result,
            })
        );
    } else if let Some(r) = result {
        println!(
            "\n\n[session_id: {} mode={} previous_status={} status={}]",
            args.session_id, recovery_mode, existing.status, r.status
        );
    } else {
        println!(
            "Session {} opened (mode={}, previous_status={}, last_checkpoint={}).",
            args.session_id,
            recovery_mode,
            existing.status,
            latest_checkpoint
                .as_ref()
                .map(|c| c.label.as_str())
                .unwrap_or("none")
        );
    }
    Ok(0)
}

fn split_model_selector(sel: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(s) = sel else {
        return (None, None);
    };
    if let Some((p, m)) = s.split_once('/') {
        (Some(p.to_string()), Some(m.to_string()))
    } else {
        (None, Some(s.to_string()))
    }
}
