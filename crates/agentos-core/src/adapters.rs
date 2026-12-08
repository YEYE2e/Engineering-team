use crate::error::{AgentOsError, Result};
use crate::tools::EXCLUDED_TOOL_IDS;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MANAGED_BLOCK_START: &str = "<!-- AGENTOS:BEGIN -->";
pub const MANAGED_BLOCK_END: &str = "<!-- AGENTOS:END -->";
pub const MAX_MANAGED_BLOCK_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImplementationStatus {
    Active,
    Partial,
    ReferenceOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    ManagedBlock,
    SeparateFile,
    DirectorySync,
    ReadOnlyReference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterTargetKind {
    SkillsDir,
    ManagedBlock,
    SeparateFile,
    ReferenceOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterTargetRoot {
    TargetHome,
    AgentosHome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterTarget {
    pub root: AdapterTargetRoot,
    pub path: String,
    pub source: String,
    pub kind: AdapterTargetKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterManifest {
    pub id: String,
    pub name: String,
    pub role: String,
    pub protocol: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub limitations: Vec<String>,
    #[serde(default)]
    pub config_paths: Vec<String>,
    pub implementation_status: ImplementationStatus,
    pub merge_strategy: MergeStrategy,
    pub compatibility: String,
    #[serde(default)]
    pub managed_files: Vec<String>,
    #[serde(default)]
    pub validation_rules: Vec<String>,
    #[serde(default)]
    pub restrictions: Vec<String>,
    #[serde(default)]
    pub targets: Vec<AdapterTarget>,
}

/// Loads all client adapter manifests from `repo_root/adapters/*/adapter.toml`.
pub fn load_adapters(repo_root: &Path) -> Result<Vec<AdapterManifest>> {
    let dir = repo_root.join("adapters");
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut manifests = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let manifest_path = entry.path().join("adapter.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let raw = std::fs::read_to_string(&manifest_path)?;
        let parsed: AdapterManifest = toml::from_str(&raw).map_err(|e| {
            AgentOsError::Config(format!("invalid {}: {e}", manifest_path.display()))
        })?;
        if EXCLUDED_TOOL_IDS.contains(&parsed.id.to_lowercase().as_str()) {
            return Err(AgentOsError::SecurityViolation(format!(
                "excluded client adapter '{}' cannot be loaded",
                parsed.id
            )));
        }
        manifests.push(parsed);
    }
    manifests.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(manifests)
}

/// Renders a controlled managed-block merge, preserving all user-authored text outside the
/// `<!-- AGENTOS:BEGIN -->` ... `<!-- AGENTOS:END -->` markers.
pub fn render_managed_block_merge(existing: Option<&str>, managed_body: &str) -> Result<String> {
    let trimmed_body = managed_body.trim();
    if trimmed_body.len() > MAX_MANAGED_BLOCK_BYTES {
        return Err(AgentOsError::Validation(format!(
            "managed instruction block exceeds {MAX_MANAGED_BLOCK_BYTES} bytes ({} bytes)",
            trimmed_body.len()
        )));
    }
    let block = format!("{MANAGED_BLOCK_START}\n{trimmed_body}\n{MANAGED_BLOCK_END}\n");

    let Some(curr) = existing else {
        return Ok(block);
    };

    let start_idx = curr.find(MANAGED_BLOCK_START);
    let end_idx = curr.find(MANAGED_BLOCK_END);

    match (start_idx, end_idx) {
        (Some(s), Some(e)) if s < e => {
            let after_end = e + MANAGED_BLOCK_END.len();
            let rest = curr[after_end..]
                .strip_prefix('\n')
                .unwrap_or(&curr[after_end..]);
            let mut out = String::with_capacity(curr.len() + block.len());
            out.push_str(&curr[..s]);
            out.push_str(&block);
            out.push_str(rest);
            Ok(out)
        }
        (None, None) => {
            let mut out = curr.to_string();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&block);
            Ok(out)
        }
        _ => Err(AgentOsError::SyncConflict(
            "malformed AGENTOS managed block marker in target file; manual repair required".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_block_preserves_personal_instructions_across_updates() {
        let personal = "# My Personal Instructions\n\nAlways use dark mode.\n";
        let v1 = render_managed_block_merge(Some(personal), "# AgentOS v1\n- Rule 1").unwrap();
        assert!(v1.starts_with(personal));
        assert!(v1.contains("<!-- AGENTOS:BEGIN -->"));
        assert!(v1.contains("# AgentOS v1"));

        let v2 = render_managed_block_merge(Some(&v1), "# AgentOS v2\n- Rule 2").unwrap();
        assert!(v2.starts_with(personal));
        assert!(!v2.contains("AgentOS v1"));
        assert!(v2.contains("AgentOS v2"));
        assert_eq!(v2.matches(MANAGED_BLOCK_START).count(), 1);
    }

    #[test]
    fn managed_block_rejects_malformed_markers() {
        let broken = "User text\n<!-- AGENTOS:BEGIN -->\nmissing end";
        let err = render_managed_block_merge(Some(broken), "new").unwrap_err();
        assert!(matches!(err, AgentOsError::SyncConflict(_)));
    }
}
