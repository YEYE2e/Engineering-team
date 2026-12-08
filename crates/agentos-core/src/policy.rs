use crate::config::ResolvedConfig;
use crate::error::{AgentOsError, Result};
use crate::routing::{load_budgets, load_model_tiers, load_routing_rules};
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
    EnforcedByRuntime,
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
}

/// Resolves and enforces `ExecutionPolicy` from `ResolvedConfig`, `budgets.toml`, `routing.toml`,
/// `models.toml`, and CLI overrides. CLI flags may tighten limits, never relax security/budget
/// guardrails without explicit authorization.
pub fn resolve_execution_policy(
    repo_root: &Path,
    resolved_cfg: &ResolvedConfig,
    cwd: &Path,
    overrides: &PolicyOverrides,
) -> Result<ExecutionPolicy> {
    let budgets = load_budgets(repo_root).unwrap_or_default();
    let tiers = load_model_tiers(repo_root).unwrap_or_default();
    let rules = load_routing_rules(repo_root).unwrap_or_default();

    let mut provenance = BTreeMap::new();
    let mut limitations = Vec::new();

    let profile = overrides
        .profile
        .clone()
        .unwrap_or_else(|| resolved_cfg.effective.general.default_profile.clone());
    provenance.insert(
        "profile".into(),
        if overrides.profile.is_some() {
            "cli-override".into()
        } else {
            resolved_cfg
                .provenance
                .get("general.default_profile")
                .map(|l| l.to_string())
                .unwrap_or_else(|| "internal-defaults".into())
        },
    );

    let runtime = overrides
        .runtime
        .clone()
        .unwrap_or_else(|| resolved_cfg.effective.runtime.preferred.clone());
    if !matches!(runtime.as_str(), "omp" | "commandcode" | "codex") {
        return Err(AgentOsError::Unsupported(format!(
            "runtime '{runtime}' is not supported for execution"
        )));
    }
    provenance.insert(
        "runtime".into(),
        if overrides.runtime.is_some() {
            "cli-override".into()
        } else {
            resolved_cfg
                .provenance
                .get("runtime.preferred")
                .map(|l| l.to_string())
                .unwrap_or_else(|| "internal-defaults".into())
        },
    );

    let model = overrides.model.clone();
    let provider = model
        .as_deref()
        .and_then(|m| m.split_once('/').map(|(p, _)| p.to_string()));
    provenance.insert(
        "model".into(),
        if model.is_some() {
            "cli-override".into()
        } else {
            "runtime-default".into()
        },
    );
    provenance.insert(
        "provider".into(),
        if provider.is_some() {
            "model-selector".into()
        } else {
            "runtime-default".into()
        },
    );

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
    let reasoning = overrides.reasoning.clone().unwrap_or(default_reasoning);
    provenance.insert(
        "reasoning".into(),
        if overrides.reasoning.is_some() {
            "cli-override".into()
        } else {
            format!("profile:{profile}")
        },
    );

    let budget_spec = budgets.get(&profile);
    let baseline_time = budget_spec.map(|b| b.max_time_secs).unwrap_or(900);
    let max_time_secs = match overrides.max_time_secs {
        Some(0) => {
            return Err(AgentOsError::Validation(
                "max_time_secs must be >= 1".into(),
            ));
        }
        Some(cli_time) if cli_time > baseline_time && !overrides.allow_policy_override => {
            return Err(AgentOsError::SecurityViolation(format!(
                "CLI timeout ({cli_time}s) exceeds profile '{profile}' budget limit ({baseline_time}s); pass --allow-policy-override to relax"
            )));
        }
        Some(cli_time) => {
            provenance.insert("max_time_secs".into(), "cli-override".into());
            cli_time
        }
        None => {
            provenance.insert("max_time_secs".into(), format!("budgets.toml:{profile}"));
            baseline_time
        }
    };

    let baseline_turns = budget_spec.and_then(|b| b.max_turns);
    let max_turns = match (overrides.max_turns, baseline_turns) {
        (Some(0), _) => {
            return Err(AgentOsError::Validation("max_turns must be >= 1".into()));
        }
        (Some(cli_turns), Some(base_turns))
            if cli_turns > base_turns && !overrides.allow_policy_override =>
        {
            return Err(AgentOsError::SecurityViolation(format!(
                "CLI max_turns ({cli_turns}) exceeds profile '{profile}' limit ({base_turns}); pass --allow-policy-override to relax"
            )));
        }
        (Some(cli_turns), _) => {
            provenance.insert("max_turns".into(), "cli-override".into());
            Some(cli_turns)
        }
        (None, Some(base_turns)) => {
            provenance.insert("max_turns".into(), format!("budgets.toml:{profile}"));
            Some(base_turns)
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

    let max_retries = budget_spec
        .map(|b| b.max_retries)
        .unwrap_or(resolved_cfg.effective.execution.max_retries);
    provenance.insert(
        "max_retries".into(),
        if budget_spec.is_some() {
            format!("budgets.toml:{profile}")
        } else {
            "resolved-config".into()
        },
    );

    // Paid overage is controlled by security guardrail + budget spec (never relaxed by CLI alone).
    let allow_paid_overage =
        resolved_cfg.effective.security.paid_overage && budget_spec.is_none_or(|b| b.paid_overage);
    provenance.insert(
        "budget.allow_paid_overage".into(),
        resolved_cfg
            .provenance
            .get("security.paid_overage")
            .map(|l| l.to_string())
            .unwrap_or_else(|| "internal-defaults".into()),
    );

    // Distinguish monetary cap vs subscription quota vs unknown quota.
    let (budget_mode, budget_src) = match overrides.max_cost_usd {
        Some(cost) if cost < 0.0 || cost.is_nan() => {
            return Err(AgentOsError::Validation(
                "max_cost_usd must be >= 0.0".into(),
            ));
        }
        Some(cost) => (
            BudgetMode::MonetaryCap { max_cost_usd: cost },
            "cli-override".to_string(),
        ),
        None => match budget_spec.and_then(|b| b.budget_mode.as_deref()) {
            Some("monetary_cap") => (
                BudgetMode::MonetaryCap {
                    max_cost_usd: budget_spec.map(|b| b.max_cost_usd).unwrap_or(0.0),
                },
                format!("budgets.toml:{profile}"),
            ),
            Some("estimated_only") => (
                BudgetMode::EstimatedOnly {
                    estimated_usd: budget_spec.map(|b| b.max_cost_usd),
                },
                format!("budgets.toml:{profile}"),
            ),
            Some("subscription_quota") => (
                BudgetMode::SubscriptionQuota,
                format!("budgets.toml:{profile}"),
            ),
            _ => (BudgetMode::UnknownQuota, "internal-defaults".into()),
        },
    };
    provenance.insert("budget.mode".into(), budget_src);

    let financial_guarantee = match &budget_mode {
        BudgetMode::MonetaryCap { max_cost_usd } => {
            if runtime == "omp" {
                FinancialGuarantee::EnforcedByRuntime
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

    let approval_mode = if overrides.read_only {
        ApprovalMode::ReadOnly
    } else if runtime == "commandcode" {
        ApprovalMode::AcceptEdits
    } else {
        ApprovalMode::WorkspaceWrite
    };
    provenance.insert(
        "permissions.approval_mode".into(),
        if overrides.read_only {
            "cli-override:read-only".into()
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

    let fallback_harnesses = rules
        .get("worker")
        .map(|r| {
            r.fallback_harnesses
                .iter()
                .filter(|h| *h != &runtime)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    provenance.insert("fallback".into(), "config/routing.toml:worker".into());
    provenance.insert(
        "write_restrictions".into(),
        if overrides.read_only {
            "cli-override:read-only".into()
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
            auto_merge: resolved_cfg.effective.security.auto_merge,
            auto_deploy: resolved_cfg.effective.security.auto_deploy,
        },
        fallback: FallbackPolicy {
            allow_fallback: false,
            fallback_harnesses,
        },
        write_restrictions: WriteRestrictions {
            allowed_cwd: cwd.to_path_buf(),
            read_only: overrides.read_only,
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
            root.join("profiles/execution/economy.toml"),
            include_str!("../../../profiles/execution/economy.toml"),
        )
        .unwrap();
        tmp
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
                max_time_secs: Some(120),
                max_turns: Some(4),
                read_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tight.max_time_secs, 120);
        assert_eq!(tight.permissions.approval_mode, ApprovalMode::ReadOnly);

        // Relaxing timeout fails with SecurityViolation
        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                max_time_secs: Some(9999),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::SecurityViolation(_)));
    }

    #[test]
    fn monetary_cap_rejected_on_unsupported_runtime() {
        let tmp = setup_policy_repo();
        let cfg = resolve_config(tmp.path(), None, None, None, None, None, None).unwrap();
        let err = resolve_execution_policy(
            tmp.path(),
            &cfg,
            tmp.path(),
            &PolicyOverrides {
                runtime: Some("codex".into()),
                max_cost_usd: Some(5.0),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::Unsupported(_)));
    }
}
