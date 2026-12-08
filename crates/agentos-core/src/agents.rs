use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSpec {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub shared_policies: Vec<String>,
    pub path: PathBuf,
}

/// Discovers and parses all preserved bot definitions in `bots/*.md`.
pub fn list_agents(repo_root: &Path) -> Result<Vec<AgentSpec>> {
    let bots_dir = repo_root.join("bots");
    if !bots_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<_> = std::fs::read_dir(&bots_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    files.sort();

    let mut out = Vec::new();
    for path in files {
        let raw = std::fs::read_to_string(&path)?;
        let slug = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();

        let title = raw
            .lines()
            .find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string()))
            .unwrap_or_else(|| slug.clone());

        let summary = raw
            .lines()
            .skip_while(|l| !l.starts_with("# "))
            .skip(1)
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .unwrap_or_default()
            .to_string();

        let mut shared_policies = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("- `shared/") {
                if let Some(name) = rest.strip_suffix(".md`") {
                    shared_policies.push(name.to_string());
                }
            }
        }

        out.push(AgentSpec {
            slug,
            title,
            summary,
            shared_policies,
            path,
        });
    }
    Ok(out)
}
