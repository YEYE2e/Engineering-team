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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelAvailability {
    Available,
    Unknown,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinancialRestriction {
    IncludedInSubscription,
    PaidOverageRequired,
    UnknownBilling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteResolutionStatus {
    Resolved,
    Unresolved,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRegistryEntry {
    pub id: String,
    pub provider: String,
    pub harness: String,
    pub access_method: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub tier: String,
    #[serde(default)]
    pub tiers: Vec<String>,
    pub auth_status: ModelAuthStatus,
    #[serde(default)]
    pub verification_evidence: Option<String>,
    pub known_availability: ModelAvailability,
    #[serde(default)]
    pub supported_reasoning_levels: Vec<String>,
    pub financial_restriction: FinancialRestriction,
}

impl ModelRegistryEntry {
    /// Returns true if this catalog entry classifies the model under `requested_tier`.
    pub fn supports_tier(&self, requested_tier: &str) -> bool {
        self.tier == requested_tier || self.tiers.iter().any(|t| t == requested_tier)
    }

    /// Canonical provider-stripped model identifier (distinct from runtime selector `self.id`).
    pub fn canonical_id(&self) -> &str {
        canonical_model_id(&self.provider, &self.id)
    }
}

/// Strips a leading `<provider>/` prefix when present to obtain the canonical model ID
/// within that provider namespace. Never crosses provider boundaries.
pub fn canonical_model_id<'a>(provider: &str, selector: &'a str) -> &'a str {
    let prefix = format!("{provider}/");
    selector.strip_prefix(&prefix).unwrap_or(selector)
}

/// Checks whether a catalog entry selector matches a requested/authorized model selector
/// strictly within the same provider namespace.
pub fn same_provider_model_id(provider: &str, entry_id: &str, query_id: &str) -> bool {
    entry_id == query_id
        || format!("{provider}/{entry_id}") == query_id
        || format!("{provider}/{query_id}") == entry_id
        || canonical_model_id(provider, entry_id) == canonical_model_id(provider, query_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RejectedModel {
    pub model_id: String,
    pub harness: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAuthorizedModel {
    pub id: String,
    pub provider: String,
    pub harness: String,
    pub access_method: String,
    pub financial_restriction: FinancialRestriction,
    pub status: ModelAuthStatus,
    pub evidence: String,
    #[serde(default)]
    pub verified_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct AuthorizedModelsFile {
    #[serde(default)]
    authorized_models: Vec<LocalAuthorizedModel>,
}

#[derive(Debug, Clone, Deserialize)]
struct ModelsFile {
    tiers: BTreeMap<String, TierSpec>,
    #[serde(default)]
    models: Vec<ModelRegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetSpec {
    #[serde(default)]
    pub budget_mode: Option<String>,
    pub max_parallel_workers: u32,
    pub max_retries: u32,
    pub max_time_secs: u64,
    #[serde(default)]
    pub max_turns: Option<u32>,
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
    pub resolution_status: RouteResolutionStatus,
    pub selected_model: Option<String>,
    pub selected_provider: Option<String>,
    #[serde(default)]
    pub selected_access_method: Option<String>,
    #[serde(default)]
    pub selected_capabilities: Vec<String>,
    pub verification_evidence: Option<String>,
    pub financial_restriction: Option<FinancialRestriction>,
    pub budget: Option<BudgetSpec>,
    pub fallbacks: Vec<String>,
    pub rejected_candidates: Vec<RejectedCandidate>,
    #[serde(default)]
    pub rejected_models: Vec<RejectedModel>,
    pub rationale: String,
}

pub fn load_model_tiers(repo_root: &Path) -> Result<BTreeMap<String, TierSpec>> {
    let path = repo_root.join("config").join("models.toml");
    let raw = std::fs::read_to_string(&path)?;
    let parsed: ModelsFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.tiers)
}

pub fn load_model_registry(repo_root: &Path) -> Result<Vec<ModelRegistryEntry>> {
    let path = repo_root.join("config").join("models.toml");
    let raw = std::fs::read_to_string(&path)?;
    let parsed: ModelsFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.models)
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

/// Loads user-configured per-model authorizations from `<agentos_home>/authorized-models.toml`.
/// Returns an empty list if the file does not exist; propagates parse/validation errors.
pub fn load_local_authorized_models(path: &Path) -> Result<Vec<LocalAuthorizedModel>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(path)?;
    let parsed: AuthorizedModelsFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.authorized_models)
}

/// Applies explicit per-model authorizations/verifications from `authorized-models.toml`
/// onto the catalog `registry`, validating exact identity `(harness, provider, model_id, access_method)`,
/// contradictory duplicates, and evidence. Tier is classification metadata, so all catalog entries
/// sharing the same authorization identity are updated together.
/// Distinguishes `Authorized` (explicit local user config) from `Verified` (execution-verified).
pub fn apply_local_model_authorizations(
    registry: &mut [ModelRegistryEntry],
    providers: &[ProviderMetadata],
    local: &[LocalAuthorizedModel],
) -> Result<()> {
    // First pass: validate each local authorization and detect contradictory duplicates.
    type AuthIdentityKey = (String, String, String, String);
    type AuthSummary = (ModelAuthStatus, FinancialRestriction, String);
    let mut seen: BTreeMap<AuthIdentityKey, AuthSummary> = BTreeMap::new();

    for item in local {
        if item.id.trim().is_empty() {
            return Err(AgentOsError::Validation(
                "authorized-models.toml entry has empty model id".into(),
            ));
        }
        let prov = providers
            .iter()
            .find(|p| p.id == item.provider)
            .ok_or_else(|| {
                AgentOsError::Config(format!(
                    "authorized-models.toml references unknown provider '{}' for model '{}'",
                    item.provider, item.id
                ))
            })?;
        if prov.access_method != item.access_method {
            return Err(AgentOsError::Validation(format!(
                "authorized-models.toml access_method '{}' for model '{}' does not match provider '{}' access_method '{}'",
                item.access_method, item.id, item.provider, prov.access_method
            )));
        }
        if !matches!(
            item.status,
            ModelAuthStatus::Authorized
                | ModelAuthStatus::Verified
                | ModelAuthStatus::RateLimited
                | ModelAuthStatus::Unavailable
        ) {
            return Err(AgentOsError::Validation(format!(
                "authorized-models.toml status '{}' for model '{}' must be one of: authorized, verified, rate-limited, unavailable",
                item.status, item.id
            )));
        }
        if matches!(
            item.status,
            ModelAuthStatus::Authorized | ModelAuthStatus::Verified
        ) && item.evidence.trim().is_empty()
        {
            return Err(AgentOsError::Validation(format!(
                "authorized-models.toml model '{}' requires non-empty evidence",
                item.id
            )));
        }

        let canonical = canonical_model_id(&item.provider, item.id.trim()).to_string();
        let key = (
            item.harness.clone(),
            item.provider.clone(),
            canonical,
            item.access_method.clone(),
        );
        if let Some((prev_status, prev_fin, prev_id)) = seen.get(&key) {
            if *prev_status != item.status || *prev_fin != item.financial_restriction {
                return Err(AgentOsError::Validation(format!(
                    "contradictory duplicate authorization in authorized-models.toml for harness='{}', provider='{}', model='{}' (conflicts with '{}')",
                    item.harness, item.provider, item.id, prev_id
                )));
            }
        } else {
            seen.insert(
                key,
                (item.status, item.financial_restriction, item.id.clone()),
            );
        }
    }

    // Second pass: apply validated authorizations to ALL matching catalog entries with exact identity.
    for item in local {
        let item_id = item.id.trim();

        // Check for ambiguous runtime selectors within the same (harness, provider).
        let matching_distinct_ids: Vec<String> = registry
            .iter()
            .filter(|m| {
                m.harness == item.harness
                    && m.provider == item.provider
                    && same_provider_model_id(&m.provider, &m.id, item_id)
            })
            .map(|m| m.id.clone())
            .fold(Vec::new(), |mut acc, id| {
                if !acc.contains(&id) {
                    acc.push(id);
                }
                acc
            });
        if matching_distinct_ids.len() > 1 {
            return Err(AgentOsError::Validation(format!(
                "ambiguous model selector '{}' for harness='{}', provider='{}': matches multiple catalog selectors ({})",
                item_id,
                item.harness,
                item.provider,
                matching_distinct_ids.join(", ")
            )));
        }

        for entry in registry.iter_mut().filter(|m| {
            m.harness == item.harness
                && m.provider == item.provider
                && same_provider_model_id(&m.provider, &m.id, item_id)
        }) {
            if entry.access_method != item.access_method {
                return Err(AgentOsError::Validation(format!(
                    "authorized-models.toml access_method '{}' for model '{}' on harness='{}' does not match catalog entry access_method '{}'",
                    item.access_method, item_id, item.harness, entry.access_method
                )));
            }

            entry.auth_status = item.status;
            entry.financial_restriction = item.financial_restriction;
            entry.verification_evidence = Some(match item.status {
                ModelAuthStatus::Authorized => format!("local-config: {}", item.evidence.trim()),
                ModelAuthStatus::Verified => {
                    let ts = item.verified_at.as_deref().unwrap_or("unbounded-ts");
                    format!("verified({ts}): {}", item.evidence.trim())
                }
                _ => item.evidence.trim().to_string(),
            });
            if item.status == ModelAuthStatus::Unavailable {
                entry.known_availability = ModelAvailability::Unavailable;
            } else if matches!(
                item.status,
                ModelAuthStatus::Authorized | ModelAuthStatus::Verified
            ) && entry.known_availability == ModelAvailability::Unknown
            {
                entry.known_availability = ModelAvailability::Available;
            }
        }
    }
    Ok(())
}

/// Evaluates whether a single catalog entry satisfies all routing constraints for the request.
fn evaluate_model_for_request(
    m: &ModelRegistryEntry,
    tier: &str,
    reasoning_level: &str,
    paid_overage_allowed: bool,
    required_capabilities: &[String],
) -> std::result::Result<(), String> {
    if !matches!(
        m.auth_status,
        ModelAuthStatus::Authorized | ModelAuthStatus::Verified
    ) || m
        .verification_evidence
        .as_deref()
        .is_none_or(|ev| ev.trim().is_empty())
    {
        return Err(format!(
            "auth_status={} or missing verification_evidence",
            m.auth_status
        ));
    }
    if m.known_availability != ModelAvailability::Available {
        return Err(format!(
            "known_availability={:?} is not available",
            m.known_availability
        ));
    }
    if !m.supports_tier(tier) {
        return Err(format!("tier '{}' != requested '{}'", m.tier, tier));
    }
    if !m.supported_reasoning_levels.is_empty()
        && !m
            .supported_reasoning_levels
            .iter()
            .any(|r| r == reasoning_level)
    {
        return Err(format!("reasoning '{}' unsupported", reasoning_level));
    }
    match m.financial_restriction {
        FinancialRestriction::PaidOverageRequired if !paid_overage_allowed => {
            return Err("paid_overage_required blocked by policy".into());
        }
        FinancialRestriction::UnknownBilling if !paid_overage_allowed => {
            return Err("unknown_billing blocked when paid_overage=false".into());
        }
        _ => {}
    }
    let missing_caps: Vec<&str> = required_capabilities
        .iter()
        .filter(|cap| !m.capabilities.iter().any(|c| c == *cap))
        .map(String::as_str)
        .collect();
    if !missing_caps.is_empty() {
        return Err(format!("missing capabilities: {}", missing_caps.join(", ")));
    }
    Ok(())
}

/// Re-validates full RouteDecision identity coherence before constructing `ExecutionPolicy`.
/// Rejects any inconsistent harness/provider/model/access_method/financial/auth combination.
pub fn validate_route_decision<'a>(
    decision: &RouteDecision,
    providers: &[ProviderMetadata],
    model_registry: &'a [ModelRegistryEntry],
    allow_paid_overage: bool,
) -> Result<&'a ModelRegistryEntry> {
    if decision.resolution_status != RouteResolutionStatus::Resolved {
        return Err(AgentOsError::Unauthorized(format!(
            "route decision is not resolved: {}",
            decision.rationale
        )));
    }
    let selected_model = decision.selected_model.as_deref().ok_or_else(|| {
        AgentOsError::Validation(
            "inconsistent RouteDecision: status=Resolved without selected_model".into(),
        )
    })?;
    let selected_provider = decision.selected_provider.as_deref().ok_or_else(|| {
        AgentOsError::Validation(format!(
            "inconsistent RouteDecision: model '{}' resolved without selected_provider",
            selected_model
        ))
    })?;
    if decision
        .verification_evidence
        .as_deref()
        .is_none_or(|e| e.trim().is_empty())
    {
        return Err(AgentOsError::Unauthorized(format!(
            "inconsistent RouteDecision: model '{}' lacks verification_evidence",
            selected_model
        )));
    }
    if !matches!(
        decision.auth_status,
        ModelAuthStatus::Authorized | ModelAuthStatus::Verified
    ) {
        return Err(AgentOsError::Unauthorized(format!(
            "inconsistent RouteDecision: auth_status={} is not authorized/verified",
            decision.auth_status
        )));
    }
    if decision
        .fallbacks
        .iter()
        .any(|fb| fb == &decision.selected_harness)
    {
        return Err(AgentOsError::Validation(format!(
            "inconsistent RouteDecision: selected harness '{}' also listed in fallbacks",
            decision.selected_harness
        )));
    }
    let prov = providers
        .iter()
        .find(|p| p.id == selected_provider)
        .ok_or_else(|| {
            AgentOsError::Config(format!(
                "routed provider '{selected_provider}' is not declared in config/providers.toml"
            ))
        })?;
    if let Some(ref am) = decision.selected_access_method {
        if am != &prov.access_method {
            return Err(AgentOsError::Validation(format!(
                "inconsistent RouteDecision: access_method '{}' does not match provider '{}' ('{}')",
                am, prov.id, prov.access_method
            )));
        }
    }

    let matches: Vec<&ModelRegistryEntry> = model_registry
        .iter()
        .filter(|m| {
            m.harness == decision.selected_harness
                && m.provider == selected_provider
                && m.id == selected_model
        })
        .collect();

    if matches.is_empty() {
        return Err(AgentOsError::Validation(format!(
            "inconsistent RouteDecision: model '{}' (provider='{}') does not belong to selected harness '{}'",
            selected_model, selected_provider, decision.selected_harness
        )));
    }

    let entry = matches
        .iter()
        .copied()
        .find(|m| decision.tier.is_empty() || m.supports_tier(&decision.tier))
        .unwrap_or(matches[0]);

    if let Some(ref am) = decision.selected_access_method {
        if &entry.access_method != am {
            return Err(AgentOsError::Validation(format!(
                "inconsistent RouteDecision: access_method '{}' does not match catalog entry '{}'",
                am, entry.access_method
            )));
        }
    }
    if entry.access_method != prov.access_method {
        return Err(AgentOsError::Validation(format!(
            "inconsistent RouteDecision: catalog access_method '{}' does not match provider '{}'",
            entry.access_method, prov.access_method
        )));
    }
    if !matches!(
        entry.auth_status,
        ModelAuthStatus::Authorized | ModelAuthStatus::Verified
    ) || entry
        .verification_evidence
        .as_deref()
        .is_none_or(|e| e.trim().is_empty())
        || entry.known_availability != ModelAvailability::Available
    {
        return Err(AgentOsError::Unauthorized(format!(
            "inconsistent RouteDecision: catalog entry '{}' on harness '{}' is not authorized/available (auth_status={}, availability={:?})",
            entry.id, entry.harness, entry.auth_status, entry.known_availability
        )));
    }
    if let Some(dec_fin) = decision.financial_restriction {
        if dec_fin != entry.financial_restriction {
            return Err(AgentOsError::Validation(format!(
                "inconsistent RouteDecision: financial_restriction {:?} does not match catalog {:?}",
                dec_fin, entry.financial_restriction
            )));
        }
    }
    match entry.financial_restriction {
        FinancialRestriction::PaidOverageRequired if !allow_paid_overage => {
            return Err(AgentOsError::Unauthorized(format!(
                "routed model '{}' requires paid_overage=true (blocked by policy)",
                entry.id
            )));
        }
        FinancialRestriction::UnknownBilling if !allow_paid_overage => {
            return Err(AgentOsError::Unauthorized(format!(
                "routed model '{}' has unknown_billing (blocked when paid_overage=false)",
                entry.id
            )));
        }
        _ => {}
    }
    if !decision.reasoning_level.is_empty()
        && !entry.supported_reasoning_levels.is_empty()
        && !entry
            .supported_reasoning_levels
            .iter()
            .any(|r| r == &decision.reasoning_level)
    {
        return Err(AgentOsError::Validation(format!(
            "inconsistent RouteDecision: reasoning '{}' unsupported by model '{}'",
            decision.reasoning_level, entry.id
        )));
    }

    Ok(entry)
}

/// Deterministically selects a harness, concrete model (when registry evidence is provided),
/// tier, reasoning level, and budget for `req` without invoking any LLM.
pub fn resolve_route_detailed(
    rules: &BTreeMap<String, RoleRouteRule>,
    tiers: &BTreeMap<String, TierSpec>,
    budgets: &BTreeMap<String, BudgetSpec>,
    req: &RouteRequest,
    candidates: &[HarnessCandidate],
) -> Result<RouteDecision> {
    resolve_route_with_models(rules, tiers, budgets, req, candidates, &[])
}

/// Deterministic routing over both harness candidates and concrete `ModelRegistryEntry` records.
/// A concrete model is only selected when it has explicit `Authorized`/`Verified` status,
/// non-empty `verification_evidence`, `Available` status, supported reasoning, and allowed financial policy.
pub fn resolve_route_with_models(
    rules: &BTreeMap<String, RoleRouteRule>,
    tiers: &BTreeMap<String, TierSpec>,
    budgets: &BTreeMap<String, BudgetSpec>,
    req: &RouteRequest,
    candidates: &[HarnessCandidate],
    model_registry: &[ModelRegistryEntry],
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

    let Some(preferred_eligible) = eligible.first().copied() else {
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

    let mut rejected_models = Vec::new();
    let mut resolved_pairs: Vec<(&HarnessCandidate, &ModelRegistryEntry)> = Vec::new();

    // Evaluate concrete models on every eligible harness in deterministic preference order.
    // Harness + provider + model form an indivisible routing decision.
    for cand in &eligible {
        let mut matched_for_cand: Option<&ModelRegistryEntry> = None;
        for m in model_registry.iter().filter(|m| m.harness == cand.harness) {
            match evaluate_model_for_request(
                m,
                &tier,
                &reasoning_level,
                paid_overage_allowed,
                &req.required_capabilities,
            ) {
                Ok(()) => {
                    if matched_for_cand.is_none() {
                        matched_for_cand = Some(m);
                    }
                }
                Err(reason) => {
                    rejected_models.push(RejectedModel {
                        model_id: m.id.clone(),
                        harness: m.harness.clone(),
                        reason,
                    });
                }
            }
        }
        if let Some(m) = matched_for_cand {
            resolved_pairs.push((cand, m));
        } else if !model_registry.is_empty() {
            rejected.push(RejectedCandidate {
                harness: cand.harness.clone(),
                reason: format!(
                    "no eligible authorized model for tier '{tier}' and reasoning '{reasoning_level}'"
                ),
            });
        }
    }

    if let Some((chosen_cand, chosen_model)) = resolved_pairs.first().copied() {
        let fallbacks: Vec<String> = resolved_pairs
            .iter()
            .skip(1)
            .map(|(c, _)| c.harness.clone())
            .filter(|h| h != &chosen_cand.harness)
            .collect();

        let fallback_note = if chosen_cand.harness != preferred_eligible.harness {
            format!(" (fallback from '{}')", preferred_eligible.harness)
        } else {
            String::new()
        };

        let rationale = format!(
            "role={}, execution={}, tier={}, reasoning={} -> harness={} provider={} model={} (auth={}, billing={:?}){}",
            req.role,
            req.execution_profile,
            tier,
            reasoning_level,
            chosen_cand.harness,
            chosen_model.provider,
            chosen_model.id,
            chosen_model.auth_status,
            chosen_model.financial_restriction,
            fallback_note
        );

        return Ok(RouteDecision {
            role: req.role.clone(),
            tier,
            reasoning_level,
            selected_harness: chosen_cand.harness.clone(),
            auth_status: chosen_model.auth_status,
            resolution_status: RouteResolutionStatus::Resolved,
            selected_model: Some(chosen_model.id.clone()),
            selected_provider: Some(chosen_model.provider.clone()),
            selected_access_method: Some(chosen_model.access_method.clone()),
            selected_capabilities: chosen_model.capabilities.clone(),
            verification_evidence: chosen_model.verification_evidence.clone(),
            financial_restriction: Some(chosen_model.financial_restriction),
            budget,
            fallbacks,
            rejected_candidates: rejected,
            rejected_models,
            rationale,
        });
    }

    // No concrete authorized model resolved across eligible harnesses: fail closed (Unresolved).
    // Never mark Resolved via `usable_models` without concrete authorization evidence.
    let fallbacks: Vec<String> = if model_registry.is_empty() {
        eligible
            .iter()
            .skip(1)
            .map(|c| c.harness.clone())
            .filter(|h| h != &preferred_eligible.harness)
            .collect()
    } else {
        Vec::new()
    };

    let rationale = format!(
        "role={}, execution={}, tier={}, reasoning={} -> harness={} (unresolved concrete model; auth={})",
        req.role,
        req.execution_profile,
        tier,
        reasoning_level,
        preferred_eligible.harness,
        preferred_eligible.auth_status
    );

    Ok(RouteDecision {
        role: req.role.clone(),
        tier,
        reasoning_level,
        selected_harness: preferred_eligible.harness.clone(),
        auth_status: preferred_eligible.auth_status,
        resolution_status: RouteResolutionStatus::Unresolved,
        selected_model: None,
        selected_provider: None,
        selected_access_method: None,
        selected_capabilities: preferred_eligible.capabilities.clone(),
        verification_evidence: None,
        financial_restriction: None,
        budget,
        fallbacks,
        rejected_candidates: rejected,
        rejected_models,
        rationale,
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
                budget_mode: Some("subscription_quota".into()),
                max_parallel_workers: 2,
                max_retries: 2,
                max_time_secs: 900,
                max_turns: None,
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

    #[test]
    fn model_registry_requires_verification_evidence_and_respects_financial_policy() {
        let rules = sample_rules();
        let candidates = vec![HarnessCandidate {
            harness: "omp".into(),
            available: true,
            auth_status: ModelAuthStatus::Authorized,
            capabilities: vec!["json-stream".into()],
            paid_overage_required: false,
            usable_models: vec![],
        }];
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: None,
            allow_paid_overage: false,
        };

        // 1. Advertised / missing evidence -> unresolved even if harness is Authorized
        let advertised_only = vec![ModelRegistryEntry {
            id: "openai-codex/gpt-5.3-codex".into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "subscription_oauth".into(),
            capabilities: vec!["json-stream".into()],
            tier: "standard".into(),
            tiers: vec![],
            auth_status: ModelAuthStatus::Advertised,
            verification_evidence: None,
            known_availability: ModelAvailability::Available,
            supported_reasoning_levels: vec!["medium".into()],
            financial_restriction: FinancialRestriction::IncludedInSubscription,
        }];
        let d1 = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &advertised_only,
        )
        .unwrap();
        assert_eq!(d1.resolution_status, RouteResolutionStatus::Unresolved);
        assert!(d1.selected_model.is_none());

        // 2. Paid overage / unknown billing blocked, verified subscription model selected
        let mixed = vec![
            ModelRegistryEntry {
                id: "paid-model".into(),
                provider: "paid".into(),
                harness: "omp".into(),
                access_method: "api_key".into(),
                capabilities: vec!["json-stream".into()],
                tier: "standard".into(),
                tiers: vec![],
                auth_status: ModelAuthStatus::Verified,
                verification_evidence: Some("api key check".into()),
                known_availability: ModelAvailability::Available,
                supported_reasoning_levels: vec!["medium".into()],
                financial_restriction: FinancialRestriction::PaidOverageRequired,
            },
            ModelRegistryEntry {
                id: "openai-codex/gpt-5.3-codex".into(),
                provider: "openai-codex".into(),
                harness: "omp".into(),
                access_method: "subscription_oauth".into(),
                capabilities: vec!["json-stream".into()],
                tier: "standard".into(),
                tiers: vec![],
                auth_status: ModelAuthStatus::Verified,
                verification_evidence: Some("omp models --json + omp usage accounts".into()),
                known_availability: ModelAvailability::Available,
                supported_reasoning_levels: vec!["medium".into()],
                financial_restriction: FinancialRestriction::IncludedInSubscription,
            },
        ];
        let d2 = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &mixed,
        )
        .unwrap();
        assert_eq!(d2.resolution_status, RouteResolutionStatus::Resolved);
        assert_eq!(
            d2.selected_model.as_deref(),
            Some("openai-codex/gpt-5.3-codex")
        );
        assert_eq!(d2.rejected_models.len(), 1);
    }

    fn test_providers() -> Vec<ProviderMetadata> {
        vec![ProviderMetadata {
            id: "openai-codex".into(),
            name: "OpenAI Codex".into(),
            access_method: "subscription_oauth".into(),
            role_preference: vec!["worker".into()],
            paid_overage: false,
            cli_probe: "omp".into(),
        }]
    }

    fn base_advertised_entry(id: &str, fin: FinancialRestriction) -> ModelRegistryEntry {
        ModelRegistryEntry {
            id: id.into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "subscription_oauth".into(),
            capabilities: vec!["json-stream".into()],
            tier: "standard".into(),
            tiers: vec![],
            auth_status: ModelAuthStatus::Advertised,
            verification_evidence: None,
            known_availability: ModelAvailability::Available,
            supported_reasoning_levels: vec!["medium".into()],
            financial_restriction: fin,
        }
    }

    #[test]
    fn authenticated_provider_does_not_promote_advertised_or_paid_or_rate_limited_models() {
        let rules = sample_rules();
        let candidates = vec![HarnessCandidate {
            harness: "omp".into(),
            available: true,
            auth_status: ModelAuthStatus::Authorized,
            capabilities: vec!["json-stream".into()],
            paid_overage_required: false,
            usable_models: vec![],
        }];
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: None,
            allow_paid_overage: false,
        };

        // 1. Authenticated provider with only advertised/discovered models -> unresolved
        let advertised = vec![base_advertised_entry(
            "openai-codex/gpt-5.3-codex",
            FinancialRestriction::IncludedInSubscription,
        )];
        let d_adv = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &advertised,
        )
        .unwrap();
        assert_eq!(d_adv.resolution_status, RouteResolutionStatus::Unresolved);
        assert!(d_adv.selected_model.is_none());

        // 2. Model not included in subscription (PaidOverageRequired) -> rejected
        let mut paid_entry = base_advertised_entry(
            "openai-codex/gpt-5.3-codex",
            FinancialRestriction::PaidOverageRequired,
        );
        paid_entry.auth_status = ModelAuthStatus::Verified;
        paid_entry.verification_evidence = Some("verified: probe".into());
        let d_paid = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &[paid_entry],
        )
        .unwrap();
        assert_eq!(d_paid.resolution_status, RouteResolutionStatus::Unresolved);

        // 3. RateLimited model -> rejected
        let mut rl_entry = base_advertised_entry(
            "openai-codex/gpt-5.3-codex",
            FinancialRestriction::IncludedInSubscription,
        );
        rl_entry.auth_status = ModelAuthStatus::RateLimited;
        rl_entry.verification_evidence = Some("429".into());
        let d_rl = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &[rl_entry],
        )
        .unwrap();
        assert_eq!(d_rl.resolution_status, RouteResolutionStatus::Unresolved);

        // 4. UnknownBilling -> rejected when paid_overage=false
        let mut unk_entry = base_advertised_entry(
            "openai-codex/gpt-5.3-codex",
            FinancialRestriction::UnknownBilling,
        );
        unk_entry.auth_status = ModelAuthStatus::Authorized;
        unk_entry.verification_evidence = Some("local-config: user".into());
        let d_unk = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &[unk_entry],
        )
        .unwrap();
        assert_eq!(d_unk.resolution_status, RouteResolutionStatus::Unresolved);
    }

    #[test]
    fn local_authorized_models_toml_grants_authorized_distinct_from_verified() {
        let tmp = tempfile::TempDir::new().unwrap();
        let auth_path = tmp.path().join("authorized-models.toml");
        std::fs::write(
            &auth_path,
            r#"
[[authorized_models]]
id = "openai-codex/gpt-5.3-codex"
provider = "openai-codex"
harness = "omp"
access_method = "subscription_oauth"
financial_restriction = "included_in_subscription"
status = "authorized"
evidence = "user confirmed ChatGPT Plus plan"
"#,
        )
        .unwrap();

        let local = load_local_authorized_models(&auth_path).unwrap();
        let providers = test_providers();
        let mut registry = vec![base_advertised_entry(
            "openai-codex/gpt-5.3-codex",
            FinancialRestriction::IncludedInSubscription,
        )];
        apply_local_model_authorizations(&mut registry, &providers, &local).unwrap();

        assert_eq!(registry[0].auth_status, ModelAuthStatus::Authorized);
        assert!(registry[0]
            .verification_evidence
            .as_deref()
            .unwrap()
            .starts_with("local-config:"));

        let rules = sample_rules();
        let candidates = vec![HarnessCandidate {
            harness: "omp".into(),
            available: true,
            auth_status: ModelAuthStatus::Authorized,
            capabilities: vec!["json-stream".into()],
            paid_overage_required: false,
            usable_models: vec![],
        }];
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: None,
            allow_paid_overage: false,
        };
        let decision = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &candidates,
            &registry,
        )
        .unwrap();
        assert_eq!(decision.resolution_status, RouteResolutionStatus::Resolved);
        assert_eq!(
            decision.selected_model.as_deref(),
            Some("openai-codex/gpt-5.3-codex")
        );
        assert!(decision
            .verification_evidence
            .as_deref()
            .unwrap()
            .starts_with("local-config:"));
    }

    fn all_three_candidates() -> Vec<HarnessCandidate> {
        vec![
            HarnessCandidate {
                harness: "commandcode".into(),
                available: true,
                auth_status: ModelAuthStatus::Authorized,
                capabilities: vec!["headless-print".into(), "json-stream".into()],
                paid_overage_required: false,
                usable_models: vec![],
            },
            HarnessCandidate {
                harness: "omp".into(),
                available: true,
                auth_status: ModelAuthStatus::Authorized,
                capabilities: vec!["rpc".into(), "json-stream".into()],
                paid_overage_required: false,
                usable_models: vec![],
            },
            HarnessCandidate {
                harness: "codex".into(),
                available: true,
                auth_status: ModelAuthStatus::Authorized,
                capabilities: vec!["exec-json".into(), "json-stream".into()],
                paid_overage_required: false,
                usable_models: vec![],
            },
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn make_model(
        id: &str,
        provider: &str,
        harness: &str,
        access_method: &str,
        tier: &str,
        tiers: Vec<&str>,
        reasoning: Vec<&str>,
        status: ModelAuthStatus,
        fin: FinancialRestriction,
    ) -> ModelRegistryEntry {
        let ev = if matches!(
            status,
            ModelAuthStatus::Authorized | ModelAuthStatus::Verified
        ) {
            Some("local-config: verified in test".into())
        } else {
            None
        };
        ModelRegistryEntry {
            id: id.into(),
            provider: provider.into(),
            harness: harness.into(),
            access_method: access_method.into(),
            capabilities: vec!["json-stream".into()],
            tier: tier.into(),
            tiers: tiers.into_iter().map(String::from).collect(),
            auth_status: status,
            verification_evidence: ev,
            known_availability: ModelAvailability::Available,
            supported_reasoning_levels: reasoning.into_iter().map(String::from).collect(),
            financial_restriction: fin,
        }
    }

    #[test]
    fn preferred_harness_with_authorized_model_and_eligible_fallbacks() {
        let rules = sample_rules();
        let cands = all_three_candidates();
        let registry = vec![
            make_model(
                "deepseek/deepseek-v4.1-flash",
                "command-code",
                "commandcode",
                "subscription_cli",
                "standard",
                vec!["fast", "standard"],
                vec!["low", "medium"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
            make_model(
                "openai-codex/gpt-6.2-sol",
                "openai-codex",
                "omp",
                "subscription_oauth",
                "standard",
                vec![],
                vec!["medium"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
            make_model(
                "gpt-6.2-sol",
                "openai-codex",
                "codex",
                "subscription_oauth",
                "advanced",
                vec![],
                vec!["high"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
        ];
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: None,
            allow_paid_overage: false,
        };
        let d = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &cands,
            &registry,
        )
        .unwrap();
        assert_eq!(d.resolution_status, RouteResolutionStatus::Resolved);
        assert_eq!(d.selected_harness, "commandcode");
        assert_eq!(d.selected_provider.as_deref(), Some("command-code"));
        assert_eq!(
            d.selected_model.as_deref(),
            Some("deepseek/deepseek-v4.1-flash")
        );
        assert_eq!(d.fallbacks, vec!["omp".to_string()]);
        assert!(!d.fallbacks.contains(&d.selected_harness));
    }

    #[test]
    fn fallback_to_second_and_third_harness_updates_harness_atomically() {
        let rules = sample_rules();
        let cands = all_three_candidates();
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: None,
            allow_paid_overage: false,
        };

        let reg_second = vec![
            make_model(
                "deepseek/deepseek-v4.1-flash",
                "command-code",
                "commandcode",
                "subscription_cli",
                "fast",
                vec![],
                vec!["low"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
            make_model(
                "openai-codex/gpt-6.2-sol",
                "openai-codex",
                "omp",
                "subscription_oauth",
                "standard",
                vec![],
                vec!["medium"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
            make_model(
                "gpt-6.1-terra",
                "openai-codex",
                "codex",
                "subscription_oauth",
                "standard",
                vec![],
                vec!["medium"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
        ];
        let d2 = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &cands,
            &reg_second,
        )
        .unwrap();
        assert_eq!(d2.resolution_status, RouteResolutionStatus::Resolved);
        assert_eq!(d2.selected_harness, "omp");
        assert_eq!(d2.selected_provider.as_deref(), Some("openai-codex"));
        assert_eq!(
            d2.selected_model.as_deref(),
            Some("openai-codex/gpt-6.2-sol")
        );
        assert_eq!(d2.fallbacks, vec!["codex".to_string()]);
        assert!(!d2.fallbacks.contains(&d2.selected_harness));
        assert!(d2
            .rejected_candidates
            .iter()
            .any(|r| r.harness == "commandcode"));

        let reg_third = vec![make_model(
            "gpt-6.1-terra",
            "openai-codex",
            "codex",
            "subscription_oauth",
            "standard",
            vec![],
            vec!["medium"],
            ModelAuthStatus::Verified,
            FinancialRestriction::IncludedInSubscription,
        )];
        let d3 = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &cands,
            &reg_third,
        )
        .unwrap();
        assert_eq!(d3.resolution_status, RouteResolutionStatus::Resolved);
        assert_eq!(d3.selected_harness, "codex");
        assert_eq!(d3.selected_provider.as_deref(), Some("openai-codex"));
        assert_eq!(d3.selected_model.as_deref(), Some("gpt-6.1-terra"));
        assert_eq!(d3.auth_status, ModelAuthStatus::Verified);
        assert!(d3.fallbacks.is_empty());
    }

    #[test]
    fn rejects_wrong_tier_reasoning_unknown_billing_and_usable_models_fallback() {
        let rules = sample_rules();
        let cands = vec![HarnessCandidate {
            harness: "omp".into(),
            available: true,
            auth_status: ModelAuthStatus::Authorized,
            capabilities: vec!["json-stream".into()],
            paid_overage_required: false,
            usable_models: vec!["unsafe-unverified-default".into()],
        }];
        let req = RouteRequest {
            role: "worker".into(),
            execution_profile: "balanced".into(),
            required_capabilities: vec!["json-stream".into()],
            reasoning_override: Some("high".into()),
            allow_paid_overage: false,
        };

        let d_empty = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &cands,
            &[],
        )
        .unwrap();
        assert_eq!(d_empty.resolution_status, RouteResolutionStatus::Unresolved);
        assert!(d_empty.selected_model.is_none());

        let reg = vec![
            make_model(
                "m-wrong-tier",
                "openai-codex",
                "omp",
                "subscription_oauth",
                "fast",
                vec![],
                vec!["high"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
            make_model(
                "m-wrong-reasoning",
                "openai-codex",
                "omp",
                "subscription_oauth",
                "standard",
                vec![],
                vec!["low", "medium"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::IncludedInSubscription,
            ),
            make_model(
                "m-unknown-billing",
                "openai-codex",
                "omp",
                "subscription_oauth",
                "standard",
                vec![],
                vec!["high"],
                ModelAuthStatus::Authorized,
                FinancialRestriction::UnknownBilling,
            ),
        ];
        let d_rej = resolve_route_with_models(
            &rules,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &req,
            &cands,
            &reg,
        )
        .unwrap();
        assert_eq!(d_rej.resolution_status, RouteResolutionStatus::Unresolved);
        assert!(d_rej.selected_model.is_none());
        assert_eq!(d_rej.rejected_models.len(), 3);
    }

    #[test]
    fn authorization_identity_enforces_provider_harness_access_method_and_multi_tier() {
        let providers = vec![
            ProviderMetadata {
                id: "command-code".into(),
                name: "Command Code Go".into(),
                access_method: "subscription_cli".into(),
                role_preference: vec!["worker".into()],
                paid_overage: false,
                cli_probe: "commandcode".into(),
            },
            ProviderMetadata {
                id: "openai-codex".into(),
                name: "OpenAI Codex".into(),
                access_method: "subscription_oauth".into(),
                role_preference: vec!["reviewer".into()],
                paid_overage: false,
                cli_probe: "codex".into(),
            },
        ];

        let mut registry = vec![
            make_model(
                "deepseek/deepseek-v4.1-flash",
                "command-code",
                "commandcode",
                "subscription_cli",
                "fast",
                vec![],
                vec!["low"],
                ModelAuthStatus::Advertised,
                FinancialRestriction::UnknownBilling,
            ),
            make_model(
                "deepseek/deepseek-v4.1-flash",
                "command-code",
                "commandcode",
                "subscription_cli",
                "standard",
                vec![],
                vec!["medium"],
                ModelAuthStatus::Advertised,
                FinancialRestriction::UnknownBilling,
            ),
            make_model(
                "deepseek/deepseek-v4.1-flash",
                "openai-codex",
                "commandcode",
                "subscription_oauth",
                "standard",
                vec![],
                vec!["medium"],
                ModelAuthStatus::Advertised,
                FinancialRestriction::UnknownBilling,
            ),
            make_model(
                "deepseek/deepseek-v4.1-flash",
                "command-code",
                "omp",
                "subscription_cli",
                "standard",
                vec![],
                vec!["medium"],
                ModelAuthStatus::Advertised,
                FinancialRestriction::UnknownBilling,
            ),
        ];

        let local = vec![LocalAuthorizedModel {
            id: "deepseek/deepseek-v4.1-flash".into(),
            provider: "command-code".into(),
            harness: "commandcode".into(),
            access_method: "subscription_cli".into(),
            financial_restriction: FinancialRestriction::IncludedInSubscription,
            status: ModelAuthStatus::Authorized,
            evidence: "Command Code Go plan confirmed".into(),
            verified_at: None,
        }];
        apply_local_model_authorizations(&mut registry, &providers, &local).unwrap();

        assert_eq!(registry[0].auth_status, ModelAuthStatus::Authorized);
        assert_eq!(registry[1].auth_status, ModelAuthStatus::Authorized);
        assert_eq!(
            registry[1].financial_restriction,
            FinancialRestriction::IncludedInSubscription
        );
        assert_eq!(registry[2].auth_status, ModelAuthStatus::Advertised);
        assert_eq!(registry[3].auth_status, ModelAuthStatus::Advertised);
    }

    #[test]
    fn authorization_rejects_contradictory_duplicates_incompatible_access_and_ambiguity() {
        let providers = test_providers();
        let mut registry = vec![base_advertised_entry(
            "openai-codex/gpt-6.2-sol",
            FinancialRestriction::IncludedInSubscription,
        )];

        let dup = vec![
            LocalAuthorizedModel {
                id: "openai-codex/gpt-6.2-sol".into(),
                provider: "openai-codex".into(),
                harness: "omp".into(),
                access_method: "subscription_oauth".into(),
                financial_restriction: FinancialRestriction::IncludedInSubscription,
                status: ModelAuthStatus::Authorized,
                evidence: "ok".into(),
                verified_at: None,
            },
            LocalAuthorizedModel {
                id: "gpt-6.2-sol".into(),
                provider: "openai-codex".into(),
                harness: "omp".into(),
                access_method: "subscription_oauth".into(),
                financial_restriction: FinancialRestriction::IncludedInSubscription,
                status: ModelAuthStatus::Unavailable,
                evidence: "down".into(),
                verified_at: None,
            },
        ];
        let err_dup =
            apply_local_model_authorizations(&mut registry, &providers, &dup).unwrap_err();
        assert!(err_dup.to_string().contains("contradictory"));

        let bad_am = vec![LocalAuthorizedModel {
            id: "openai-codex/gpt-6.2-sol".into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "api_key".into(),
            financial_restriction: FinancialRestriction::IncludedInSubscription,
            status: ModelAuthStatus::Authorized,
            evidence: "ok".into(),
            verified_at: None,
        }];
        assert!(apply_local_model_authorizations(&mut registry, &providers, &bad_am).is_err());

        let mut ambig_reg = vec![
            base_advertised_entry(
                "openai-codex/gpt-6.2-sol",
                FinancialRestriction::IncludedInSubscription,
            ),
            base_advertised_entry("gpt-6.2-sol", FinancialRestriction::IncludedInSubscription),
        ];
        let ambig_auth = vec![LocalAuthorizedModel {
            id: "gpt-6.2-sol".into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "subscription_oauth".into(),
            financial_restriction: FinancialRestriction::IncludedInSubscription,
            status: ModelAuthStatus::Authorized,
            evidence: "ok".into(),
            verified_at: None,
        }];
        let err_ambig =
            apply_local_model_authorizations(&mut ambig_reg, &providers, &ambig_auth).unwrap_err();
        assert!(err_ambig.to_string().contains("ambiguous"));

        let missing = vec![LocalAuthorizedModel {
            id: "openai-codex/does-not-exist".into(),
            provider: "openai-codex".into(),
            harness: "omp".into(),
            access_method: "subscription_oauth".into(),
            financial_restriction: FinancialRestriction::IncludedInSubscription,
            status: ModelAuthStatus::Authorized,
            evidence: "ok".into(),
            verified_at: None,
        }];
        apply_local_model_authorizations(&mut registry, &providers, &missing).unwrap();
        assert_eq!(registry[0].auth_status, ModelAuthStatus::Advertised);
    }
}
