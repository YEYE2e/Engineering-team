use crate::cli::{
    AgentsSubcommand, ContextArgs, InitArgs, ModelsSubcommand, ProfilesSubcommand,
    ProvidersSubcommand, RollbackArgs, RouteArgs, SkillsSubcommand, SyncArgs, ToolsSubcommand,
    UpdateArgs, UseArgs,
};
use agentos_core::agents::list_agents;
use agentos_core::config::{resolve_config, ConfigLayer};
use agentos_core::error::AgentOsError;
use agentos_core::init::init_project;
use agentos_core::paths::AgentOsPaths;
use agentos_core::profiles::{apply_project_profiles, find_profile, list_profiles, ProfileKind};
use agentos_core::routing::{
    apply_local_model_authorizations, load_budgets, load_local_authorized_models,
    load_model_registry, load_model_tiers, load_providers, load_routing_rules,
    resolve_route_with_models, FinancialRestriction, HarnessCandidate, ModelAuthStatus,
    ModelAvailability, RouteRequest,
};
use agentos_core::skills::{discover_repo_skills, validate_repo_skills};
use agentos_core::state::StateStore;
use agentos_core::sync::{
    apply_sync, plan_sync, recover_interrupted_sync_with_options, rollback_sync_with_options,
    SyncActionKind,
};
use agentos_core::tools::{
    check_exclusions, load_tool_manifests, load_tools_lock, verify_tool, ToolStatus,
};
use agentos_runtime::{codex, commandcode, omp};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

pub fn cmd_install(paths: &AgentOsPaths, json_out: bool) -> anyhow::Result<u8> {
    std::fs::create_dir_all(&paths.agentos_home)?;
    let _store = StateStore::open(&paths.state_db_path())?;
    let pointer_path = paths.agentos_home.join("repo-path.txt");
    std::fs::write(&pointer_path, paths.repo_root.display().to_string())?;

    if json_out {
        println!(
            "{}",
            json!({
                "status": "ok",
                "repo_root": paths.repo_root,
                "agentos_home": paths.agentos_home,
                "state_db": paths.state_db_path(),
            })
        );
    } else {
        println!("AgentOS initialized:");
        println!("  Repo root : {}", paths.repo_root.display());
        println!("  Home dir  : {}", paths.agentos_home.display());
        println!("  State DB  : {}", paths.state_db_path().display());
        println!("Next: run `agentos doctor` and `agentos sync --dry-run`.");
    }
    Ok(0)
}

#[derive(Serialize)]
struct DoctorCheck {
    name: String,
    status: &'static str,
    detail: String,
}

