use crate::cli::{ResumeArgs, RunArgs, RunRuntime, SessionsSubcommand};
use crate::commands::diagnostics::{probe_routing_context, read_project_profiles};
use agentos_core::config::resolve_config;
use agentos_core::error::AgentOsError;
use agentos_core::paths::{ensure_not_symlink, AgentOsPaths};
use agentos_core::policy::{
    parse_duration_secs, resolve_execution_policy, BudgetMode, ExecutionPolicy, PolicyOverrides,
};
use agentos_core::redact::redact_secrets;
use agentos_core::routing::{resolve_route_with_models, RouteRequest};
use agentos_core::state::{SessionMetadata, StateStore};
use agentos_core::sync::sha256_hex;
use agentos_runtime::codex::{self, CodexError, CodexExecConfig};
use agentos_runtime::commandcode::{self, CommandCodeConfig, CommandCodeError};
use agentos_runtime::omp::{OmpError, OmpLaunchConfig, OmpRpcClient};
use agentos_runtime::RunEvent;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::watch;
use uuid::Uuid;

pub async fn cmd_run(paths: &AgentOsPaths, args: &RunArgs, json_out: bool) -> anyhow::Result<u8> {
    let cwd = match &args.cwd {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };
    if !cwd.is_dir() {
        return Err(AgentOsError::Validation(format!(
            "working directory does not exist: {}",
            cwd.display()
        ))
        .into());
    }
    let canon_cwd = std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
    let project_id = sha256_hex(canon_cwd.to_string_lossy().as_bytes())[..16].to_string();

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

    let requested_runtime = args.runtime.map(|r| match r {
        RunRuntime::Omp => "omp".to_string(),
        RunRuntime::Commandcode => "commandcode".to_string(),
        RunRuntime::Codex => "codex".to_string(),
    });
    let unified_timeout = unify_timeout_flags(args.timeout, args.max_time.as_deref())?;

    let route_ctx = probe_routing_context(paths).await?;
    let route_decision = if args.model.is_none() {
        let filtered_candidates: Vec<_> = match &requested_runtime {
            Some(rt) => route_ctx
                .candidates
                .iter()
                .filter(|c| &c.harness == rt)
                .cloned()
                .collect(),
            None => route_ctx.candidates.clone(),
        };
        let req = RouteRequest {
            role: args.role.clone(),
            execution_profile: resolved.effective.general.default_profile.clone(),
            required_capabilities: Vec::new(),
            reasoning_override: args.effort.clone(),
            allow_paid_overage: resolved.effective.security.paid_overage,
        };
        Some(resolve_route_with_models(
            &route_ctx.rules,
            &route_ctx.tiers,
            &route_ctx.budgets,
            &req,
            &filtered_candidates,
            &route_ctx.registry,
        )?)
    } else {
        None
    };

    let policy = resolve_execution_policy(
        &paths.repo_root,
        &resolved,
        &canon_cwd,
        &PolicyOverrides {
            runtime: requested_runtime,
            model: args.model.clone(),
            reasoning: args.effort.clone(),
            profile: exec_profile.map(String::from),
            max_time_secs: unified_timeout,
            max_turns: args.max_turns,
            max_cost_usd: args.max_cost,
            read_only: args.read_only,
            allow_policy_override: args.allow_policy_override,
            previous_policy: None,
            verified_models: route_ctx.registry,
            route_decision,
        },
    )?;

    let agentos_session_id = args
        .session_id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let run_id = Uuid::new_v4().to_string();

    if args.dry_run {
        if json_out {
            println!(
                "{}",
                json!({
                    "dry_run": true,
                    "session_id": agentos_session_id,
                    "project_id": project_id,
                    "cwd": canon_cwd,
                    "minimal": args.minimal,
                    "policy": policy,
                })
            );
        } else {
            println!(
                "Dry-run ExecutionPolicy: runtime={}, profile={}, cwd={}, session_id={}, model={}, reasoning={}, max_time={}s, max_turns={:?}, read_only={}",
                policy.runtime,
                policy.profile,
                canon_cwd.display(),
                agentos_session_id,
                policy.model.as_deref().unwrap_or("default"),
                policy.reasoning,
                policy.max_time_secs,
                policy.max_turns,
                policy.write_restrictions.read_only
            );
            println!(
                "  Budget     : {:?} (paid_overage={})",
                policy.budget.mode, policy.budget.allow_paid_overage
            );
            if !policy.limitations.is_empty() {
                println!("  Limitations: {}", policy.limitations.join("; "));
            }
            println!("  Provenance :");
            for (k, src) in &policy.provenance {
                println!("    {k:<28} <- {src}");
            }
        }
        return Ok(0);
    }

    let policy_json = serde_json::to_string(&policy)?;
    let session_dir_str = args
        .session_dir
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());

    let store = StateStore::open(&paths.state_db_path())?;
    let meta = SessionMetadata {
        runtime_session_id: None,
        project_id: Some(&project_id),
        task_id: args.task_id.as_deref(),
        provider: policy.provider.as_deref(),
        reasoning: Some(&policy.reasoning),
        session_dir: session_dir_str.as_deref(),
        policy_json: Some(&policy_json),
    };
    store.upsert_session_with_meta(
        &agentos_session_id,
        &policy.runtime,
        &canon_cwd.to_string_lossy(),
        policy.model.as_deref(),
        Some(&policy.profile),
        "running",
        None,
        &meta,
    )?;
    store.record_run_start(&run_id, &agentos_session_id, &args.prompt)?;

    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = cancel_tx.send(true);
    });

    match policy.runtime.as_str() {
        "commandcode" => {
            let cfg = CommandCodeConfig {
                binary_path: None,
                cwd: canon_cwd.clone(),
                prompt: args.prompt.clone(),
                max_turns: policy.max_turns.unwrap_or(10),
                model: policy.model.clone(),
                effort: Some(policy.reasoning.clone()),
                permission_mode: Some(if policy.write_restrictions.read_only {
                    "plan".to_string()
                } else {
                    "accept-edits".to_string()
                }),
                timeout: Duration::from_secs(policy.max_time_secs),
            };

            match commandcode::run_headless_config_with_cancel(&cfg, Some(&mut cancel_rx)).await {
                Ok(res) => {
                    if let Some(ref ext_sid) = res.session_id {
                        store.set_runtime_session_id(&agentos_session_id, ext_sid)?;
                    }
                    let summary: String = res.assistant_text.chars().take(200).collect();
                    store.record_run_end(&run_id, "completed", Some("done"), None)?;
                    let done_meta = SessionMetadata {
                        runtime_session_id: res.session_id.as_deref(),
                        ..meta
                    };
                    store.upsert_session_with_meta(
                        &agentos_session_id,
                        "commandcode",
                        &canon_cwd.to_string_lossy(),
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        "completed",
                        Some(&summary),
                        &done_meta,
                    )?;
                    if let Some(ref hpath) = args.handoff {
                        write_handoff_file(
                            hpath,
                            "commandcode",
                            &agentos_session_id,
                            res.session_id.as_deref(),
                            &run_id,
                            &canon_cwd,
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
                                "session_id": agentos_session_id,
                                "runtime_session_id": res.session_id,
                                "run_id": run_id,
                                "project_id": project_id,
                                "status": "completed",
                                "events_count": res.events_count,
                                "output": res.assistant_text,
                            })
                        );
                    } else {
                        println!("{}", res.assistant_text);
                        println!("\n[session_id: {agentos_session_id}]");
                    }
                    Ok(0)
                }
                Err(e) => {
                    let fail_status = if matches!(e, CommandCodeError::Cancelled) {
                        "interrupted"
                    } else {
                        "failed"
                    };
                    finalize_failed_run(
                        &store,
                        &agentos_session_id,
                        &run_id,
                        "commandcode",
                        &canon_cwd,
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        fail_status,
                        &e.to_string(),
                        &meta,
                    );
                    if matches!(e, CommandCodeError::Unauthorized(_)) {
                        return Err(AgentOsError::Unauthorized(e.to_string()).into());
                    }
                    Err(e.into())
                }
            }
        }
        "codex" => {
            let cfg = CodexExecConfig {
                binary_path: None,
                cwd: canon_cwd.clone(),
                prompt: args.prompt.clone(),
                model: policy.model.clone(),
                reasoning_effort: Some(policy.reasoning.clone()),
                sandbox: if policy.write_restrictions.read_only {
                    "read-only".to_string()
                } else {
                    "workspace-write".to_string()
                },
                ephemeral: false,
                skip_git_repo_check: !canon_cwd.join(".git").exists(),
                ignore_user_config: true,
                timeout: Duration::from_secs(policy.max_time_secs),
            };

            match codex::run_exec_with_cancel(&cfg, Some(&mut cancel_rx)).await {
                Ok(res) => {
                    if let Some(ref ext_sid) = res.session_id {
                        store.set_runtime_session_id(&agentos_session_id, ext_sid)?;
                    }
                    let summary: String = res.assistant_text.chars().take(200).collect();
                    store.record_run_end(&run_id, "completed", Some("done"), None)?;
                    let done_meta = SessionMetadata {
                        runtime_session_id: res.session_id.as_deref(),
                        ..meta
                    };
                    store.upsert_session_with_meta(
                        &agentos_session_id,
                        "codex",
                        &canon_cwd.to_string_lossy(),
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        "completed",
                        Some(&summary),
                        &done_meta,
                    )?;
                    if let Some(ref hpath) = args.handoff {
                        write_handoff_file(
                            hpath,
                            "codex",
                            &agentos_session_id,
                            res.session_id.as_deref(),
                            &run_id,
                            &canon_cwd,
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
                                "session_id": agentos_session_id,
                                "runtime_session_id": res.session_id,
                                "run_id": run_id,
                                "project_id": project_id,
                                "status": "completed",
                                "events_count": res.events_count,
                                "output": res.assistant_text,
                            })
                        );
                    } else {
                        println!("{}", res.assistant_text);
                        println!("\n[session_id: {agentos_session_id}]");
                    }
                    Ok(0)
                }
                Err(e) => {
                    let fail_status = if matches!(e, CodexError::Cancelled) {
                        "interrupted"
                    } else {
                        "failed"
                    };
                    finalize_failed_run(
                        &store,
                        &agentos_session_id,
                        &run_id,
                        "codex",
                        &canon_cwd,
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        fail_status,
                        &e.to_string(),
                        &meta,
                    );
                    if matches!(e, CodexError::Unauthorized(_)) {
                        return Err(AgentOsError::Unauthorized(e.to_string()).into());
                    }
                    Err(e.into())
                }
            }
        }
        _ => {
            let omp_max_cost = match policy.budget.mode {
                BudgetMode::MonetaryCap { max_cost_usd } => Some(max_cost_usd),
                _ => None,
            };
            let minimal_cfg = if args.minimal {
                resolve_omp_minimal_config(paths)
            } else {
                None
            };

            let launch = OmpLaunchConfig {
                binary_path: None,
                cwd: Some(canon_cwd.clone()),
                minimal_config: minimal_cfg,
                session_id: Some(agentos_session_id.clone()),
                session_dir: args.session_dir.clone(),
                model: policy.model.clone(),
                thinking: Some(policy.reasoning.clone()),
                max_time: Some(policy.max_time_secs.to_string()),
                max_cost: omp_max_cost,
                minimal_flags: args.minimal,
                no_session: false,
                read_only: policy.write_restrictions.read_only,
                allowed_tools: policy.permissions.tool_restrictions.clone(),
                approval_mode: Some(policy.permissions.harness_permission_mode.clone()),
                no_pty: policy.write_restrictions.read_only,
            };

            let mut client = match OmpRpcClient::spawn(&launch, Duration::from_secs(30)).await {
                Ok(c) => c,
                Err(e) => {
                    finalize_failed_run(
                        &store,
                        &agentos_session_id,
                        &run_id,
                        "omp",
                        &canon_cwd,
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        "failed",
                        &e.to_string(),
                        &meta,
                    );
                    if matches!(e, OmpError::AuthFailed(_)) {
                        return Err(AgentOsError::Unauthorized(e.to_string()).into());
                    }
                    return Err(e.into());
                }
            };

            let res = client
                .prompt_and_wait(
                    &args.prompt,
                    Duration::from_secs(policy.max_time_secs),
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
                        &agentos_session_id,
                        &run_id,
                        "turn-complete",
                        &json!({ "status": r.status }).to_string(),
                    )?;
                    store.record_run_end(&run_id, "completed", Some(&r.status), None)?;
                    store.upsert_session_with_meta(
                        &agentos_session_id,
                        "omp",
                        &canon_cwd.to_string_lossy(),
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        "completed",
                        Some(&r.assistant_text.chars().take(200).collect::<String>()),
                        &meta,
                    )?;
                    if let Some(ref hpath) = args.handoff {
                        write_handoff_file(
                            hpath,
                            "omp",
                            &agentos_session_id,
                            Some(&agentos_session_id),
                            &run_id,
                            &canon_cwd,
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
                                "session_id": agentos_session_id,
                                "runtime_session_id": agentos_session_id,
                                "run_id": run_id,
                                "project_id": project_id,
                                "status": r.status,
                                "assistant_text": r.assistant_text,
                            })
                        );
                    } else {
                        println!("\n\n[session_id: {agentos_session_id}]");
                    }
                    Ok(0)
                }
                Err(e) => {
                    let status = if matches!(e, OmpError::Cancelled) {
                        "interrupted"
                    } else {
                        "failed"
                    };
                    finalize_failed_run(
                        &store,
                        &agentos_session_id,
                        &run_id,
                        "omp",
                        &canon_cwd,
                        policy.model.as_deref(),
                        Some(&policy.profile),
                        status,
                        &e.to_string(),
                        &meta,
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
fn finalize_failed_run(
    store: &StateStore,
    session_id: &str,
    run_id: &str,
    runtime: &str,
    cwd: &Path,
    model: Option<&str>,
    profile: Option<&str>,
    status: &str,
    err_msg: &str,
    meta: &SessionMetadata<'_>,
) {
    let cp_id = Uuid::new_v4().to_string();
    let label = if status == "interrupted" {
        "run-interrupted"
    } else {
        "run-failed"
    };
    let _ = store.save_checkpoint(
        &cp_id,
        session_id,
        run_id,
        label,
        &json!({ "status": status, "error": err_msg }).to_string(),
    );
    let _ = store.record_run_end(run_id, status, Some("error"), Some(err_msg));
    let _ = store.upsert_session_with_meta(
        session_id,
        runtime,
        &cwd.to_string_lossy(),
        model,
        profile,
        status,
        None,
        meta,
    );
}

#[allow(clippy::too_many_arguments)]
fn write_handoff_file(
    path: &Path,
    runtime: &str,
    session_id: &str,
    runtime_session_id: Option<&str>,
    run_id: &str,
    cwd: &Path,
    status: &str,
    prompt: &str,
    output: &str,
) -> anyhow::Result<()> {
    ensure_not_symlink(path)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let clean_prompt = redact_secrets(prompt);
    let clean_output = redact_secrets(output);
    let rt_line = runtime_session_id
        .map(|s| format!("- **Runtime Session ID**: `{s}`\n"))
        .unwrap_or_default();
    let body = format!(
        "# AgentOS Task Handoff\n\n- **Runtime**: `{runtime}`\n- **Session ID**: `{session_id}`\n{rt_line}- **Run ID**: `{run_id}`\n- **Workspace**: `{}`\n- **Status**: `{status}`\n\n## Objective\n{clean_prompt}\n\n## Worker Output Summary\n{clean_output}\n",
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
                    let rt_ref = s
                        .runtime_session_id
                        .as_deref()
                        .map(|r| format!(" rt_sid={r}"))
                        .unwrap_or_default();
                    println!(
                        "{}  [{:<11}] runtime={:<11} updated={}{}",
                        s.id, s.status, s.runtime, s.updated_at, rt_ref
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

    // Enforce runtime-specific recovery dispatch: never redirect Codex or Command Code to OMP.
    if existing.runtime != "omp" {
        return Err(AgentOsError::Unsupported(format!(
            "unsupported_recovery: resume/recovery is not yet supported for runtime '{}' (session '{}'); refusing to redirect to OMP",
            existing.runtime, existing.id
        ))
        .into());
    }

    // Restore original directory and require explicit --confirm-cwd if overriding to a different dir.
    let orig_dir = PathBuf::from(&existing.project_path);
    let canon_orig = std::fs::canonicalize(&orig_dir).unwrap_or_else(|_| orig_dir.clone());
    let effective_cwd = match &args.cwd {
        Some(custom) => {
            let canon_custom = std::fs::canonicalize(custom).unwrap_or_else(|_| custom.clone());
            if canon_custom != canon_orig && !args.confirm_cwd {
                return Err(AgentOsError::Validation(format!(
                    "directory '{}' differs from original session directory '{}'; pass --confirm-cwd to continue in a different directory",
                    custom.display(),
                    orig_dir.display()
                ))
                .into());
            }
            canon_custom
        }
        None => canon_orig.clone(),
    };
    if !effective_cwd.is_dir() {
        return Err(AgentOsError::NotFound(format!(
            "session workspace directory does not exist: {}",
            effective_cwd.display()
        ))
        .into());
    }

    let restored_policy_prev: Option<ExecutionPolicy> = match existing.policy_json.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(serde_json::from_str(raw).map_err(|e| {
            AgentOsError::Validation(format!(
                "corrupt stored policy_json for session '{}': {e}",
                existing.id
            ))
        })?),
        _ => None,
    };

    let proj_toml = effective_cwd.join(".agentos").join("project.toml");
    let (machine, domain, proj_exec) = read_project_profiles(&proj_toml);
    let exec_profile = args
        .profile
        .as_deref()
        .or(existing.profile.as_deref())
        .or(restored_policy_prev.as_ref().map(|p| p.profile.as_str()))
        .or(proj_exec.as_deref());

    let resolved = resolve_config(
        &paths.repo_root,
        Some(&paths.user_config_path()),
        machine.as_deref(),
        domain.as_deref(),
        exec_profile,
        proj_toml.is_file().then_some(proj_toml.as_path()),
        None,
    )?;

    let route_ctx = probe_routing_context(paths).await?;
    let unified_timeout = unify_timeout_flags(args.timeout, args.max_time.as_deref())?;

    let policy = resolve_execution_policy(
        &paths.repo_root,
        &resolved,
        &effective_cwd,
        &PolicyOverrides {
            runtime: Some(existing.runtime.clone()),
            model: args.model.clone().or_else(|| existing.model.clone()),
            reasoning: args.effort.clone().or_else(|| existing.reasoning.clone()),
            profile: exec_profile.map(String::from),
            max_time_secs: unified_timeout,
            max_turns: None,
            max_cost_usd: None,
            read_only: args.read_only,
            allow_policy_override: args.allow_policy_override,
            previous_policy: restored_policy_prev,
            verified_models: route_ctx.registry,
            route_decision: None,
        },
    )?;

    let recovery_mode = if existing.status == "completed"
        && latest_run.as_ref().is_none_or(|r| r.status == "completed")
    {
        if args.prompt.is_some() {
            "continue_existing"
        } else {
            "reopen_completed"
        }
    } else {
        "recover_interrupted"
    };

    let restored_session_dir = args
        .session_dir
        .clone()
        .or_else(|| existing.session_dir.as_ref().map(PathBuf::from));
    let runtime_sid = existing
        .runtime_session_id
        .clone()
        .unwrap_or_else(|| existing.id.clone());

    if args.dry_run {
        if json_out {
            println!(
                "{}",
                json!({
                    "dry_run": true,
                    "session_id": existing.id,
                    "runtime_session_id": runtime_sid,
                    "recovery_mode": recovery_mode,
                    "restored_cwd": effective_cwd,
                    "restored_session_dir": restored_session_dir,
                    "last_checkpoint": latest_checkpoint,
                    "policy": policy,
                })
            );
        } else {
            println!(
                "Resume dry-run: session_id={}, mode={}, cwd={}, runtime={}, model={}, profile={}",
                existing.id,
                recovery_mode,
                effective_cwd.display(),
                policy.runtime,
                policy.model.as_deref().unwrap_or("default"),
                policy.profile
            );
        }
        return Ok(0);
    }

    let minimal_cfg = if args.minimal {
        resolve_omp_minimal_config(paths)
    } else {
        None
    };
    let omp_max_cost = match policy.budget.mode {
        BudgetMode::MonetaryCap { max_cost_usd } => Some(max_cost_usd),
        _ => None,
    };
    let launch = OmpLaunchConfig {
        binary_path: None,
        cwd: Some(effective_cwd.clone()),
        minimal_config: minimal_cfg,
        session_id: None,
        session_dir: restored_session_dir.clone(),
        model: policy.model.clone(),
        thinking: Some(policy.reasoning.clone()),
        max_time: Some(policy.max_time_secs.to_string()),
        max_cost: omp_max_cost,
        minimal_flags: args.minimal,
        no_session: false,
        read_only: policy.write_restrictions.read_only,
        allowed_tools: policy.permissions.tool_restrictions.clone(),
        approval_mode: Some(policy.permissions.harness_permission_mode.clone()),
        no_pty: policy.write_restrictions.read_only,
    };

    let mut client = OmpRpcClient::spawn(&launch, Duration::from_secs(30)).await?;
    let (provider, model_id) = split_model_selector(policy.model.as_deref());
    if let Err(e) = client
        .open_session(
            Some(&runtime_sid),
            restored_session_dir.as_deref(),
            provider.as_deref(),
            model_id.as_deref(),
        )
        .await
    {
        let _ = client.shutdown().await;
        return Err(e.into());
    }

    if let Err(e) = client
        .verify_tool_policy(
            policy.write_restrictions.read_only,
            policy.permissions.tool_restrictions.as_deref(),
        )
        .await
    {
        let _ = client.shutdown().await;
        return Err(e.into());
    }

    let state = match client.get_state().await {
        Ok(s) => s,
        Err(e) => {
            let _ = client.shutdown().await;
            return Err(e.into());
        }
    };

    let policy_json = serde_json::to_string(&policy)?;
    let sdir_str = restored_session_dir
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());
    let meta = SessionMetadata {
        runtime_session_id: Some(&runtime_sid),
        project_id: existing.project_id.as_deref(),
        task_id: existing.task_id.as_deref(),
        provider: policy.provider.as_deref(),
        reasoning: Some(&policy.reasoning),
        session_dir: sdir_str.as_deref(),
        policy_json: Some(&policy_json),
    };

    let result = if let Some(prompt) = &args.prompt {
        let run_id = Uuid::new_v4().to_string();
        store.record_run_start(&run_id, &existing.id, prompt)?;
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            let _ = cancel_tx.send(true);
        });

        let res = client
            .prompt_and_wait(
                prompt,
                Duration::from_secs(policy.max_time_secs),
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

        match res {
            Ok(r) => {
                let cp_id = Uuid::new_v4().to_string();
                let cp_label = if recovery_mode == "recover_interrupted" {
                    "recovery-turn-complete"
                } else {
                    "continue-turn-complete"
                };
                store.save_checkpoint(
                    &cp_id,
                    &existing.id,
                    &run_id,
                    cp_label,
                    &json!({ "status": r.status, "recovery_mode": recovery_mode }).to_string(),
                )?;
                store.record_run_end(&run_id, "completed", Some(&r.status), None)?;
                store.upsert_session_with_meta(
                    &existing.id,
                    "omp",
                    &effective_cwd.to_string_lossy(),
                    policy.model.as_deref(),
                    Some(&policy.profile),
                    "completed",
                    Some(&r.assistant_text.chars().take(200).collect::<String>()),
                    &meta,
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
                finalize_failed_run(
                    &store,
                    &existing.id,
                    &run_id,
                    "omp",
                    &effective_cwd,
                    policy.model.as_deref(),
                    Some(&policy.profile),
                    fail_status,
                    &e.to_string(),
                    &meta,
                );
                if matches!(e, OmpError::AuthFailed(_)) {
                    return Err(AgentOsError::Unauthorized(e.to_string()).into());
                }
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
                "session_id": existing.id,
                "runtime_session_id": runtime_sid,
                "recovery_mode": recovery_mode,
                "previous_status": existing.status,
                "restored_cwd": effective_cwd,
                "last_run": latest_run,
                "last_checkpoint": latest_checkpoint,
                "state": state["data"],
                "result": result,
            })
        );
    } else if let Some(r) = result {
        println!(
            "\n\n[session_id: {} mode={} previous_status={} status={}]",
            existing.id, recovery_mode, existing.status, r.status
        );
    } else {
        println!(
            "Session {} opened (mode={}, previous_status={}, cwd={}, last_checkpoint={}).",
            existing.id,
            recovery_mode,
            existing.status,
            effective_cwd.display(),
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

fn unify_timeout_flags(
    timeout: Option<u64>,
    max_time: Option<&str>,
) -> anyhow::Result<Option<u64>> {
    if timeout == Some(0) {
        return Err(AgentOsError::Validation("timeout must be >= 1 second".into()).into());
    }
    let parsed_max = max_time.map(parse_duration_secs).transpose()?;
    match (timeout, parsed_max) {
        (Some(t), Some(m)) if t != m => Err(AgentOsError::Validation(format!(
            "conflicting --timeout ({t}s) and --max-time ({m}s); specify one or matching values"
        ))
        .into()),
        (Some(t), _) => Ok(Some(t)),
        (None, Some(m)) => Ok(Some(m)),
        (None, None) => Ok(None),
    }
}

/// Resolves the OMP minimal config overlay, preferring the synced managed file in
/// `agentos_home` and falling back to the repository copy.
pub fn resolve_omp_minimal_config(paths: &AgentOsPaths) -> Option<PathBuf> {
    let synced = paths.agentos_home.join("adapters/omp/minimal-config.yml");
    if synced.is_file() {
        return Some(synced);
    }
    let repo_copy = paths.repo_root.join("adapters/omp/minimal-config.yml");
    if repo_copy.is_file() {
        return Some(repo_copy);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolve_omp_minimal_config_prefers_synced_home_copy() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        let target = tmp.path().join("target");
        std::fs::create_dir_all(repo.join("adapters/omp")).unwrap();
        std::fs::write(repo.join("adapters/omp/minimal-config.yml"), "repo").unwrap();

        let paths = AgentOsPaths {
            repo_root: repo.clone(),
            agentos_home: home.clone(),
            target_home: target,
        };
        assert_eq!(
            resolve_omp_minimal_config(&paths),
            Some(repo.join("adapters/omp/minimal-config.yml"))
        );

        std::fs::create_dir_all(home.join("adapters/omp")).unwrap();
        std::fs::write(home.join("adapters/omp/minimal-config.yml"), "synced").unwrap();
        assert_eq!(
            resolve_omp_minimal_config(&paths),
            Some(home.join("adapters/omp/minimal-config.yml"))
        );
    }
}
