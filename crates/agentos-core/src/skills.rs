use crate::error::{AgentOsError, Result};
use crate::paths::is_symlink_or_reparse;
use crate::tools::EXCLUDED_TOOL_IDS;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const MAX_SKILL_BODY_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub category: String,
    pub path: PathBuf,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillValidationIssue {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillValidationReport {
    pub total_checked: usize,
    pub valid_count: usize,
    pub issues: Vec<SkillValidationIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillResource {
    pub skill_name: String,
    pub relative_path: PathBuf,
    pub source_path: PathBuf,
}

/// Discovers all `SKILL.md` files under `repo_root/skills/`.
pub fn discover_repo_skills(repo_root: &Path) -> Result<Vec<SkillInfo>> {
    let skills_root = repo_root.join("skills");
    if !skills_root.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_skill_files(&skills_root, &mut files)?;
    files.sort();

    let mut out = Vec::new();
    for path in files {
        let raw = std::fs::read_to_string(&path)?;
        let (name, description) = parse_frontmatter(&raw).unwrap_or_default();
        let category = path
            .strip_prefix(&skills_root)
            .ok()
            .and_then(|rel| rel.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_else(|| "general".into());
        out.push(SkillInfo {
            name: if name.is_empty() {
                path.parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                name
            },
            description,
            category,
            size_bytes: raw.len(),
            path,
        });
    }
    Ok(out)
}

/// Discovers full skill directory trees (`SKILL.md`, `references/`, `scripts/`, `assets/`, and
/// non-secret sibling resources), rejecting symlinks/junctions and credential-like filenames.
pub fn discover_skill_resources(repo_root: &Path) -> Result<Vec<SkillResource>> {
    let skills = discover_repo_skills(repo_root)?;
    let mut resources = Vec::new();
    for skill in skills {
        let Some(skill_dir) = skill.path.parent() else {
            continue;
        };
        collect_skill_tree(skill_dir, skill_dir, &skill.name, 0, &mut resources)?;
    }
    resources.sort_by(|a, b| {
        a.skill_name
            .cmp(&b.skill_name)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });
    Ok(resources)
}

fn collect_skill_tree(
    skill_root: &Path,
    dir: &Path,
    skill_name: &str,
    depth: usize,
    out: &mut Vec<SkillResource>,
) -> Result<()> {
    if depth > MAX_SKILL_WALK_DEPTH {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if is_symlink_or_reparse(&meta) {
            return Err(AgentOsError::PathSafety(format!(
                "refusing symlink or junction inside skill '{}': {}",
                skill_name,
                path.display()
            )));
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if is_secret_like_filename(&fname) {
            return Err(AgentOsError::SecurityViolation(format!(
                "refusing credential-like file inside skill '{}': {}",
                skill_name, fname
            )));
        }
        if meta.is_dir() {
            // At skill root, allow only authorized resource directories.
            if depth == 0 && !matches!(fname.as_str(), "references" | "scripts" | "assets") {
                continue;
            }
            collect_skill_tree(skill_root, &path, skill_name, depth + 1, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(skill_root)
                .map_err(|e| AgentOsError::PathSafety(e.to_string()))?
                .to_path_buf();
            out.push(SkillResource {
                skill_name: skill_name.to_string(),
                relative_path: rel,
                source_path: path,
            });
        }
    }
    Ok(())
}

fn is_secret_like_filename(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || lower == "auth.json"
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.contains("secret")
        || lower.contains("credential")
        || lower.contains("oauth")
}

/// Validates all skills in `repo_root/skills/` against Agent Skills rules.
pub fn validate_repo_skills(repo_root: &Path) -> Result<SkillValidationReport> {
    let skills = discover_repo_skills(repo_root)?;
    let mut issues = Vec::new();
    let mut seen_names = HashSet::new();

    for skill in &skills {
        let raw = std::fs::read_to_string(&skill.path)?;
        let parsed = parse_frontmatter(&raw);
        let dir_name = skill
            .path
            .parent()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();

        match parsed {
            None => {
                issues.push(SkillValidationIssue {
                    path: skill.path.clone(),
                    message: "missing or malformed YAML frontmatter (---)".into(),
                });
            }
            Some((name, desc)) => {
                if name.trim().is_empty() {
                    issues.push(SkillValidationIssue {
                        path: skill.path.clone(),
                        message: "frontmatter 'name' is empty".into(),
                    });
                } else if name != dir_name {
                    issues.push(SkillValidationIssue {
                        path: skill.path.clone(),
                        message: format!(
                            "frontmatter name '{name}' does not match directory '{dir_name}'"
                        ),
                    });
                }
                if desc.trim().is_empty() {
                    issues.push(SkillValidationIssue {
                        path: skill.path.clone(),
                        message: "frontmatter 'description' is empty".into(),
                    });
                }
                if !seen_names.insert(name.clone()) {
                    issues.push(SkillValidationIssue {
                        path: skill.path.clone(),
                        message: format!("duplicate skill name '{name}'"),
                    });
                }
            }
        }

        if skill.size_bytes > MAX_SKILL_BODY_BYTES {
            issues.push(SkillValidationIssue {
                path: skill.path.clone(),
                message: format!(
                    "skill exceeds progressive-disclosure size cap ({} > {MAX_SKILL_BODY_BYTES} bytes)",
                    skill.size_bytes
                ),
            });
        }

        let lower = raw.to_lowercase();
        for excluded in EXCLUDED_TOOL_IDS {
            if lower.contains(excluded) {
                issues.push(SkillValidationIssue {
                    path: skill.path.clone(),
                    message: format!("references excluded tool '{excluded}'"),
                });
            }
        }
    }

    let invalid_paths: HashSet<&PathBuf> = issues.iter().map(|i| &i.path).collect();
    let valid_count = skills
        .iter()
        .filter(|s| !invalid_paths.contains(&s.path))
        .count();

    Ok(SkillValidationReport {
        total_checked: skills.len(),
        valid_count,
        issues,
    })
}

const MAX_SKILL_WALK_DEPTH: usize = 8;

fn collect_skill_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    collect_skill_files_bounded(dir, 0, out)
}

fn collect_skill_files_bounded(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<()> {
    if depth > MAX_SKILL_WALK_DEPTH {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_skill_files_bounded(&path, depth + 1, out)?;
        } else if ft.is_file() && path.file_name().and_then(|s| s.to_str()) == Some("SKILL.md") {
            out.push(path);
        }
    }
    Ok(())
}

/// Parses `name` and `description` from leading YAML frontmatter (`--- ... ---`),
/// supporting single-line values as well as folded/literal multiline YAML scalars (`>`, `>-`, `|`, `|-`).
pub fn parse_frontmatter(content: &str) -> Option<(String, String)> {
    let normalized = content.replace("\r\n", "\n");
    let rest = normalized.strip_prefix("---\n")?;
    let end_idx = rest.find("\n---\n").or_else(|| rest.find("\n---"))?;
    let yaml_block = &rest[..end_idx];

    let lines: Vec<&str> = yaml_block.lines().collect();
    let mut name = String::new();
    let mut description = String::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if let Some(val) = trimmed.strip_prefix("name:") {
                name = val.trim().trim_matches('"').trim_matches('\'').to_string();
            } else if let Some(val) = trimmed.strip_prefix("description:") {
                let raw_val = val.trim();
                if matches!(raw_val, ">" | ">-" | ">+" | "|" | "|-" | "|+") {
                    let mut block_lines = Vec::new();
                    i += 1;
                    while i < lines.len() {
                        let next = lines[i];
                        if next.starts_with(' ') || next.starts_with('\t') || next.trim().is_empty()
                        {
                            let t = next.trim();
                            if !t.is_empty() {
                                block_lines.push(t);
                            }
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    description = block_lines.join(" ");
                    continue;
                } else {
                    description = raw_val.trim_matches('"').trim_matches('\'').to_string();
                }
            }
        }
        i += 1;
    }
    Some((name, description))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_skill_frontmatter() {
        let md = "---\nname: sample-skill\ndescription: Does something useful.\n---\n\n# Sample\n";
        let (name, desc) = parse_frontmatter(md).unwrap();
        assert_eq!(name, "sample-skill");
        assert_eq!(desc, "Does something useful.");
    }

    #[test]
    fn parses_multiline_folded_description() {
        let md = "---\nname: find-docs\ndescription: >-\n  Retrieves up-to-date documentation\n  for any library.\nlicense: MIT\n---\n\n# Find Docs\n";
        let (name, desc) = parse_frontmatter(md).unwrap();
        assert_eq!(name, "find-docs");
        assert_eq!(desc, "Retrieves up-to-date documentation for any library.");
    }
}