pub async fn cmd_doctor(paths: &AgentOsPaths, json_out: bool) -> anyhow::Result<u8> {
    let mut checks = Vec::new();
    let mut has_error = false;
    let mut has_warn = false;

    // 1. Config resolution & global instruction size
    match resolve_config(
        &paths.repo_root,
        Some(&paths.user_config_path()),
        None,
        None,
        None,
        None,
        None,
    ) {
        Ok(cfg) => {
            checks.push(DoctorCheck {
                name: "config".into(),
                status: "OK",
                detail: format!(
                    "preferred_runtime={}, default_profile={}",
                    cfg.effective.runtime.preferred, cfg.effective.general.default_profile
                ),
            });
            let global_inst = paths.repo_root.join("instructions").join("global.md");
            if let Ok(meta) = std::fs::metadata(&global_inst) {
                let cap = cfg.effective.context.max_global_instruction_bytes as u64;
                if meta.len() <= cap {
                    checks.push(DoctorCheck {
                        name: "instructions/global.md".into(),
                        status: "OK",
                        detail: format!("{} bytes (cap {cap})", meta.len()),
                    });
                } else {
                    has_warn = true;
                    checks.push(DoctorCheck {
                        name: "instructions/global.md".into(),
                        status: "WARN",
                        detail: format!("{} bytes exceeds cap {cap}", meta.len()),
                    });
                }
            }
        }
        Err(e) => {
            has_error = true;
            checks.push(DoctorCheck {
                name: "config".into(),
                status: "ERROR",
                detail: e.to_string(),
            });
        }
    }

    // 2. Exclusions hygiene
    let exclusions = check_exclusions(&paths.repo_root)?;
    if exclusions.is_empty() {
        checks.push(DoctorCheck {
            name: "exclusions".into(),
            status: "OK",
            detail: "zero excluded tools configured".into(),
        });
    } else {
        has_error = true;
        checks.push(DoctorCheck {
            name: "exclusions".into(),
            status: "ERROR",
            detail: format!("excluded entries present: {}", exclusions.join(", ")),
        });
    }

    // 3. Tools functional verification (differentiates verified vs installed vs configured vs degraded)
    let manifests = load_tool_manifests(&paths.repo_root)?;
    for m in &manifests {
        let det = verify_tool(m, &paths.target_home);
        let status_label = match det.status {
            ToolStatus::Verified => "VERIFIED",
            ToolStatus::Configured => "CONFIGURED",
            ToolStatus::Installed => "INSTALLED",
            ToolStatus::Detected => {
                has_warn = true;
                "DETECTED"
            }
            ToolStatus::Unauthorized => {
                has_warn = true;
                "UNAUTHORIZED"
            }
            ToolStatus::Degraded => {
                has_warn = true;
                "DEGRADED"
            }
            ToolStatus::Pending => {
                has_warn = true;
                "PENDING"
            }
            ToolStatus::Missing => {
                has_warn = true;
                "MISSING"
            }
            ToolStatus::Unsupported => "UNSUPPORTED",
            ToolStatus::Disabled => "DISABLED",
        };
        let detail = match (&det.detected_version, &det.notes) {
            (Some(v), Some(n)) => format!("{v} ({n})"),
            (Some(v), None) => v.clone(),
            (None, Some(n)) => n.clone(),
            (None, None) => det.status.to_string(),
        };
        checks.push(DoctorCheck {
            name: format!("tool:{}", m.id),
            status: status_label,
            detail,
        });
    }

    // 4. Runtimes & Harnesses
    match omp::omp_version().await {
        Ok(ver) => {
            let auth_count = omp::authorized_providers().await.len();
            checks.push(DoctorCheck {
                name: "runtime:omp".into(),
                status: if auth_count > 0 {
                    "AUTHORIZED"
                } else {
                    "UNAUTHORIZED"
                },
                detail: format!("{ver}, authorized_providers={auth_count}"),
            });
        }
        Err(e) => {
            has_error = true;
            checks.push(DoctorCheck {
                name: "runtime:omp".into(),
                status: "ERROR",
                detail: e.to_string(),
            });
        }
    }

    match commandcode::commandcode_version().await {
        Ok(ver) => {
            let authed = commandcode::commandcode_authenticated()
                .await
                .unwrap_or(false);
            if !authed {
                has_warn = true;
            }
            checks.push(DoctorCheck {
                name: "adapter:commandcode".into(),
                status: if authed { "AUTHORIZED" } else { "UNAUTHORIZED" },
                detail: format!("v{ver}, authenticated={authed}"),
            });
        }
        Err(_) => {
            has_warn = true;
            checks.push(DoctorCheck {
                name: "adapter:commandcode".into(),
                status: "MISSING",
                detail: "binary not found".into(),
            });
        }
    }

    if let Some(ver) = codex::codex_version().await {
        let authed = codex::codex_authenticated().await.unwrap_or(false);
        if !authed {
            has_warn = true;
        }
        checks.push(DoctorCheck {
            name: "adapter:codex".into(),
            status: if authed { "AUTHORIZED" } else { "UNAUTHORIZED" },
            detail: format!("{ver}, authenticated={authed}"),
        });
    } else {
        has_warn = true;
        checks.push(DoctorCheck {
            name: "adapter:codex".into(),
            status: "MISSING",
            detail: "binary not found".into(),
        });
    }

    // 5. Skills validation
    let skill_report = validate_repo_skills(&paths.repo_root)?;
    if skill_report.issues.is_empty() {
        checks.push(DoctorCheck {
            name: "skills".into(),
            status: "OK",
            detail: format!(
                "{}/{} valid",
                skill_report.valid_count, skill_report.total_checked
            ),
        });
    } else {
        has_error = true;
        checks.push(DoctorCheck {
            name: "skills".into(),
            status: "ERROR",
            detail: format!("{} validation issue(s)", skill_report.issues.len()),
        });
    }

    // 6. State DB
    match StateStore::open(&paths.state_db_path()) {
        Ok(store) => {
            let count = store.list_sessions(100)?.len();
            checks.push(DoctorCheck {
                name: "state_db".into(),
                status: "OK",
                detail: format!("{} (sessions={count})", paths.state_db_path().display()),
            });
        }
        Err(e) => {
            has_error = true;
            checks.push(DoctorCheck {
                name: "state_db".into(),
                status: "ERROR",
                detail: e.to_string(),
            });
        }
    }

    if json_out {
        println!(
            "{}",
            json!({
                "status": if has_error { "error" } else if has_warn { "warn" } else { "ok" },
                "checks": checks,
            })
        );
    } else {
        for c in &checks {
            println!("[{:<12}] {:<24} {}", c.status, c.name, c.detail);
        }
    }

    Ok(if has_error { 3 } else { 0 })
}

