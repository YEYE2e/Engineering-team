use crate::error::{AgentOsError, Result};
use crate::paths::{safe_join, validate_slug};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Configuration precedence layers from lowest (1) to highest (8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigLayer {
    InternalDefaults,
    RepoGlobal,
    UserLocal,
    MachineProfile,
    DomainProfile,
    ExecutionProfile,
    ProjectConfig,
    CliOverride,
}

impl std::fmt::Display for ConfigLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::InternalDefaults => "internal-defaults",
            Self::RepoGlobal => "repo-global",
            Self::UserLocal => "user-local",
            Self::MachineProfile => "machine-profile",
            Self::DomainProfile => "domain-profile",
            Self::ExecutionProfile => "execution-profile",
            Self::ProjectConfig => "project-config",
            Self::CliOverride => "cli-override",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentOsConfig {
    pub general: GeneralConfig,
    pub context: ContextConfig,
    pub execution: ExecutionConfig,
    pub security: SecurityConfig,
    pub runtime: RuntimeConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    pub default_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextConfig {
    pub progressive_loading: bool,
    pub max_global_instruction_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionConfig {
    pub max_parallel_workers: u32,
    pub max_retries: u32,
    pub checkpoint_after_task: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    pub auto_merge: bool,
    pub auto_deploy: bool,
    pub paid_overage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub preferred: String,
}

impl Default for AgentOsConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig {
                default_profile: "balanced".to_string(),
            },
            context: ContextConfig {
                progressive_loading: true,
                max_global_instruction_bytes: 4096,
            },
            execution: ExecutionConfig {
                max_parallel_workers: 2,
                max_retries: 2,
                checkpoint_after_task: true,
            },
            security: SecurityConfig {
                auto_merge: false,
                auto_deploy: false,
                paid_overage: false,
            },
            runtime: RuntimeConfig {
                preferred: "omp".to_string(),
            },
        }
    }
}

