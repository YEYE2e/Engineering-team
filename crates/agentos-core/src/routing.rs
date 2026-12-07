use crate::error::{AgentOsError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelAuthStatus {
    Advertised,
    Discovered,
    Authorized,
    Verified,
    Unavailable,
    RateLimited,
}

impl std::fmt::Display for ModelAuthStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Advertised => "advertised",
            Self::Discovered => "discovered",
            Self::Authorized => "authorized",
            Self::Verified => "verified",
            Self::Unavailable => "unavailable",
            Self::RateLimited => "rate-limited",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderMetadata {
    pub id: String,
    pub name: String,
    pub access_method: String,
    #[serde(default)]
    pub role_preference: Vec<String>,
    #[serde(default)]
    pub paid_overage: bool,
    pub cli_probe: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleRouteRule {
    pub preferred_tier: String,
    pub preferred_harness: String,
    #[serde(default)]
    pub fallback_harnesses: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ProvidersFile {
    providers: BTreeMap<String, RawProvider>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawProvider {
    name: String,
    access_method: String,
    #[serde(default)]
    role_preference: Vec<String>,
    #[serde(default)]
    paid_overage: bool,
    cli_probe: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RoutingFile {
    roles: BTreeMap<String, RoleRouteRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierSpec {
    pub description: String,
    pub default_thinking: String,
    pub max_context_hint: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct ModelsFile {
    tiers: BTreeMap<String, TierSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetSpec {
    pub max_parallel_workers: u32,
    pub max_retries: u32,
    pub max_time_secs: u64,
    pub max_cost_usd: f64,
    pub paid_overage: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct BudgetsFile {
    budgets: BTreeMap<String, BudgetSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessCandidate {
    pub harness: String,
    pub available: bool,
    pub auth_status: ModelAuthStatus,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub paid_overage_required: bool,
    #[serde(default)]
    pub usable_models: Vec<String>,
}

impl HarnessCandidate {
    pub fn is_usable(&self) -> bool {
        self.available
            && matches!(
                self.auth_status,
                ModelAuthStatus::Authorized | ModelAuthStatus::Verified
            )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteRequest {
    pub role: String,
    pub execution_profile: String,
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    pub reasoning_override: Option<String>,
    pub allow_paid_overage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RejectedCandidate {
    pub harness: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteDecision {
    pub role: String,
    pub tier: String,
    pub reasoning_level: String,
    pub selected_harness: String,
    pub auth_status: ModelAuthStatus,
    pub budget: Option<BudgetSpec>,
    pub fallbacks: Vec<String>,
    pub rejected_candidates: Vec<RejectedCandidate>,
    pub rationale: String,
}

pub fn load_model_tiers(repo_root: &Path) -> Result<BTreeMap<String, TierSpec>> {
    let path = repo_root.join("config").join("models.toml");
    let raw = std::fs::read_to_string(&path)?;
    let parsed: ModelsFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.tiers)
}

pub fn load_budgets(repo_root: &Path) -> Result<BTreeMap<String, BudgetSpec>> {
    let path = repo_root.join("config").join("budgets.toml");
    let raw = std::fs::read_to_string(&path)?;
    let parsed: BudgetsFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.budgets)
}

pub fn load_providers(repo_root: &Path) -> Result<Vec<ProviderMetadata>> {
    let path = repo_root.join("config").join("providers.toml");
    let raw = std::fs::read_to_string(&path)?;
    let parsed: ProvidersFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed
        .providers
        .into_iter()
        .map(|(id, p)| ProviderMetadata {
            id,
            name: p.name,
            access_method: p.access_method,
            role_preference: p.role_preference,
            paid_overage: p.paid_overage,
            cli_probe: p.cli_probe,
        })
        .collect())
}

pub fn load_routing_rules(repo_root: &Path) -> Result<BTreeMap<String, RoleRouteRule>> {
    let path = repo_root.join("config").join("routing.toml");
    let raw = std::fs::read_to_string(&path)?;
    let parsed: RoutingFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.roles)
}

/// Deterministically selects a harness, tier, reasoning level, and budget for `req`
/// considering availability, authorization (`ModelAuthStatus`), capabilities, constraints,
/// budget (`paid_overage`), and fallbacks without invoking any LLM.
pub fn resolve_route_detailed(
    rules: &BTreeMap<String, RoleRouteRule>,
    tiers: &BTreeMap<String, TierSpec>,
    budgets: &BTreeMap<String, BudgetSpec>,
    req: &RouteRequest,
    candidates: &[HarnessCandidate],
) -> Result<RouteDecision> {
    let rule = rules
        .get(&req.role)
        .ok_or_else(|| AgentOsError::NotFound(format!("routing rule for role '{}'", req.role)))?;

    let budget = budgets.get(&req.execution_profile).cloned();
    let paid_overage_allowed =
        req.allow_paid_overage && budget.as_ref().is_none_or(|b| b.paid_overage);

    let tier = match (req.execution_profile.as_str(), req.role.as_str()) {
        ("economy", "worker") | ("economy", "explorer") => "fast".to_string(),
        ("economy", "planner") | ("economy", "reviewer") => "standard".to_string(),
        ("quality", "worker") => "advanced".to_string(),
        _ => rule.preferred_tier.clone(),
    };

    let reasoning_level = req
        .reasoning_override
        .clone()
        .or_else(|| tiers.get(&tier).map(|t| t.default_thinking.clone()))
        .unwrap_or_else(|| match tier.as_str() {
            "fast" => "low".into(),
            "advanced" => "high".into(),
            _ => "medium".into(),
        });

    let mut ordered_harnesses = Vec::with_capacity(1 + rule.fallback_harnesses.len());
    ordered_harnesses.push(rule.preferred_harness.clone());
    for fb in &rule.fallback_harnesses {
        if !ordered_harnesses.contains(fb) {
            ordered_harnesses.push(fb.clone());
        }
    }

    let mut eligible: Vec<&HarnessCandidate> = Vec::new();
    let mut rejected = Vec::new();

    for harness_name in &ordered_harnesses {
        let Some(cand) = candidates.iter().find(|c| c.harness == *harness_name) else {
            rejected.push(RejectedCandidate {
                harness: harness_name.clone(),
                reason: "not detected on this machine".into(),
            });
            continue;
        };

        if !cand.available {
            rejected.push(RejectedCandidate {
                harness: harness_name.clone(),
                reason: "harness binary/runtime unavailable".into(),
            });
            continue;
        }

        if !matches!(
            cand.auth_status,
            ModelAuthStatus::Authorized | ModelAuthStatus::Verified
        ) {
            rejected.push(RejectedCandidate {
                harness: harness_name.clone(),
                reason: format!("auth_status={} is not usable", cand.auth_status),
            });
            continue;
        }

        if cand.paid_overage_required && !paid_overage_allowed {
            rejected.push(RejectedCandidate {
                harness: harness_name.clone(),
                reason: "requires paid_overage=true (blocked by budget/security policy)".into(),
            });
            continue;
        }

        let missing_caps: Vec<&str> = req
            .required_capabilities
            .iter()
            .filter(|cap| !cand.capabilities.iter().any(|c| c == *cap))
            .map(String::as_str)
            .collect();
        if !missing_caps.is_empty() {
            rejected.push(RejectedCandidate {
                harness: harness_name.clone(),
                reason: format!("missing required capabilities: {}", missing_caps.join(", ")),
            });
            continue;
        }

        eligible.push(cand);
    }

    let Some(selected) = eligible.first().copied() else {
        let summary = rejected
            .iter()
            .map(|r| format!("{} ({})", r.harness, r.reason))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(AgentOsError::Unauthorized(format!(
            "no authorized/eligible harness for role '{}': {summary}",
            req.role
        )));
    };

    let fallbacks: Vec<String> = eligible.iter().skip(1).map(|c| c.harness.clone()).collect();

    Ok(RouteDecision {
        role: req.role.clone(),
        tier,
        reasoning_level: reasoning_level.clone(),
        selected_harness: selected.harness.clone(),
        auth_status: selected.auth_status,
        budget,
        fallbacks,
        rejected_candidates: rejected,
        rationale: format!(
            "role={}, execution={}, reasoning={} -> harness={} (auth={})",
            req.role,
            req.execution_profile,
            reasoning_level,
            selected.harness,
            selected.auth_status
        ),
    })
}

/// Shorthand deterministic route resolution for simple harness availability lists.
pub fn resolve_route(
    rules: &BTreeMap<String, RoleRouteRule>,
    role: &str,
    execution_profile: &str,
    available_harnesses: &[String],
) -> Result<RouteDecision> {
    let candidates: Vec<HarnessCandidate> = available_harnesses
        .iter()
        .map(|h| HarnessCandidate {
            harness: h.clone(),
            available: true,
            auth_status: ModelAuthStatus::Authorized,
            capabilities: Vec::new(),
            paid_overage_required: false,
            usable_models: Vec::new(),
        })
        .collect();
    let req = RouteRequest {
        role: role.to_string(),
        execution_profile: execution_profile.to_string(),
        required_capabilities: Vec::new(),
        reasoning_override: None,
        allow_paid_overage: false,
    };
    resolve_route_detailed(rules, &BTreeMap::new(), &BTreeMap::new(), &req, &candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rules() -> BTreeMap<String, RoleRouteRule> {
        let mut rules = BTreeMap::new();
        rules.insert(
            "worker".into(),
            RoleRouteRule {
                preferred_tier: "standard".into(),
                preferred_harness: "commandcode".into(),
                fallback_harnesses: vec!["omp".into(), "codex".into()],
            },
        );
        rules
    }

    #[test]
    fn deterministic_fallback_only_picks_available() {
        let rules = sample_rules();
        let available = vec!["omp".to_string()];
        let decision = resolve_route(&rules, "worker", "economy", &available).unwrap();
        assert_eq!(decision.selected_harness, "omp");
        assert_eq!(decision.tier, "fast");
        assert_eq!(decision.reasoning_level, "low");
    }

    #[test]
    fn rejects_unverified_discovered_rate_limited_and_missing_capabilities() {
        let rules = sample_rules();
        let mut tiers = BTreeMap::new();
        tiers.insert(
            "standard".into(),
            TierSpec {
                description: "std".into(),
                default_thinking: "medium".into(),
                max_context_hint: 256_000,
            },
        );
        let mut budgets = BTreeMap::new();
        budgets.insert(
            "balanced".into(),
            BudgetSpec {
                max_parallel_workers: 2,
                max_retries: 2,
                max_time_secs: 900,
                max_cost_usd: 0.0,
                paid_overage: false,
            },
        );

        let candidates = vec![
            HarnessCandidate {
                harness: "commandcode".into(),
                available: true,
                auth_status: ModelAuthStatus::RateLimited,
                capabilities: vec!["headless-print".into(), "json-stream".into()],
                paid_overage_required: false,
                usable_models: vec![],
            },
            HarnessCandidate {
                harness: "omp".into(),
                available: true,
                auth_status: ModelAuthStatus::Discovered,
                capabilities: vec!["rpc".into(), "json-stream".into()],
                paid_overage_required: false,
                usable_models: vec![],
            },
            HarnessCandidate {
                harness: "codex".into(),
                available: true,
                auth_status: ModelAuthStatus::Verified,
                capabilities: vec!["exec-json".into(), "json-stream".into()],
                paid_overage_required: false,
                usable_models: vec!["gpt-5.3-codex".into()],
            },
        ];

        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: None,
            allow_paid_overage: false,
        };

        let decision = resolve_route_detailed(&rules, &tiers, &budgets, &req, &candidates).unwrap();
        assert_eq!(decision.selected_harness, "codex");
        assert_eq!(decision.auth_status, ModelAuthStatus::Verified);
        assert_eq!(decision.reasoning_level, "medium");
        assert_eq!(decision.rejected_candidates.len(), 2);
        assert!(decision.budget.is_some());
    }

    #[test]
    fn blocks_paid_overage_candidates_when_disallowed() {
        let rules = sample_rules();
        let candidates = vec![HarnessCandidate {
            harness: "commandcode".into(),
            available: true,
            auth_status: ModelAuthStatus::Authorized,
            capabilities: vec![],
            paid_overage_required: true,
            usable_models: vec![],
        }];
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "economy".into(),
            required_capabilities: vec![],
            reasoning_override: None,
            allow_paid_overage: false,
        };
        let err = resolve_route_detailed(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
        )
        .unwrap_err();
        assert!(matches!(err, AgentOsError::Unauthorized(_)));
        assert!(err.to_string().contains("paid_overage"));
    }
}