pub fn cmd_status(paths: &AgentOsPaths, json_out: bool) -> anyhow::Result<u8> {
    let cwd = std::env::current_dir()?;
    let proj_toml = cwd.join(".agentos").join("project.toml");
    let (machine, domain, execution) = read_project_profiles(&proj_toml);
    let cfg = resolve_config(
        &paths.repo_root,
        Some(&paths.user_config_path()),
        machine.as_deref(),
        domain.as_deref(),
        execution.as_deref(),
        proj_toml.is_file().then_some(proj_toml.as_path()),
        None,
    )?;

    let store = StateStore::open(&paths.state_db_path())?;
    let sessions = store.list_sessions(5)?;
    let agents = list_agents(&paths.repo_root)?;
    let skills = discover_repo_skills(&paths.repo_root)?;

    if json_out {
        println!(
            "{}",
            json!({
                "repo_root": paths.repo_root,
                "agentos_home": paths.agentos_home,
                "cwd": cwd,
                "project_initialized": proj_toml.is_file(),
                "profiles": { "machine": machine, "domain": domain, "execution": execution },
                "preferred_runtime": cfg.effective.runtime.preferred,
                "agents_count": agents.len(),
                "skills_count": skills.len(),
                "recent_sessions": sessions.len(),
            })
        );
    } else {
        println!("AgentOS Status");
        println!("  Repo     : {}", paths.repo_root.display());
        println!("  Home     : {}", paths.agentos_home.display());
        println!(
            "  Project  : {} (initialized={})",
            cwd.display(),
            proj_toml.is_file()
        );
        println!(
            "  Profiles : machine={}, domain={}, execution={}",
            machine.as_deref().unwrap_or("default"),
            domain.as_deref().unwrap_or("none"),
            execution
                .as_deref()
                .unwrap_or(&cfg.effective.general.default_profile)
        );
        println!("  Runtime  : {}", cfg.effective.runtime.preferred);
        println!(
            "  Catalog  : {} agents, {} skills, {} recent sessions",
            agents.len(),
            skills.len(),
            sessions.len()
        );
    }
    Ok(0)
}