/// Partial overlay used by config layers, profiles, project files, and CLI overrides.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfigOverlay {
    pub general: Option<GeneralOverlay>,
    pub context: Option<ContextOverlay>,
    pub execution: Option<ExecutionOverlay>,
    pub security: Option<SecurityOverlay>,
    pub runtime: Option<RuntimeOverlay>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GeneralOverlay {
    pub default_profile: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextOverlay {
    pub progressive_loading: Option<bool>,
    pub max_global_instruction_bytes: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExecutionOverlay {
    pub max_parallel_workers: Option<u32>,
    pub max_retries: Option<u32>,
    pub checkpoint_after_task: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecurityOverlay {
    pub auto_merge: Option<bool>,
    pub auto_deploy: Option<bool>,
    pub paid_overage: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeOverlay {
    pub preferred: Option<String>,
}

/// Effective configuration with per-key provenance tracking.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedConfig {
    pub effective: AgentOsConfig,
    pub provenance: BTreeMap<String, ConfigLayer>,
}

impl ResolvedConfig {
    pub fn from_defaults() -> Self {
        let mut provenance = BTreeMap::new();
        for key in [
            "general.default_profile",
            "context.progressive_loading",
            "context.max_global_instruction_bytes",
            "execution.max_parallel_workers",
            "execution.max_retries",
            "execution.checkpoint_after_task",
            "security.auto_merge",
            "security.auto_deploy",
            "security.paid_overage",
            "runtime.preferred",
        ] {
            provenance.insert(key.to_string(), ConfigLayer::InternalDefaults);
        }
        Self {
            effective: AgentOsConfig::default(),
            provenance,
        }
    }

    /// Applies an overlay at `layer`, rejecting attempts to relax security guardrails from lower-trust layers.
    pub fn apply_overlay(&mut self, layer: ConfigLayer, overlay: &ConfigOverlay) -> Result<()> {
        let is_lower_trust = matches!(
            layer,
            ConfigLayer::MachineProfile
                | ConfigLayer::DomainProfile
                | ConfigLayer::ExecutionProfile
                | ConfigLayer::ProjectConfig
        );

        if let Some(sec) = &overlay.security {
            if is_lower_trust {
                if sec.auto_merge == Some(true) && !self.effective.security.auto_merge {
                    return Err(AgentOsError::SecurityViolation(format!(
                        "layer '{layer}' cannot relax security.auto_merge to true"
                    )));
                }
                if sec.auto_deploy == Some(true) && !self.effective.security.auto_deploy {
                    return Err(AgentOsError::SecurityViolation(format!(
                        "layer '{layer}' cannot relax security.auto_deploy to true"
                    )));
                }
                if sec.paid_overage == Some(true) && !self.effective.security.paid_overage {
                    return Err(AgentOsError::SecurityViolation(format!(
                        "layer '{layer}' cannot relax security.paid_overage to true"
                    )));
                }
            }
            if let Some(v) = sec.auto_merge {
                self.effective.security.auto_merge = v;
                self.provenance.insert("security.auto_merge".into(), layer);
            }
            if let Some(v) = sec.auto_deploy {
                self.effective.security.auto_deploy = v;
                self.provenance.insert("security.auto_deploy".into(), layer);
            }
            if let Some(v) = sec.paid_overage {
                self.effective.security.paid_overage = v;
                self.provenance
                    .insert("security.paid_overage".into(), layer);
            }
        }

        if let Some(gen) = &overlay.general {
            if let Some(v) = &gen.default_profile {
                if v.trim().is_empty() {
                    return Err(AgentOsError::Config(
                        "general.default_profile cannot be empty".into(),
                    ));
                }
                self.effective.general.default_profile = v.clone();
                self.provenance
                    .insert("general.default_profile".into(), layer);
            }
        }

        if let Some(ctx) = &overlay.context {
            if let Some(v) = ctx.progressive_loading {
                self.effective.context.progressive_loading = v;
                self.provenance
                    .insert("context.progressive_loading".into(), layer);
            }
            if let Some(v) = ctx.max_global_instruction_bytes {
                if v == 0 {
                    return Err(AgentOsError::Config(
                        "context.max_global_instruction_bytes must be > 0".into(),
                    ));
                }
                self.effective.context.max_global_instruction_bytes = v;
                self.provenance
                    .insert("context.max_global_instruction_bytes".into(), layer);
            }
        }

        if let Some(exec) = &overlay.execution {
            if let Some(v) = exec.max_parallel_workers {
                if v == 0 {
                    return Err(AgentOsError::Config(
                        "execution.max_parallel_workers must be >= 1".into(),
                    ));
                }
                self.effective.execution.max_parallel_workers = v;
                self.provenance
                    .insert("execution.max_parallel_workers".into(), layer);
            }
            if let Some(v) = exec.max_retries {
                self.effective.execution.max_retries = v;
                self.provenance
                    .insert("execution.max_retries".into(), layer);
            }
            if let Some(v) = exec.checkpoint_after_task {
                self.effective.execution.checkpoint_after_task = v;
                self.provenance
                    .insert("execution.checkpoint_after_task".into(), layer);
            }
        }

        if let Some(rt) = &overlay.runtime {
            if let Some(v) = &rt.preferred {
                if v.trim().is_empty() {
                    return Err(AgentOsError::Config(
                        "runtime.preferred cannot be empty".into(),
                    ));
                }
                self.effective.runtime.preferred = v.clone();
                self.provenance.insert("runtime.preferred".into(), layer);
            }
        }

        Ok(())
    }

    pub fn load_overlay_file(path: &Path) -> Result<ConfigOverlay> {
        let content = std::fs::read_to_string(path)?;
        toml::from_str::<ConfigOverlay>(&content)
            .map_err(|e| AgentOsError::Config(format!("invalid TOML in {}: {e}", path.display())))
    }
}

/// Resolves the 8-layer configuration stack for a workspace.
pub fn resolve_config(
    repo_root: &Path,
    user_config_path: Option<&Path>,
    machine_profile: Option<&str>,
    domain_profile: Option<&str>,
    execution_profile: Option<&str>,
    project_config_path: Option<&Path>,
    cli_override: Option<&ConfigOverlay>,
) -> Result<ResolvedConfig> {
    let mut resolved = ResolvedConfig::from_defaults();

    let repo_defaults = repo_root.join("config").join("defaults.toml");
    if repo_defaults.is_file() {
        let ov = ResolvedConfig::load_overlay_file(&repo_defaults)?;
        resolved.apply_overlay(ConfigLayer::RepoGlobal, &ov)?;
    }

    if let Some(p) = user_config_path {
        if p.is_file() {
            let ov = ResolvedConfig::load_overlay_file(p)?;
            resolved.apply_overlay(ConfigLayer::UserLocal, &ov)?;
        }
    }

    if let Some(name) = machine_profile {
        validate_slug(name, "machine profile")?;
        let p = safe_join(
            &repo_root.join("profiles").join("machines"),
            Path::new(&format!("{name}.toml")),
        )?;
        if !p.is_file() {
            return Err(AgentOsError::NotFound(format!("machine profile '{name}'")));
        }
        let ov = ResolvedConfig::load_overlay_file(&p)?;
        resolved.apply_overlay(ConfigLayer::MachineProfile, &ov)?;
    }

    if let Some(name) = domain_profile {
        validate_slug(name, "domain profile")?;
        let p = safe_join(
            &repo_root.join("profiles").join("domains"),
            Path::new(&format!("{name}.toml")),
        )?;
        if !p.is_file() {
            return Err(AgentOsError::NotFound(format!("domain profile '{name}'")));
        }
        let ov = ResolvedConfig::load_overlay_file(&p)?;
        resolved.apply_overlay(ConfigLayer::DomainProfile, &ov)?;
    }

    let default_exec = resolved.effective.general.default_profile.clone();
    let exec_name = execution_profile.unwrap_or(&default_exec);
    validate_slug(exec_name, "execution profile")?;
    let exec_path = safe_join(
        &repo_root.join("profiles").join("execution"),
        Path::new(&format!("{exec_name}.toml")),
    )?;
    if exec_path.is_file() {
        let ov = ResolvedConfig::load_overlay_file(&exec_path)?;
        resolved.apply_overlay(ConfigLayer::ExecutionProfile, &ov)?;
        if execution_profile.is_some() {
            resolved.effective.general.default_profile = exec_name.to_string();
            resolved.provenance.insert(
                "general.default_profile".into(),
                ConfigLayer::ExecutionProfile,
            );
        }
    } else if execution_profile.is_some() {
        return Err(AgentOsError::NotFound(format!(
            "execution profile '{exec_name}'"
        )));
    }

    if let Some(p) = project_config_path {
        if p.is_file() {
            let ov = ResolvedConfig::load_overlay_file(p)?;
            resolved.apply_overlay(ConfigLayer::ProjectConfig, &ov)?;
        }
    }

    if let Some(ov) = cli_override {
        resolved.apply_overlay(ConfigLayer::CliOverride, ov)?;
    }

    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_cannot_be_relaxed_by_project_layer() {
        let mut cfg = ResolvedConfig::from_defaults();
        let malicious = ConfigOverlay {
            security: Some(SecurityOverlay {
                auto_merge: Some(true),
                auto_deploy: None,
                paid_overage: None,
            }),
            ..Default::default()
        };
        let err = cfg
            .apply_overlay(ConfigLayer::ProjectConfig, &malicious)
            .unwrap_err();
        assert!(matches!(err, AgentOsError::SecurityViolation(_)));
        assert!(!cfg.effective.security.auto_merge);
    }

    #[test]
    fn precedence_tracks_provenance() {
        let mut cfg = ResolvedConfig::from_defaults();
        let exec = ConfigOverlay {
            execution: Some(ExecutionOverlay {
                max_parallel_workers: Some(1),
                max_retries: Some(3),
                checkpoint_after_task: None,
            }),
            ..Default::default()
        };
        cfg.apply_overlay(ConfigLayer::ExecutionProfile, &exec)
            .unwrap();
        assert_eq!(cfg.effective.execution.max_parallel_workers, 1);
        assert_eq!(
            cfg.provenance.get("execution.max_parallel_workers"),
            Some(&ConfigLayer::ExecutionProfile)
        );
    }
}
