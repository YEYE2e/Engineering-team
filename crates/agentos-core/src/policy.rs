use crate::config::ResolvedConfig;
use crate::error::{AgentOsError, Result};
use crate::routing::{
    load_budgets, load_model_registry, load_model_tiers, load_providers, load_routing_rules,
    same_provider_model_id, validate_route_decision, FinancialRestriction, ModelAuthStatus,
    ModelAvailability, ModelRegistryEntry, RouteDecision, RouteResolutionStatus,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BudgetMode {
    MonetaryCap { max_cost_usd: f64 },
    SubscriptionQuota,
    EstimatedOnly { estimated_usd: Option<f64> },
    UnknownQuota,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FinancialGuarantee {
    ApproximateRuntimeCap { limitation: String },
    UnsupportedByRuntime { limitation: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    ReadOnly,
    WorkspaceWrite,
    AcceptEdits,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetPolicy {
    pub mode: BudgetMode,
    pub allow_paid_overage: bool,
    pub financial_guarantee: FinancialGuarantee,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionPolicy {
    pub approval_mode: ApprovalMode,
    #[serde(default)]
    pub harness_permission_mode: String,
    #[serde(default)]
    pub tool_restrictions: Option<Vec<String>>,
    #[serde(default)]
    pub os_sandbox_enforced: bool,
    pub auto_merge: bool,
    pub auto_deploy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FallbackPolicy {
    pub allow_fallback: bool,
    pub fallback_harnesses: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteRestrictions {
    pub allowed_cwd: PathBuf,
    pub read_only: bool,
    pub allow_outside_cwd: bool,
}

/// Effective execution policy enforced before any runtime process is spawned.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionPolicy {
    pub runtime: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning: String,
    pub profile: String,
    pub max_time_secs: u64,
    pub max_turns: Option<u32>,
    pub max_retries: u32,
    pub budget: BudgetPolicy,
    pub permissions: PermissionPolicy,
    pub fallback: FallbackPolicy,
    pub write_restrictions: WriteRestrictions,
    pub limitations: Vec<String>,
    pub provenance: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct PolicyOverrides {
    pub runtime: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub profile: Option<String>,
    pub max_time_secs: Option<u64>,
    pub max_turns: Option<u32>,
    pub max_cost_usd: Option<f64>,
    pub read_only: bool,
    pub allow_policy_override: bool,
    pub previous_policy: Option<ExecutionPolicy>,
    pub verified_models: Vec<ModelRegistryEntry>,
    pub route_decision: Option<RouteDecision>,
}

const AUTHORIZED_MODELS_HINT: &str = "To authorize a specific model without editing credentials or Rust code, add a [[authorized_models]] entry in <agentos_home>/authorized-models.toml with id, provider, harness, access_method, financial_restriction, status = \"authorized\", and evidence.";

/// Parses a duration string (`"60"`, `"60s"`, `"5m"`, `"1h"`) into positive seconds.
pub fn parse_duration_secs(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AgentOsError::Validation("duration cannot be empty".into()));
    }
    let (num_str, mult) = if let Some(s) = trimmed.strip_suffix('s') {
        (s, 1u64)
    } else if let Some(m) = trimmed.strip_suffix('m') {
        (m, 60u64)
    } else if let Some(h) = trimmed.strip_suffix('h') {
        (h, 3600u64)
    } else {
        (trimmed, 1u64)
    };
    let val: u64 = num_str.trim().parse().map_err(|_| {
        AgentOsError::Validation(format!(
            "invalid duration '{raw}': expected positive seconds or <N>s/<N>m/<N>h"
        ))
    })?;
    let secs = val
        .checked_mul(mult)
        .ok_or_else(|| AgentOsError::Validation(format!("duration overflow: '{raw}'")))?;
    if secs == 0 {
        return Err(AgentOsError::Validation(
            "duration must be >= 1 second".into(),
        ));
    }
    Ok(secs)
}

/// Resolves and enforces `ExecutionPolicy` from `ResolvedConfig`, `budgets.toml`, `routing.toml`,
/// `models.toml`, `providers.toml`, and CLI/session overrides.
/// Propagates configuration errors instead of falling back to defaults, validates runtime/provider/model,
/// and prevents relaxing security or budget guardrails without explicit authorization.
pub fn resolve_execution_policy(
    repo_root: &Path,
    resolved_cfg: &ResolvedConfig,
    cwd: &Path,
    overrides: &PolicyOverrides,
) -> Result<ExecutionPolicy> {
    let budgets = load_budgets(repo_root)?;
    let tiers = load_model_tiers(repo_root)?;
    let rules = load_routing_rules(repo_root)?;
    let providers = load_providers(repo_root)?;
    let catalog_models = load_model_registry(repo_root)?;

    let prev = overrides.previous_policy.as_ref();
    let mut provenance = BTreeMap::new();
    let mut limitations = Vec::new();

    let profile = overrides
        .profile
        .clone()
        .or_else(|| prev.map(|p| p.profile.clone()))
        .unwrap_or_else(|| resolved_cfg.effective.general.default_profile.clone());
    provenance.insert(
        "profile".into(),
        if overrides.profile.is_some() {
            "cli-override".into()
        } else if prev.is_some() {
            "session-restored".into()
        } else {
            resolved_cfg
                .provenance
                .get("general.default_profile")
                .map(|l| l.to_string())
                .unwrap_or_else(|| "internal-defaults".into())
        },
    );

    let runtime = if let Some(ref rt) = overrides.runtime {
        if let Some(p) = prev {
            if rt != &p.runtime {
                return Err(AgentOsError::Unsupported(format!(
                    "cannot change runtime from '{}' to '{}' during resume",
                    p.runtime, rt
                )));
            }
        }
        rt.clone()
    } else if let Some(p) = prev {
        p.runtime.clone()
    } else if let Some(ref decision) = overrides.route_decision {
        decision.selected_harness.clone()
    } else {
        resolved_cfg.effective.runtime.preferred.clone()
    };

    if !matches!(runtime.as_str(), "omp" | "commandcode" | "codex") {
        return Err(AgentOsError::Unsupported(format!(
            "runtime '{runtime}' is not supported for execution"
        )));
    }
    provenance.insert(
        "runtime".into(),
        if overrides.runtime.is_some() {
            "cli-override".into()
        } else if prev.is_some() {
            "session-restored".into()
        } else if overrides.route_decision.is_some() {
            "router".into()
        } else {
            resolved_cfg
                .provenance
                .get("runtime.preferred")
                .map(|l| l.to_string())
                .unwrap_or_else(|| "internal-defaults".into())
        },
    );

    let budget_spec = budgets.get(&profile).ok_or_else(|| {
        AgentOsError::Config(format!(
            "execution profile '{profile}' not found in config/budgets.toml"
        ))
    })?;

    // Paid overage is controlled by security guardrail + budget spec (never relaxed by CLI alone).
    let allow_paid_overage =
        resolved_cfg.effective.security.paid_overage && budget_spec.paid_overage;
    provenance.insert(
        "budget.allow_paid_overage".into(),
        resolved_cfg
            .provenance
            .get("security.paid_overage")
            .map(|l| l.to_string())
            .unwrap_or_else(|| "internal-defaults".into()),
    );

    // Merge catalog models with verified live-probe entries using full identity + tier
    // (never infer auth for unverified models).
    let mut effective_models = catalog_models;
    for vm in &overrides.verified_models {
        if let Some(existing) = effective_models.iter_mut().find(|m| {
            m.harness == vm.harness
                && m.provider == vm.provider
                && m.id == vm.id
                && m.access_method == vm.access_method
                && m.tier == vm.tier
        }) {
            *existing = vm.clone();
        } else {
            effective_models.push(vm.clone());
        }
    }

    let requested_model = overrides
        .model
        .clone()
        .or_else(|| prev.and_then(|p| p.model.clone()));

    let (model, provider, model_source, provider_source) = if let Some(ref model_id) =
        requested_model
    {
        let matching_entries: Vec<&ModelRegistryEntry> = effective_models
            .iter()
            .filter(|m| {
                m.harness == runtime && same_provider_model_id(&m.provider, &m.id, model_id)
            })
            .collect();

        if matching_entries.is_empty() {
            return Err(
                if let Some(other) = effective_models
                    .iter()
                    .find(|m| same_provider_model_id(&m.provider, &m.id, model_id))
                {
                    AgentOsError::Validation(format!(
                        "model '{model_id}' is registered for runtime '{}', not '{runtime}'",
                        other.harness
                    ))
                } else {
                    AgentOsError::Validation(format!(
                        "unknown model '{model_id}' for runtime '{runtime}'; declare it in config/models.toml"
                    ))
                },
            );
        }

        // Reject ambiguous selectors matching multiple distinct (provider, id, access_method) identities.
        let mut distinct_identities: Vec<(&str, &str, &str)> = Vec::new();
        for m in &matching_entries {
            let ident = (m.provider.as_str(), m.id.as_str(), m.access_method.as_str());
            if !distinct_identities.contains(&ident) {
                distinct_identities.push(ident);
            }
        }
        if distinct_identities.len() > 1 {
            let desc = distinct_identities
                .iter()
                .map(|(p, id, am)| format!("{p}:{id} ({am})"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(AgentOsError::Validation(format!(
                "ambiguous model selector '{model_id}' for runtime '{runtime}': matches {desc}"
            )));
        }

        let entry = matching_entries
            .iter()
            .copied()
            .find(|m| {
                matches!(
                    m.auth_status,
                    ModelAuthStatus::Authorized | ModelAuthStatus::Verified
                ) && m.verification_evidence.is_some()
                    && m.known_availability == ModelAvailability::Available
            })
            .unwrap_or(matching_entries[0]);

        if !providers.iter().any(|p| p.id == entry.provider) {
            return Err(AgentOsError::Config(format!(
                "provider '{}' for model '{}' is not declared in config/providers.toml",
                entry.provider, entry.id
            )));
        }

        match entry.financial_restriction {
            FinancialRestriction::PaidOverageRequired if !allow_paid_overage => {
                return Err(AgentOsError::Unauthorized(format!(
                    "model '{}' requires paid_overage=true (blocked by policy)",
                    entry.id
                )));
            }
            FinancialRestriction::UnknownBilling if !allow_paid_overage => {
                return Err(AgentOsError::Unauthorized(format!(
                    "model '{}' has unknown_billing (blocked when paid_overage=false)",
                    entry.id
                )));
            }
            _ => {}
        }

        if !matches!(
            entry.auth_status,
            ModelAuthStatus::Authorized | ModelAuthStatus::Verified
        ) || entry.verification_evidence.is_none()
            || entry.known_availability != ModelAvailability::Available
        {
            return Err(AgentOsError::Unauthorized(format!(
                "model '{}' on runtime '{runtime}' is not authorized/verified (auth_status={}, availability={:?}). {}",
                entry.id, entry.auth_status, entry.known_availability, AUTHORIZED_MODELS_HINT
            )));
        }

        if entry.auth_status == ModelAuthStatus::Authorized {
            provenance.insert(
                "model_authorization".into(),
                "local-config:authorized-models.toml".into(),
            );
            limitations.push(format!(
                "model '{}' is locally authorized via authorized-models.toml (not live-verified by execution); quota availability is not guaranteed",
                entry.id
            ));
        } else {
            provenance.insert("model_authorization".into(), "verified-evidence".into());
            limitations.push(format!(
                "model '{}' prior verification evidence does not permanently guarantee live quota availability at execution time",
                entry.id
            ));
        }

        let src = if overrides.model.is_some() {
            "cli-override:validated"
        } else {
            "session-restored:validated"
        };
        (
            Some(entry.id.clone()),
            Some(entry.provider.clone()),
            src.to_string(),
            "models.toml+providers.toml".to_string(),
        )
    } else if let Some(ref decision) = overrides.route_decision {
        if decision.selected_harness != runtime {
            return Err(AgentOsError::Validation(format!(
                "router selected harness '{}', which conflicts with requested runtime '{runtime}'",
                decision.selected_harness
            )));
        }
        if decision.resolution_status != RouteResolutionStatus::Resolved {
            return Err(AgentOsError::Unauthorized(format!(
                "router could not resolve an authorized/verified model for runtime '{runtime}': {}. {}",
                decision.rationale, AUTHORIZED_MODELS_HINT
            )));
        }
        // Re-validate full harness/provider/model/access_method/financial/auth coherence
        // against the effective catalog before constructing ExecutionPolicy.
        let validated_entry =
            validate_route_decision(decision, &providers, &effective_models, allow_paid_overage)?;

        let ev = validated_entry
            .verification_evidence
            .as_deref()
            .unwrap_or("");
        if validated_entry.auth_status == ModelAuthStatus::Authorized
            || ev.starts_with("local-config:")
        {
            provenance.insert(
                "model_authorization".into(),
                "local-config:authorized-models.toml".into(),
            );
            limitations.push(format!(
                "model '{}' is locally authorized via authorized-models.toml (not live-verified by execution); quota availability is not guaranteed",
                validated_entry.id
            ));
        } else {
            provenance.insert("model_authorization".into(), "verified-evidence".into());
            limitations.push(format!(
                "model '{}' prior verification evidence does not permanently guarantee live quota availability at execution time",
                validated_entry.id
            ));
        }
        (
            Some(validated_entry.id.clone()),
            Some(validated_entry.provider.clone()),
            "router".to_string(),
            "router".to_string(),
        )
    } else {
        return Err(AgentOsError::Unauthorized(format!(
            "no authorized/verified model or resolved route decision for runtime '{runtime}'; refusing silent runtime default. {AUTHORIZED_MODELS_HINT}"
        )));
    };

    provenance.insert("model".into(), model_source);
    provenance.insert("provider".into(), provider_source);

    let default_reasoning = match profile.as_str() {
        "economy" => tiers
            .get("fast")
            .map(|t| t.default_thinking.clone())
            .unwrap_or_else(|| "low".into()),
        "quality" => tiers
            .get("advanced")
            .map(|t| t.default_thinking.clone())
            .unwrap_or_else(|| "high".into()),
        _ => tiers
            .get("standard")
            .map(|t| t.default_thinking.clone())
            .unwrap_or_else(|| "medium".into()),
    };
    let routed_reasoning = overrides
        .route_decision
        .as_ref()
        .filter(|d| !d.reasoning_level.is_empty())
        .map(|d| d.reasoning_level.clone());
    let reasoning = overrides
        .reasoning
        .clone()
        .or_else(|| prev.map(|p| p.reasoning.clone()))
        .or_else(|| routed_reasoning.clone())
        .unwrap_or(default_reasoning);
    provenance.insert(
        "reasoning".into(),
        if overrides.reasoning.is_some() {
            "cli-override".into()
        } else if prev.is_some() {
            "session-restored".into()
        } else if routed_reasoning.is_some() {
            "router".into()
        } else {
            format!("profile:{profile}")
        },
    );

    let profile_time = budget_spec.max_time_secs;
    let prev_time = prev.map(|p| p.max_time_secs);
    let max_time_secs = match overrides.max_time_secs {
        Some(0) => {
            return Err(AgentOsError::Validation(
                "max_time_secs must be >= 1".into(),
            ));
        }
        Some(cli_time) if cli_time > profile_time && !overrides.allow_policy_override => {
            return Err(AgentOsError::SecurityViolation(format!(
                "CLI timeout ({cli_time}s) exceeds profile '{profile}' budget limit ({profile_time}s); pass --allow-policy-override to relax"
            )));
        }
        Some(cli_time)
            if prev_time.is_some_and(|pt| cli_time > pt) && !overrides.allow_policy_override =>
        {
            return Err(AgentOsError::SecurityViolation(format!(
                "CLI timeout ({cli_time}s) exceeds previous session limit ({}s); pass --allow-policy-override to relax",
                prev_time.unwrap_or(profile_time)
            )));
        }
        Some(cli_time) => {
            provenance.insert("max_time_secs".into(), "cli-override".into());
            cli_time
        }
        None => {
            if let Some(pt) = prev_time {
                provenance.insert("max_time_secs".into(), "session-restored".into());
                pt.min(profile_time)
            } else {
                provenance.insert("max_time_secs".into(), format!("budgets.toml:{profile}"));
                profile_time
            }
        }
    };

    let profile_turns = budget_spec.max_turns;
    let prev_turns = prev.and_then(|p| p.max_turns);
    let effective_turn_cap = match (profile_turns, prev_turns) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let max_turns = match (overrides.max_turns, effective_turn_cap) {
        (Some(0), _) => {
            return Err(AgentOsError::Validation("max_turns must be >= 1".into()));
        }
        (Some(cli_turns), Some(cap)) if cli_turns > cap && !overrides.allow_policy_override => {
            return Err(AgentOsError::SecurityViolation(format!(
                "CLI max_turns ({cli_turns}) exceeds limit ({cap}); pass --allow-policy-override to relax"
            )));
        }
        (Some(cli_turns), _) => {
            provenance.insert("max_turns".into(), "cli-override".into());
            Some(cli_turns)
        }
        (None, Some(_)) => {
            if let Some(pt) = prev_turns {
                provenance.insert("max_turns".into(), "session-restored".into());
                Some(profile_turns.map_or(pt, |bt| pt.min(bt)))
            } else {
                provenance.insert("max_turns".into(), format!("budgets.toml:{profile}"));
                profile_turns
            }
        }
        (None, None) => {
            provenance.insert("max_turns".into(), "unbounded".into());
            None
        }
    };

    if max_turns.is_some() && runtime != "commandcode" {
        limitations.push(format!(
            "runtime '{runtime}' does not enforce --max-turns natively; bounded by max_time_secs={max_time_secs}s"
        ));
    }

    let max_retries = budget_spec.max_retries;
    provenance.insert("max_retries".into(), format!("budgets.toml:{profile}"));

    let prev_cost_cap = prev.and_then(|p| match p.budget.mode {
        BudgetMode::MonetaryCap { max_cost_usd } => Some(max_cost_usd),
        _ => None,
    });

    // Distinguish monetary cap vs subscription quota vs unknown quota, comparing against superior policies.
    let (budget_mode, budget_src) = match overrides.max_cost_usd {
        Some(cost) if cost < 0.0 || !cost.is_finite() => {
            return Err(AgentOsError::Validation(
                "max_cost_usd must be finite and >= 0.0".into(),
            ));
        }
        Some(cost) => {
            if budget_spec.budget_mode.as_deref() == Some("monetary_cap")
                && cost > budget_spec.max_cost_usd
                && !overrides.allow_policy_override
            {
                return Err(AgentOsError::SecurityViolation(format!(
                    "CLI max_cost_usd ({cost}) exceeds profile '{profile}' monetary cap ({}); pass --allow-policy-override to relax",
                    budget_spec.max_cost_usd
                )));
            }
            if let Some(prev_cap) = prev_cost_cap {
                if cost > prev_cap && !overrides.allow_policy_override {
                    return Err(AgentOsError::SecurityViolation(format!(
                        "CLI max_cost_usd ({cost}) exceeds previous session monetary cap ({prev_cap}); pass --allow-policy-override to relax"
                    )));
                }
            }
            (
                BudgetMode::MonetaryCap { max_cost_usd: cost },
                "cli-override".to_string(),
            )
        }
        None => {
            if let Some(prev_cap) = prev_cost_cap {
                let effective = if budget_spec.budget_mode.as_deref() == Some("monetary_cap") {
                    prev_cap.min(budget_spec.max_cost_usd)
                } else {
                    prev_cap
                };
                (
                    BudgetMode::MonetaryCap {
                        max_cost_usd: effective,
                    },
                    "session-restored".to_string(),
                )
            } else {
                match budget_spec.budget_mode.as_deref() {
                    Some("monetary_cap") => (
                        BudgetMode::MonetaryCap {
                            max_cost_usd: budget_spec.max_cost_usd,
                        },
                        format!("budgets.toml:{profile}"),
                    ),
                    Some("estimated_only") => (
                        BudgetMode::EstimatedOnly {
                            estimated_usd: Some(budget_spec.max_cost_usd),
                        },
                        format!("budgets.toml:{profile}"),
                    ),
                    Some("subscription_quota") => (
                        BudgetMode::SubscriptionQuota,
                        format!("budgets.toml:{profile}"),
                    ),
                    _ => (BudgetMode::UnknownQuota, "internal-defaults".into()),
                }
            }
        }
    };
    provenance.insert("budget.mode".into(), budget_src);

    let financial_guarantee = match &budget_mode {
        BudgetMode::MonetaryCap { max_cost_usd } => {
            if runtime == "omp" {
                let note = "OMP --max-cost is an approximate runtime cap: in-flight requests may finish past the threshold".to_string();
                limitations.push(note.clone());
                FinancialGuarantee::ApproximateRuntimeCap { limitation: note }
            } else {
                let limitation = format!(
                    "runtime '{runtime}' does not support monetary cost caps (requested max_cost_usd={max_cost_usd})"
                );
                return Err(AgentOsError::Unsupported(limitation));
            }
        }
        BudgetMode::SubscriptionQuota => {
            limitations.push(
                "subscription quota remaining is not inspectable via CLI; paid overage is disabled"
                    .into(),
            );
            FinancialGuarantee::UnsupportedByRuntime {
                limitation: "subscription quota tracked externally by provider".into(),
            }
        }
        BudgetMode::EstimatedOnly { .. } | BudgetMode::UnknownQuota => {
            limitations.push("exact monetary cost is not guaranteed by runtime".into());
            FinancialGuarantee::UnsupportedByRuntime {
                limitation: "quota/cost unknown or estimated only".into(),
            }
        }
    };

    let effective_read_only =
        overrides.read_only || prev.is_some_and(|p| p.write_restrictions.read_only);

    let (approval_mode, harness_permission_mode, tool_restrictions, os_sandbox_enforced) =
        if effective_read_only {
            match runtime.as_str() {
                "omp" => {
                    limitations.push(
                        "OMP read-only mode enforces tool allowlist (--no-tools --tools read,grep,glob --no-pty) and approvalMode=always-ask, not an OS-level filesystem sandbox"
                            .into(),
                    );
                    (
                        ApprovalMode::ReadOnly,
                        "always-ask".to_string(),
                        Some(vec!["read".into(), "grep".into(), "glob".into()]),
                        false,
                    )
                }
                "commandcode" => {
                    limitations.push(
                        "Command Code read-only mode uses --permission-mode plan (harness permission mode, not an OS-level filesystem sandbox)"
                            .into(),
                    );
                    (ApprovalMode::ReadOnly, "plan".to_string(), None, false)
                }
                _ => (ApprovalMode::ReadOnly, "read-only".to_string(), None, true),
            }
        } else {
            match runtime.as_str() {
                "omp" => (
                    ApprovalMode::WorkspaceWrite,
                    "write".to_string(),
                    None,
                    false,
                ),
                "commandcode" => (
                    ApprovalMode::AcceptEdits,
                    "accept-edits".to_string(),
                    None,
                    false,
                ),
                _ => (
                    ApprovalMode::WorkspaceWrite,
                    "workspace-write".to_string(),
                    None,
                    true,
                ),
            }
        };

    provenance.insert(
        "permissions.approval_mode".into(),
        if effective_read_only {
            if overrides.read_only {
                "cli-override:read-only".into()
            } else {
                "session-restored:read-only".into()
            }
        } else {
            format!("runtime:{runtime}")
        },
    );
    provenance.insert(
        "permissions.auto_merge".into(),
        resolved_cfg
            .provenance
            .get("security.auto_merge")
            .map(|l| l.to_string())
            .unwrap_or_else(|| "internal-defaults".into()),
    );
    provenance.insert(
        "permissions.auto_deploy".into(),
        resolved_cfg
            .provenance
            .get("security.auto_deploy")
            .map(|l| l.to_string())
            .unwrap_or_else(|| "internal-defaults".into()),
    );

    let (fallback_harnesses, fallback_src) = if let Some(ref decision) = overrides.route_decision {
        (
            decision
                .fallbacks
                .iter()
                .filter(|h| *h != &runtime)
                .cloned()
                .collect(),
            format!("router:{}", decision.role),
        )
    } else {
        (
            rules
                .get("worker")
                .map(|r| {
                    r.fallback_harnesses
                        .iter()
                        .filter(|h| *h != &runtime)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            "config/routing.toml:worker".into(),
        )
    };
    provenance.insert("fallback".into(), fallback_src);
    provenance.insert(
        "write_restrictions".into(),
        if effective_read_only {
            "read-only".into()
        } else {
            "workspace-scoped".into()
        },
    );

    Ok(ExecutionPolicy {
        runtime,
        provider,
        model,
        reasoning,
        profile,
        max_time_secs,
        max_turns,
        max_retries,
        budget: BudgetPolicy {
            mode: budget_mode,
            allow_paid_overage,
            financial_guarantee,
        },
        permissions: PermissionPolicy {
            approval_mode,
            harness_permission_mode,
            tool_restrictions,
            os_sandbox_enforced,
            auto_merge: resolved_cfg.effective.security.auto_merge,
            auto_deploy: resolved_cfg.effective.security.auto_deploy,
        },
        fallback: FallbackPolicy {
            allow_fallback: false,
            fallback_harnesses,
        },
        write_restrictions: WriteRestrictions {
            allowed_cwd: cwd.to_path_buf(),
            read_only: effective_read_only,
            allow_outside_cwd: false,
        },
        limitations,
        provenance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::resolve_config;
    use tempfile::TempDir;

    fn setup_policy_repo() -> TempDir {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join("profiles/execution")).unwrap();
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
            root.join("config/models.toml"),
            include_str!("../../../config/models.toml"),
        )
        .unwrap();
        std::fs::write(
            root.join("config/routing.toml"),
            include_str!("../../../config/routing.toml"),
        )
        .unwrap();
        std::fs::write(
            root.join("config/providers.toml"),
            include_str!("../../../config/providers.toml"),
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
        tmp
    }

    fn verified_omp_model() -> ModelRegistryEntry {
        ModelRegistryEntry {
            id: "openai-codex/gpt-5.3-codex".into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "subscription_oauth".into(),
            capabilities: vec!["rpc".into(), "json-stream".into()],
            tier: "standard".into(),
            tiers: vec![],
            auth_status: ModelAuthStatus::Verified,
            verification_evidence: Some("test-evidence".into()),
            known_availability: ModelAvailability::Available,
            supported_reasoning_levels: vec!["low".into(), "medium".into(), "high".into()],
            financial_restriction: FinancialRestriction::IncludedInSubscription,
        }
    }

    fn verified_codex_model() -> ModelRegistryEntry {
        ModelRegistryEntry {
            id: "gpt-5.3-codex".into(),
            provider: "openai-codex".into(),
            harness: "codex".into(),
            access_method: "subscription_oauth".into(),
            capabilities: vec!["exec-json".into(), "json-stream".into()],
            tier: "advanced".into(),
            tiers: vec![],
            auth_status: ModelAuthStatus::Verified,
            verification_evidence: Some("test-evidence".into()),
            known_availability: ModelAvailability::Available,
            supported_reasoning_levels: vec!["low".into(), "medium".into(), "high".into()],
            financial_restriction: FinancialRestriction::IncludedInSubscription,
        }
    }

    #[test]
    fn subscription_quota_does_not_become_zero_dollar_cap_and_tracks_provenance() {
        let tmp = setup_policy_repo();
        let cfg =
            resolve_config(tmp.path(), None, None, None, Some("economy"), None, None).unwrap();
        let policy = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(policy.budget.mode, BudgetMode::SubscriptionQuota);
        assert!(!policy.budget.allow_paid_overage);
        assert_eq!(policy.max_time_secs, 300);
        assert_eq!(policy.max_turns, Some(8));
        assert!(policy.provenance.contains_key("max_time_secs"));
        assert!(policy.provenance.contains_key("budget.mode"));
    }

    #[test]
    fn cli_cannot_relax_budget_limits_without_explicit_override() {
        let tmp = setup_policy_repo();
        let cfg =
            resolve_config(tmp.path(), None, None, None, Some("economy"), None, None).unwrap();

        // Tightening succeeds
        let tight = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                max_time_secs: Some(120),
                max_turns: Some(4),
                read_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tight.max_time_secs, 120);
        assert_eq!(tight.permissions.approval_mode, ApprovalMode::ReadOnly);
        assert_eq!(
            tight.permissions.tool_restrictions,
            Some(vec!["read".into(), "grep".into(), "glob".into()])
        );
        assert!(!tight.permissions.os_sandbox_enforced);

        // Relaxing timeout fails with SecurityViolation
        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                max_time_secs: Some(9999),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::SecurityViolation(_)));
    }

    #[test]
    fn monetary_cap_rejected_on_unsupported_runtime_and_approximate_on_omp() {
        let tmp = setup_policy_repo();
        let cfg = resolve_config(tmp.path(), None, None, None, None, None, None).unwrap();
        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("codex".into()),
                model: Some("gpt-5.3-codex".into()),
                verified_models: vec![verified_codex_model()],
                max_cost_usd: Some(5.0),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::Unsupported(_)));

        let omp_pol = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                max_cost_usd: Some(2.5),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(
            omp_pol.budget.financial_guarantee,
            FinancialGuarantee::ApproximateRuntimeCap { .. }
        ));
    }

    #[test]
    fn corrupt_budget_config_is_propagated_not_silently_defaulted() {
        let tmp = setup_policy_repo();
        std::fs::write(tmp.path().join("config/budgets.toml"), "not valid = [toml").unwrap();
        let cfg = resolve_config(tmp.path(), None, None, None, None, None, None).unwrap();
        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::Config(_)));
    }

    #[test]
    fn rejects_unknown_unverified_and_missing_route_models() {
        let tmp = setup_policy_repo();
        let cfg = resolve_config(tmp.path(), None, None, None, None, None, None).unwrap();

        // Unknown model rejected
        let err_unknown = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("nonexistent/model-x".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err_unknown, AgentOsError::Validation(_)));

        // Advertised/unverified catalog model rejected for execution
        let err_unverified = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err_unverified, AgentOsError::Unauthorized(_)));

        // Missing model without resolved route rejected (no silent runtime default)
        let err_no_route = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err_no_route, AgentOsError::Unauthorized(_)));
    }

    #[test]
    fn resume_restores_limits_allows_tightening_and_blocks_loosening() {
        let tmp = setup_policy_repo();
        let cfg =
            resolve_config(tmp.path(), None, None, None, Some("balanced"), None, None).unwrap();
        let initial = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                max_time_secs: Some(300),
                max_turns: Some(6),
                max_cost_usd: Some(2.0),
                read_only: true,
                ..Default::default()
            },
        )
        .unwrap();

        // Resuming without flags restores all limits including read_only, max_time_secs, max_turns, max_cost_usd
        let restored = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                previous_policy: Some(initial.clone()),
                verified_models: vec![verified_omp_model()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(restored.max_time_secs, 300);
        assert_eq!(restored.max_turns, Some(6));
        assert_eq!(
            restored.budget.mode,
            BudgetMode::MonetaryCap { max_cost_usd: 2.0 }
        );
        assert!(restored.write_restrictions.read_only);

        // Loosening max_cost_usd or max_time_secs is blocked
        let err_cost = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                previous_policy: Some(initial.clone()),
                verified_models: vec![verified_omp_model()],
                max_cost_usd: Some(5.0),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err_cost, AgentOsError::SecurityViolation(_)));

        // Tightening succeeds
        let tightened = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                previous_policy: Some(initial),
                verified_models: vec![verified_omp_model()],
                max_time_secs: Some(120),
                max_cost_usd: Some(1.0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tightened.max_time_secs, 120);
        assert_eq!(
            tightened.budget.mode,
            BudgetMode::MonetaryCap { max_cost_usd: 1.0 }
        );
    }

    #[test]
    fn parse_duration_secs_handles_units_and_rejects_invalid() {
        assert_eq!(parse_duration_secs("60").unwrap(), 60);
        assert_eq!(parse_duration_secs("45s").unwrap(), 45);
        assert_eq!(parse_duration_secs("5m").unwrap(), 300);
        assert_eq!(parse_duration_secs("1h").unwrap(), 3600);
        assert!(parse_duration_secs("0").is_err());
        assert!(parse_duration_secs("abc").is_err());
    }

    #[test]
    fn unauthorized_error_explains_authorized_models_toml_and_distinguishes_verified() {
        let tmp = setup_policy_repo();
        let cfg = resolve_config(tmp.path(), None, None, None, None, None, None).unwrap();

        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::Unauthorized(_)));
        assert!(err.to_string().contains("authorized-models.toml"));

        let mut local_auth = verified_omp_model();
        local_auth.auth_status = ModelAuthStatus::Authorized;
        local_auth.verification_evidence = Some("local-config: user plan".into());

        let pol_auth = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![local_auth],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            pol_auth
                .provenance
                .get("model_authorization")
                .map(String::as_str),
            Some("local-config:authorized-models.toml")
        );
        assert!(pol_auth
            .limitations
            .iter()
            .any(|l| l.contains("not live-verified by execution")));

        let pol_ver = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("omp".into()),
                model: Some("openai-codex/gpt-5.3-codex".into()),
                verified_models: vec![verified_omp_model()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            pol_ver
                .provenance
                .get("model_authorization")
                .map(String::as_str),
            Some("verified-evidence")
        );
        assert!(pol_ver
            .limitations
            .iter()
            .any(|l| l.contains("does not permanently guarantee live quota")));
    }

    #[test]
    fn rejects_inconsistent_route_decision_harness_model_mismatch() {
        let tmp = setup_policy_repo();
        let cfg =
            resolve_config(tmp.path(), None, None, None, Some("balanced"), None, None).unwrap();

        let bad_decision = RouteDecision {
            role: "worker".into(),
            tier: "standard".into(),
            reasoning_level: "medium".into(),
            selected_harness: "commandcode".into(),
            auth_status: ModelAuthStatus::Verified,
            resolution_status: RouteResolutionStatus::Resolved,
            selected_model: Some("openai-codex/gpt-5.3-codex".into()),
            selected_provider: Some("openai-codex".into()),
            selected_access_method: Some("subscription_oauth".into()),
            selected_capabilities: vec!["rpc".into()],
            verification_evidence: Some("test-evidence".into()),
            financial_restriction: Some(FinancialRestriction::IncludedInSubscription),
            budget: None,
            fallbacks: vec!["omp".into()],
            rejected_candidates: vec![],
            rejected_models: vec![],
            rationale: "tampered".into(),
        };

        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                verified_models: vec![verified_omp_model()],
                route_decision: Some(bad_decision),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::Validation(_)));
        assert!(err.to_string().contains("inconsistent RouteDecision"));
    }

    #[test]
    fn route_decision_and_execution_policy_stay_consistent_on_reasoning_and_fallbacks() {
        let tmp = setup_policy_repo();
        let cfg =
            resolve_config(tmp.path(), None, None, None, Some("balanced"), None, None).unwrap();
        let omp_fast = ModelRegistryEntry {
            id: "openai-codex/gpt-6.1-terra".into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "subscription_oauth".into(),
            capabilities: vec!["rpc".into(), "json-stream".into()],
            tier: "fast".into(),
            tiers: vec!["fast".into(), "standard".into()],
            auth_status: ModelAuthStatus::Authorized,
            verification_evidence: Some("local-config: test".into()),
            known_availability: ModelAvailability::Available,
            supported_reasoning_levels: vec!["low".into(), "medium".into()],
            financial_restriction: FinancialRestriction::IncludedInSubscription,
        };
        let decision = RouteDecision {
            role: "explorer".into(),
            tier: "fast".into(),
            reasoning_level: "low".into(),
            selected_harness: "omp".into(),
            auth_status: ModelAuthStatus::Authorized,
            resolution_status: RouteResolutionStatus::Resolved,
            selected_model: Some("openai-codex/gpt-6.1-terra".into()),
            selected_provider: Some("openai-codex".into()),
            selected_access_method: Some("subscription_oauth".into()),
            selected_capabilities: vec!["rpc".into(), "json-stream".into()],
            verification_evidence: Some("local-config: test".into()),
            financial_restriction: Some(FinancialRestriction::IncludedInSubscription),
            budget: None,
            fallbacks: vec!["commandcode".into()],
            rejected_candidates: vec![],
            rejected_models: vec![],
            rationale: "explorer -> omp".into(),
        };
        let policy = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                profile: Some("balanced".into()),
                verified_models: vec![omp_fast],
                route_decision: Some(decision),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(policy.runtime, "omp");
        assert_eq!(policy.model.as_deref(), Some("openai-codex/gpt-6.1-terra"));
        assert_eq!(policy.provider.as_deref(), Some("openai-codex"));
        assert_eq!(policy.reasoning, "low");
        assert_eq!(
            policy.fallback.fallback_harnesses,
            vec!["commandcode".to_string()]
        );
        assert_eq!(
            policy.provenance.get("reasoning").map(String::as_str),
            Some("router")
        );
        assert_eq!(
            policy.provenance.get("fallback").map(String::as_str),
            Some("router:explorer")
        );
    }
}