pub fn cmd_sync(
    paths: &AgentOsPaths,
    args: &SyncArgs,
    skills_only: bool,
    json_out: bool,
) -> anyhow::Result<u8> {
    let store = StateStore::open(&paths.state_db_path())?;
    if args.recover {
        let rec = recover_interrupted_sync_with_options(paths, &store, None, args.force)?;
        if json_out {
            println!("{}", serde_json::to_string_pretty(&rec)?);
        } else {
            println!(
                "Recovered interrupted sync '{}': restored={}, removed={}, cleaned={}",
                rec.tx_id, rec.restored_entries, rec.removed_entries, rec.backup_dir_cleaned
            );
        }
        return Ok(0);
    }
    let plan = plan_sync(paths, &store, skills_only)?;

    if !args.apply || args.dry_run {
        if json_out {
            println!("{}", serde_json::to_string_pretty(&plan)?);
        } else {
            println!(
                "Sync dry-run ({} items, {} conflicts):",
                plan.items.len(),
                plan.conflicts
            );
            for item in &plan.items {
                let tag = match item.action {
                    SyncActionKind::Create => "CREATE",
                    SyncActionKind::Update => "UPDATE",
                    SyncActionKind::Skip => "SKIP",
                    SyncActionKind::Conflict => "CONFLICT",
                };
                println!(
                    "  [{tag:<8}] {} -> {} ({})",
                    item.source_path.display(),
                    item.target_path.display(),
                    item.reason
                );
            }
            if !args.apply {
                println!("Pass --apply to write changes (with automatic backup).");
            }
        }
        return Ok(if plan.conflicts > 0 { 5 } else { 0 });
    }

    let result = apply_sync(paths, &store, &plan, args.force)?;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!(
            "Sync applied: created={}, updated={}, skipped={}, backup_id={}",
            result.created,
            result.updated,
            result.skipped,
            result.backup_id.as_deref().unwrap_or("none")
        );
    }
    Ok(0)
}

pub fn cmd_rollback(
    paths: &AgentOsPaths,
    args: &RollbackArgs,
    json_out: bool,
) -> anyhow::Result<u8> {
    let store = StateStore::open(&paths.state_db_path())?;
    let restored_id = rollback_sync_with_options(paths, &store, args.id.as_deref(), args.force)?;
    if json_out {
        println!(
            "{}",
            json!({ "status": "ok", "rolled_back_backup_id": restored_id })
        );
    } else {
        println!("Rolled back sync backup '{restored_id}'.");
    }
    Ok(0)
}

pub async fn cmd_update(
    paths: &AgentOsPaths,
    _args: &UpdateArgs,
    json_out: bool,
) -> anyhow::Result<u8> {
    let manifests = load_tool_manifests(&paths.repo_root)?;
    let lock_entries = load_tools_lock(&paths.repo_root)?;
    let mut rows = Vec::new();
    for m in &manifests {
        let det = verify_tool(m, &paths.target_home);
        let lock_target = lock_entries
            .get(&m.id)
            .map(|l| l.target_version.as_str())
            .unwrap_or(m.target_version.as_str());
        rows.push(json!({
            "id": m.id,
            "lock_target_version": lock_target,
            "manifest_target_version": m.target_version,
            "observed_version": m.observed_version,
            "detected_version": det.detected_version,
            "status": det.status,
            "update_policy": m.update_policy,
        }));
    }
    let omp_lock =
        std::fs::read_to_string(paths.repo_root.join("upstream/omp.lock.toml")).unwrap_or_default();
    let omp_live = omp::omp_version().await.ok();

    if json_out {
        println!(
            "{}",
            json!({
                "omp_live": omp_live,
                "omp_lock_present": !omp_lock.is_empty(),
                "tools_lock_count": lock_entries.len(),
                "tools": rows,
            })
        );
    } else {
        println!("Update check (config/tools.lock.toml vs local environment):");
        println!("  omp (live): {}", omp_live.as_deref().unwrap_or("missing"));
        for r in &rows {
            println!(
                "  {:<16} [{:<10}] lock={:<10} detected={}",
                r["id"].as_str().unwrap_or(""),
                r["status"].as_str().unwrap_or(""),
                r["lock_target_version"].as_str().unwrap_or(""),
                r["detected_version"].as_str().unwrap_or("none")
            );
        }
    }
    Ok(0)
}

