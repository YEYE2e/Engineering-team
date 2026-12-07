use crate::error::{AgentOsError, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileKind {
    Machine,
    Domain,
    Execution,
}

impl ProfileKind {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Machine => "machines",
            Self::Domain => "domains",
            Self::Execution => "execution",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileSummary {
    pub name: String,
    pub kind: ProfileKind,
    pub description: String,
    pub path: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawProfileFile {
    profile: Option<RawProfileMeta>,
    name: Option<String>,
    kind: Option<ProfileKind>,
    description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawProfileMeta {
    name: Option<String>,
    kind: Option<ProfileKind>,
    description: Option<String>,
}

/// Lists all available machine, domain, and execution profiles in the repository.
pub fn list_profiles(repo_root: &Path) -> Result<Vec<ProfileSummary>> {
    let mut out = Vec::new();
    for kind in [
        ProfileKind::Machine,
        ProfileKind::Domain,
        ProfileKind::Execution,
    ] {
        let dir = repo_root.join("profiles").join(kind.dir_name());
        if !dir.is_dir() {
            continue;
        }
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("toml"))
            .collect();
        entries.sort();

        for path in entries {
            let content = std::fs::read_to_string(&path)?;
            let raw: RawProfileFile = toml::from_str(&content).map_err(|e| {
                AgentOsError::Config(format!("invalid profile {}: {e}", path.display()))
            })?;
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let name = raw
                .profile
                .as_ref()
                .and_then(|p| p.name.clone())
                .or(raw.name)
                .unwrap_or(stem);
            let description = raw
                .profile
                .as_ref()
                .and_then(|p| p.description.clone())
                .or(raw.description)
                .unwrap_or_default();
            let resolved_kind = raw
                .profile
                .as_ref()
                .and_then(|p| p.kind)
                .or(raw.kind)
                .unwrap_or(kind);
            out.push(ProfileSummary {
                name,
                kind: resolved_kind,
                description,
                path: path.display().to_string(),
            });
        }
    }
    Ok(out)
}

/// Resolves a profile name across machine/domain/execution or within a specific kind.
pub fn find_profile(
    repo_root: &Path,
    name: &str,
    kind: Option<ProfileKind>,
) -> Result<ProfileSummary> {
    let all = list_profiles(repo_root)?;
    all.into_iter()
        .find(|p| p.name == name && kind.is_none_or(|k| p.kind == k))
        .ok_or_else(|| AgentOsError::NotFound(format!("profile '{name}'")))
}

/// Updates `.agentos/project.toml` in `project_dir` with selected profiles without modifying global config.
pub fn apply_project_profiles(
    repo_root: &Path,
    project_dir: &Path,
    machine: Option<&str>,
    domain: Option<&str>,
    execution: Option<&str>,
) -> Result<std::path::PathBuf> {
    if let Some(m) = machine {
        find_profile(repo_root, m, Some(ProfileKind::Machine))?;
    }
    if let Some(d) = domain {
        find_profile(repo_root, d, Some(ProfileKind::Domain))?;
    }
    if let Some(e) = execution {
        find_profile(repo_root, e, Some(ProfileKind::Execution))?;
    }

    let agentos_dir = project_dir.join(".agentos");
    std::fs::create_dir_all(&agentos_dir)?;
    let project_toml_path = agentos_dir.join("project.toml");

    let mut doc: toml::Value = if project_toml_path.is_file() {
        let raw = std::fs::read_to_string(&project_toml_path)?;
        toml::from_str(&raw).map_err(|e| {
            AgentOsError::Config(format!("invalid {}: {e}", project_toml_path.display()))
        })?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };

    let root_table = doc
        .as_table_mut()
        .ok_or_else(|| AgentOsError::Config("project.toml root must be a table".into()))?;
    let profiles_entry = root_table
        .entry("profiles")
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
    let profiles_table = profiles_entry
        .as_table_mut()
        .ok_or_else(|| AgentOsError::Config("[profiles] in project.toml must be a table".into()))?;

    if let Some(m) = machine {
        profiles_table.insert("machine".into(), toml::Value::String(m.to_string()));
    }
    if let Some(d) = domain {
        profiles_table.insert("domain".into(), toml::Value::String(d.to_string()));
    }
    if let Some(e) = execution {
        profiles_table.insert("execution".into(), toml::Value::String(e.to_string()));
    }

    let serialized = toml::to_string_pretty(&doc)
        .map_err(|e| AgentOsError::Config(format!("failed to serialize project.toml: {e}")))?;
    std::fs::write(&project_toml_path, serialized)?;
    Ok(project_toml_path)
}
