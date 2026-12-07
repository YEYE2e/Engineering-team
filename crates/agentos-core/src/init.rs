use crate::error::{AgentOsError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedProject {
    pub project_name: String,
    pub stacks: Vec<String>,
    pub build_command: String,
    pub test_command: String,
    pub suggested_domain: String,
    pub recommended_skills: Vec<String>,
    pub has_git: bool,
    pub has_graphify: bool,
    pub existing_agents_md: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitResult {
    pub detected: DetectedProject,
    pub created_files: Vec<PathBuf>,
    pub agents_md_action: String,
}

/// Inspects `project_dir` manifests and files (never guessing from folder name alone).
pub fn detect_project(project_dir: &Path) -> DetectedProject {
    let project_name = project_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .to_string();

    let mut stacks: Vec<String> = Vec::new();
    let mut build_cmds = Vec::new();
    let mut test_cmds = Vec::new();
    let mut skills = vec![
        "agent-optimization".to_string(),
        "context-management".to_string(),
    ];

    if project_dir.join("Cargo.toml").is_file() {
        stacks.push("Rust".into());
        build_cmds.push("cargo build");
        test_cmds.push("cargo test");
    }
    if project_dir.join("package.json").is_file() {
        stacks.push("Node.js/TypeScript".into());
        build_cmds.push("npm run build");
        test_cmds.push("npm test");
    }
    if project_dir.join("pyproject.toml").is_file()
        || project_dir.join("requirements.txt").is_file()
    {
        stacks.push("Python".into());
        build_cmds.push("uv sync");
        test_cmds.push("pytest");
    }
    if project_dir.join("go.mod").is_file() {
        stacks.push("Go".into());
        build_cmds.push("go build ./...");
        test_cmds.push("go test ./...");
    }
    if has_extension(project_dir, "csproj") || has_extension(project_dir, "sln") {
        stacks.push(".NET / C#".into());
        build_cmds.push("dotnet build");
        test_cmds.push("dotnet test");
        skills.push("aspnet-core".into());
    }

    let suggested_domain = if stacks.iter().any(|s| s.contains("Node.js"))
        && (project_dir.join("index.html").is_file() || project_dir.join("src/App.tsx").is_file())
    {
        "fullstack"
    } else if stacks.is_empty() {
        "research"
    } else {
        "backend"
    }
    .to_string();

    DetectedProject {
        project_name,
        stacks,
        build_command: if build_cmds.is_empty() {
            "echo \"configure build command\"".into()
        } else {
            build_cmds.join(" && ")
        },
        test_command: if test_cmds.is_empty() {
            "echo \"configure test command\"".into()
        } else {
            test_cmds.join(" && ")
        },
        suggested_domain,
        recommended_skills: skills,
        has_git: project_dir.join(".git").exists(),
        has_graphify: project_dir.join("graphify-out").is_dir(),
        existing_agents_md: project_dir.join("AGENTS.md").is_file(),
    }
}

/// Initializes `.agentos/` in `project_dir` without clobbering existing `AGENTS.md`.
pub fn init_project(project_dir: &Path, force_agents: bool) -> Result<InitResult> {
    let detected = detect_project(project_dir);
    let agentos_dir = project_dir.join(".agentos");
    let local_dir = agentos_dir.join("local");
    std::fs::create_dir_all(&local_dir)?;

    let mut created_files = Vec::new();

    let project_toml = agentos_dir.join("project.toml");
    if !project_toml.exists() {
        let mut root = toml::map::Map::new();

        let mut project_tbl = toml::map::Map::new();
        project_tbl.insert(
            "name".into(),
            toml::Value::String(detected.project_name.clone()),
        );
        project_tbl.insert(
            "stack".into(),
            toml::Value::Array(
                detected
                    .stacks
                    .iter()
                    .cloned()
                    .map(toml::Value::String)
                    .collect(),
            ),
        );
        project_tbl.insert(
            "build_command".into(),
            toml::Value::String(detected.build_command.clone()),
        );
        project_tbl.insert(
            "test_command".into(),
            toml::Value::String(detected.test_command.clone()),
        );
        root.insert("project".into(), toml::Value::Table(project_tbl));

        let mut profiles_tbl = toml::map::Map::new();
        profiles_tbl.insert(
            "domain".into(),
            toml::Value::String(detected.suggested_domain.clone()),
        );
        profiles_tbl.insert("execution".into(), toml::Value::String("balanced".into()));
        root.insert("profiles".into(), toml::Value::Table(profiles_tbl));

        let mut rec_tbl = toml::map::Map::new();
        rec_tbl.insert(
            "skills".into(),
            toml::Value::Array(
                detected
                    .recommended_skills
                    .iter()
                    .cloned()
                    .map(toml::Value::String)
                    .collect(),
            ),
        );
        root.insert("recommendations".into(), toml::Value::Table(rec_tbl));

        let mut sec_tbl = toml::map::Map::new();
        sec_tbl.insert("auto_merge".into(), toml::Value::Boolean(false));
        sec_tbl.insert("auto_deploy".into(), toml::Value::Boolean(false));
        sec_tbl.insert("paid_overage".into(), toml::Value::Boolean(false));
        root.insert("security".into(), toml::Value::Table(sec_tbl));

        let content = toml::to_string_pretty(&toml::Value::Table(root))
            .map_err(|e| AgentOsError::Config(format!("failed to serialize project.toml: {e}")))?;
        std::fs::write(&project_toml, content)?;
        created_files.push(project_toml);
    }

    let context_md = agentos_dir.join("context.md");
    if !context_md.exists() {
        let stack_str = if detected.stacks.is_empty() {
            "Unknown (update manually)".into()
        } else {
            detected.stacks.join(", ")
        };
        let content = format!(
            "# Project Context — {}\n\n- **Stack**: {}\n- **Git**: {}\n- **Graphify Graph**: {}\n\n## Verification Commands\n```bash\n{}\n{}\n```\n",
            detected.project_name,
            stack_str,
            detected.has_git,
            detected.has_graphify,
            detected.build_command,
            detected.test_command,
        );
        std::fs::write(&context_md, content)?;
        created_files.push(context_md);
    }

    let memory_md = agentos_dir.join("memory.md");
    if !memory_md.exists() {
        std::fs::write(
            &memory_md,
            format!(
                "# Project Memory — {}\n\nValidated decisions and architecture notes.\n",
                detected.project_name
            ),
        )?;
        created_files.push(memory_md);
    }

    let agents_md = project_dir.join("AGENTS.md");
    let agents_content = format!(
        "# {} — Agent Instructions\n\n- Read `.agentos/context.md` and `.agentos/project.toml` before making changes.\n- Build: `{}`\n- Test: `{}`\n- Never commit secrets or `.agentos/local/`.\n",
        detected.project_name, detected.build_command, detected.test_command
    );

    let agents_md_action = if !agents_md.exists() || force_agents {
        std::fs::write(&agents_md, agents_content)?;
        created_files.push(agents_md);
        "created".to_string()
    } else {
        let proposal = agentos_dir.join("AGENTS.proposal.md");
        std::fs::write(&proposal, agents_content)?;
        created_files.push(proposal);
        "preserved-existing-wrote-proposal".to_string()
    };

    Ok(InitResult {
        detected,
        created_files,
        agents_md_action,
    })
}

fn has_extension(dir: &Path, ext: &str) -> bool {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some(ext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn init_preserves_existing_agents_md() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), "# Existing Rules\n").unwrap();

        let res = init_project(tmp.path(), false).unwrap();
        assert_eq!(res.agents_md_action, "preserved-existing-wrote-proposal");
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            "# Existing Rules\n"
        );
        assert!(tmp.path().join(".agentos/AGENTS.proposal.md").is_file());
        assert!(res.detected.stacks.contains(&"Rust".to_string()));
    }
}