pub fn cmd_tools(
    paths: &AgentOsPaths,
    action: &ToolsSubcommand,
    json_out: bool,
) -> anyhow::Result<u8> {
    let manifests = load_tool_manifests(&paths.repo_root)?;
    match action {
        ToolsSubcommand::List => {
            let dets: Vec<_> = manifests
                .iter()
                .map(|m| verify_tool(m, &paths.target_home))
                .collect();
            if json_out {
                println!("{}", serde_json::to_string_pretty(&dets)?);
            } else {
                for d in &dets {
                    println!(
                        "{:<16} [{:<11}] target={:<10} detected={}",
                        d.manifest.id,
                        d.status,
                        d.manifest.target_version,
                        d.detected_version.as_deref().unwrap_or("-")
                    );
                }
            }
            Ok(0)
        }
        ToolsSubcommand::Inspect { tool } => {
            let m = manifests
                .into_iter()
                .find(|m| m.id == *tool)
                .ok_or_else(|| AgentOsError::NotFound(format!("tool '{tool}'")))?;
            let det = verify_tool(&m, &paths.target_home);
            if json_out {
                println!("{}", serde_json::to_string_pretty(&det)?);
            } else {
                println!("{} ({})", det.manifest.name, det.manifest.id);
                println!("  Category   : {}", det.manifest.category);
                println!("  Status     : {}", det.status);
                println!("  Target     : {}", det.manifest.target_version);
                println!(
                    "  Detected   : {}",
                    det.detected_version.as_deref().unwrap_or("none")
                );
                println!(
                    "  Location   : {}",
                    det.location.as_deref().unwrap_or("none")
                );
                println!("  Repository : {}", det.manifest.repository);
                println!("  License    : {}", det.manifest.license);
                if let Some(n) = det.notes {
                    println!("  Notes      : {n}");
                }
            }
            Ok(0)
        }
    }
}

pub fn cmd_skills(
    paths: &AgentOsPaths,
    action: &SkillsSubcommand,
    json_out: bool,
) -> anyhow::Result<u8> {
    match action {
        SkillsSubcommand::List => {
            let skills = discover_repo_skills(&paths.repo_root)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&skills)?);
            } else {
                for s in &skills {
                    println!("{:<22} [{:<14}] {}", s.name, s.category, s.description);
                }
            }
            Ok(0)
        }
        SkillsSubcommand::Validate => {
            let report = validate_repo_skills(&paths.repo_root)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Validated {}/{} skills.",
                    report.valid_count, report.total_checked
                );
                for issue in &report.issues {
                    println!("  [ERROR] {}: {}", issue.path.display(), issue.message);
                }
            }
            Ok(if report.issues.is_empty() { 0 } else { 2 })
        }
        SkillsSubcommand::Sync(args) => cmd_sync(paths, args, true, json_out),
    }
}

pub fn cmd_agents(
    paths: &AgentOsPaths,
    action: &AgentsSubcommand,
    json_out: bool,
) -> anyhow::Result<u8> {
    match action {
        AgentsSubcommand::List => {
            let agents = list_agents(&paths.repo_root)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&agents)?);
            } else {
                for a in &agents {
                    println!(
                        "{:<12} {} (policies: {})",
                        a.slug,
                        a.title,
                        a.shared_policies.join(", ")
                    );
                }
            }
            Ok(0)
        }
    }
}

pub fn cmd_profiles(
    paths: &AgentOsPaths,
    action: &ProfilesSubcommand,
    json_out: bool,
) -> anyhow::Result<u8> {
    match action {
        ProfilesSubcommand::List => {
            let profiles = list_profiles(&paths.repo_root)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&profiles)?);
            } else {
                for p in &profiles {
                    println!("{:<16} [{:?}] {}", p.name, p.kind, p.description);
                }
            }
            Ok(0)
        }
    }
}

pub fn cmd_use(paths: &AgentOsPaths, args: &UseArgs, json_out: bool) -> anyhow::Result<u8> {
    let project_dir = match &args.path {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };

    let mut machine = args.machine.clone();
    let mut domain = args.domain.clone();
    let mut execution = args.execution.clone();

    if let Some(shorthand) = &args.profile {
        let found = find_profile(&paths.repo_root, shorthand, None)?;
        match found.kind {
            ProfileKind::Machine => machine = Some(found.name),
            ProfileKind::Domain => domain = Some(found.name),
            ProfileKind::Execution => execution = Some(found.name),
        }
    }

    if machine.is_none() && domain.is_none() && execution.is_none() {
        return Err(AgentOsError::Validation(
            "specify a profile name or --machine/--domain/--execution".into(),
        )
        .into());
    }

    let written = apply_project_profiles(
        &paths.repo_root,
        &project_dir,
        machine.as_deref(),
        domain.as_deref(),
        execution.as_deref(),
    )?;

    if json_out {
        println!(
            "{}",
            json!({
                "status": "ok",
                "project_toml": written,
                "machine": machine,
                "domain": domain,
                "execution": execution,
            })
        );
    } else {
        println!("Updated project profiles in {}", written.display());
    }
    Ok(0)
}

pub async fn cmd_providers(
    paths: &AgentOsPaths,
    action: &ProvidersSubcommand,
    json_out: bool,
) -> anyhow::Result<u8> {
    match action {
        ProvidersSubcommand::Status => {
            let providers = load_providers(&paths.repo_root)?;
            let omp_auth = omp::authorized_providers().await;
            let cmd_auth = commandcode::commandcode_authenticated()
                .await
                .unwrap_or(false);
            let codex_auth = codex::codex_authenticated().await.unwrap_or(false);

            let mut out = Vec::new();
            for p in &providers {
                let authorized = match p.id.as_str() {
                    "google-antigravity" => omp_auth.contains("google-antigravity"),
                    "openai-codex" => omp_auth.contains("openai-codex") || codex_auth,
                    "command-code" => cmd_auth,
                    _ => false,
                };
                out.push(json!({
                    "id": p.id,
                    "name": p.name,
                    "access_method": p.access_method,
                    "paid_overage": p.paid_overage,
                    "authorized": authorized,
                }));
            }

            if json_out {
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                for row in &out {
                    let st = if row["authorized"].as_bool() == Some(true) {
                        "AUTHORIZED"
                    } else {
                        "UNAUTHORIZED"
                    };
                    println!(
                        "{:<20} [{:<12}] {}",
                        row["id"].as_str().unwrap_or(""),
                        st,
                        row["name"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(0)
        }
    }
}

pub struct ProbedRoutingContext {
    pub rules: BTreeMap<String, agentos_core::routing::RoleRouteRule>,
    pub tiers: BTreeMap<String, agentos_core::routing::TierSpec>,
    pub budgets: BTreeMap<String, agentos_core::routing::BudgetSpec>,
    pub registry: Vec<agentos_core::routing::ModelRegistryEntry>,
    pub candidates: Vec<HarnessCandidate>,
}

/// Probes local CLI availability and non-paid authentication/model evidence without making
/// any paid API calls or inferring catalog-wide model access from a session login.
pub async fn probe_routing_context(paths: &AgentOsPaths) -> anyhow::Result<ProbedRoutingContext> {
    let repo_root = &paths.repo_root;
    let rules = load_routing_rules(repo_root)?;
    let tiers = load_model_tiers(repo_root)?;
    let budgets = load_budgets(repo_root)?;
    let providers = load_providers(repo_root)?;
    let mut registry = load_model_registry(repo_root)?;
    let local_auth = load_local_authorized_models(&paths.authorized_models_path())?;

    let omp_bin = omp::find_omp_binary().is_some();
    let omp_live_models = if omp_bin {
        omp::list_models(None).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let omp_auth = if omp_bin {
        !omp::authorized_providers().await.is_empty()
    } else {
        false
    };
    let cc_bin = commandcode::find_commandcode_binary().is_some();
    let cc_auth = if cc_bin {
        commandcode::commandcode_authenticated()
            .await
            .unwrap_or(false)
    } else {
        false
    };
    let codex_bin = codex::find_codex_binary().is_some();
    let codex_auth = if codex_bin {
        codex::codex_authenticated().await.unwrap_or(false)
    } else {
        false
    };

    // Enrich registry entries ONLY with discovery/availability from OMP; never promote
    // provider-level auth to model-level Authorized or Verified.
    for entry in &mut registry {
        if entry.harness == "omp"
            && omp_live_models.iter().any(|m| {
                m.selector == entry.id || (m.provider == entry.provider && m.id == entry.id)
            })
        {
            entry.known_availability = ModelAvailability::Available;
            if entry.auth_status == ModelAuthStatus::Advertised {
                entry.auth_status = ModelAuthStatus::Discovered;
            }
        }
    }

    // Apply explicit user-configured per-model authorizations/verifications from <agentos_home>/authorized-models.toml.
    apply_local_model_authorizations(&mut registry, &providers, &local_auth)?;

    let omp_usable: Vec<String> = registry
        .iter()
        .filter(|m| {
            m.harness == "omp"
                && matches!(
                    m.auth_status,
                    ModelAuthStatus::Authorized | ModelAuthStatus::Verified
                )
                && m.verification_evidence.is_some()
        })
        .map(|m| m.id.clone())
        .collect();
    let cc_paid_only = registry
        .iter()
        .filter(|m| m.harness == "commandcode")
        .all(|m| m.financial_restriction != FinancialRestriction::IncludedInSubscription)
        && registry.iter().any(|m| m.harness == "commandcode");

    let candidates = vec![
        HarnessCandidate {
            harness: "omp".into(),
            available: omp_bin,
            auth_status: if omp_auth {
                ModelAuthStatus::Authorized
            } else if omp_bin {
                ModelAuthStatus::Discovered
            } else {
                ModelAuthStatus::Unavailable
            },
            capabilities: vec![
                "rpc".into(),
                "streaming".into(),
                "sessions".into(),
                "json-stream".into(),
            ],
            paid_overage_required: false,
            usable_models: omp_usable,
        },
        HarnessCandidate {
            harness: "commandcode".into(),
            available: cc_bin,
            auth_status: if cc_auth {
                ModelAuthStatus::Authorized
            } else if cc_bin {
                ModelAuthStatus::Discovered
            } else {
                ModelAuthStatus::Unavailable
            },
            capabilities: vec![
                "headless-print".into(),
                "json-stream".into(),
                "max-turns".into(),
                "worktrees".into(),
            ],
            paid_overage_required: cc_paid_only,
            usable_models: Vec::new(),
        },
        HarnessCandidate {
            harness: "codex".into(),
            available: codex_bin,
            auth_status: if codex_auth {
                ModelAuthStatus::Authorized
            } else if codex_bin {
                ModelAuthStatus::Discovered
            } else {
                ModelAuthStatus::Unavailable
            },
            capabilities: vec![
                "exec-json".into(),
                "json-stream".into(),
                "review".into(),
                "worktrees".into(),
            ],
            paid_overage_required: false,
            usable_models: Vec::new(),
        },
    ];

    Ok(ProbedRoutingContext {
        rules,
        tiers,
        budgets,
        registry,
        candidates,
    })
}

pub async fn cmd_route(
    paths: &AgentOsPaths,
    args: &RouteArgs,
    json_out: bool,
) -> anyhow::Result<u8> {
    let ctx = probe_routing_context(paths).await?;
    let resolved_cfg = resolve_config(
        &paths.repo_root,
        Some(&paths.user_config_path()),
        None,
        None,
        Some(&args.profile),
        None,
        None,
    )?;

    let req = RouteRequest {
        role: args.role.clone(),
        execution_profile: args.profile.clone(),
        required_capabilities: args.capabilities.clone(),
        reasoning_override: args.reasoning.clone(),
        allow_paid_overage: resolved_cfg.effective.security.paid_overage,
    };

    let decision = resolve_route_with_models(
        &ctx.rules,
        &ctx.tiers,
        &ctx.budgets,
        &req,
        &ctx.candidates,
        &ctx.registry,
    )?;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&decision)?);
    } else {
        println!("Deterministic Route Decision:");
        println!("  Role       : {}", decision.role);
        println!("  Tier       : {}", decision.tier);
        println!("  Reasoning  : {}", decision.reasoning_level);
        println!(
            "  Selected   : {} ({}) [status={:?}]",
            decision.selected_harness, decision.auth_status, decision.resolution_status
        );
        println!(
            "  Model      : {}",
            decision.selected_model.as_deref().unwrap_or("unresolved")
        );
        if let Some(ref prov) = decision.selected_provider {
            println!("  Provider   : {prov}");
        }
        if let Some(fin) = decision.financial_restriction {
            println!("  Billing    : {fin:?}");
        }
        println!(
            "  Fallbacks  : {}",
            if decision.fallbacks.is_empty() {
                "none".into()
            } else {
                decision.fallbacks.join(", ")
            }
        );
        if !decision.rejected_candidates.is_empty() {
            println!("  Rejected   :");
            for r in &decision.rejected_candidates {
                println!("    - {}: {}", r.harness, r.reason);
            }
        }
    }
    Ok(0)
}

pub async fn cmd_models(action: &ModelsSubcommand, json_out: bool) -> anyhow::Result<u8> {
    match action {
        ModelsSubcommand::List {
            provider,
            authorized_only,
        } => {
            let mut models = omp::list_models(provider.as_deref()).await?;
            if *authorized_only {
                models.retain(|m| {
                    matches!(
                        m.access_state,
                        agentos_runtime::ModelAccessState::ProviderAuthenticated
                            | agentos_runtime::ModelAccessState::Authorized
                            | agentos_runtime::ModelAccessState::Verified
                    )
                });
            }
            if json_out {
                println!("{}", serde_json::to_string_pretty(&models)?);
            } else {
                for m in &models {
                    println!("{:<36} [{:?}] {}", m.selector, m.access_state, m.name);
                }
            }
            Ok(0)
        }
    }
}

pub fn cmd_init(args: &InitArgs, json_out: bool) -> anyhow::Result<u8> {
    let dir = match &args.path {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };
    let res = init_project(&dir, args.force_agents)?;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!("Initialized AgentOS in {}", dir.display());
        println!(
            "  Stacks       : {}",
            if res.detected.stacks.is_empty() {
                "unknown".into()
            } else {
                res.detected.stacks.join(", ")
            }
        );
        println!("  Domain hint  : {}", res.detected.suggested_domain);
        println!("  AGENTS.md    : {}", res.agents_md_action);
        for f in &res.created_files {
            println!("  Created      : {}", f.display());
        }
    }
    Ok(0)
}

pub fn cmd_context(paths: &AgentOsPaths, args: &ContextArgs, json_out: bool) -> anyhow::Result<u8> {
    let dir = match &args.path {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };
    let proj_toml = dir.join(".agentos").join("project.toml");
    let (machine, domain, execution) = read_project_profiles(&proj_toml);
    let resolved = resolve_config(
        &paths.repo_root,
        Some(&paths.user_config_path()),
        machine.as_deref(),
        domain.as_deref(),
        execution.as_deref(),
        proj_toml.is_file().then_some(proj_toml.as_path()),
        None,
    )?;

    if json_out {
        println!(
            "{}",
            json!({
                "project_dir": dir,
                "profiles": { "machine": machine, "domain": domain, "execution": execution },
                "effective": resolved.effective,
                "provenance": resolved.provenance,
            })
        );
    } else {
        println!("Project Context: {}", dir.display());
        println!(
            "Profiles: machine={}, domain={}, execution={}",
            machine.as_deref().unwrap_or("-"),
            domain.as_deref().unwrap_or("-"),
            execution
                .as_deref()
                .unwrap_or(&resolved.effective.general.default_profile)
        );
        println!("Effective Configuration (with provenance):");
        for (k, layer) in &resolved.provenance {
            println!("  {k:<40} <- {layer}");
        }
        if let Some(pref_layer) = resolved.provenance.get("runtime.preferred") {
            let _ = pref_layer == &ConfigLayer::InternalDefaults;
        }
    }
    Ok(0)
}

pub fn read_project_profiles(
    proj_toml: &PathBuf,
) -> (Option<String>, Option<String>, Option<String>) {
    if !proj_toml.is_file() {
        return (None, None, None);
    }
    let Ok(raw) = std::fs::read_to_string(proj_toml) else {
        return (None, None, None);
    };
    let Ok(val) = toml::from_str::<toml::Value>(&raw) else {
        return (None, None, None);
    };
    let tbl = val.get("profiles").and_then(|v| v.as_table());
    let m = tbl
        .and_then(|t| t.get("machine"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let d = tbl
        .and_then(|t| t.get("domain"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let e = tbl
        .and_then(|t| t.get("execution"))
        .and_then(|v| v.as_str())
        .map(String::from);
    (m, d, e)
}
