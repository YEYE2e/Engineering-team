use crate::error::{AgentOsError, Result};
use directories::{BaseDirs, ProjectDirs};
use std::path::{Component, Path, PathBuf};

/// Resolved filesystem locations for AgentOS.
#[derive(Debug, Clone)]
pub struct AgentOsPaths {
    pub repo_root: PathBuf,
    pub agentos_home: PathBuf,
    pub target_home: PathBuf,
}

impl AgentOsPaths {
    /// Resolves paths using explicit CLI overrides, environment variables, or platform defaults.
    pub fn resolve(
        repo_override: Option<&Path>,
        home_override: Option<&Path>,
        target_home_override: Option<&Path>,
    ) -> Result<Self> {
        let repo_root = resolve_repo_root(repo_override)?;
        let agentos_home = resolve_agentos_home(home_override)?;
        let target_home = resolve_target_home(target_home_override)?;
        Ok(Self {
            repo_root,
            agentos_home,
            target_home,
        })
    }

    pub fn state_db_path(&self) -> PathBuf {
        self.agentos_home.join("state.db")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.agentos_home.join("backups")
    }

    pub fn user_config_path(&self) -> PathBuf {
        self.agentos_home.join("config.toml")
    }

    pub fn authorized_models_path(&self) -> PathBuf {
        self.agentos_home.join("authorized-models.toml")
    }
}

fn resolve_repo_root(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        if is_agentos_repo(p) {
            return Ok(p.to_path_buf());
        }
        return Err(AgentOsError::Config(format!(
            "explicit --repo path is not an AgentOS repository: {}",
            p.display()
        )));
    }
    if let Ok(env_repo) = std::env::var("AGENTOS_REPO") {
        let p = PathBuf::from(env_repo);
        if is_agentos_repo(&p) {
            return Ok(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = walk_up_for_repo(&cwd) {
            return Ok(found);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            if let Some(found) = walk_up_for_repo(parent) {
                return Ok(found);
            }
        }
    }
    Err(AgentOsError::Config(
        "could not locate AgentOS repository root (pass --repo or set AGENTOS_REPO)".into(),
    ))
}

fn walk_up_for_repo(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if is_agentos_repo(dir) {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

fn is_agentos_repo(dir: &Path) -> bool {
    dir.join("config").join("defaults.toml").is_file() && dir.join("bots").is_dir()
}

fn resolve_agentos_home(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    if let Ok(env_home) = std::env::var("AGENTOS_HOME") {
        if !env_home.trim().is_empty() {
            return Ok(PathBuf::from(env_home));
        }
    }
    if let Some(proj) = ProjectDirs::from("dev", "agentos", "AgentOS") {
        return Ok(proj.data_local_dir().to_path_buf());
    }
    BaseDirs::new()
        .map(|b| b.home_dir().join(".agentos"))
        .ok_or_else(|| AgentOsError::Config("unable to determine user home directory".into()))
}

fn resolve_target_home(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    if let Ok(env_target) = std::env::var("AGENTOS_TARGET_HOME") {
        if !env_target.trim().is_empty() {
            return Ok(PathBuf::from(env_target));
        }
    }
    BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .ok_or_else(|| AgentOsError::Config("unable to determine user home directory".into()))
}

/// Validates a slug identifier (profiles, tool IDs, session labels) to prevent path traversal.
pub fn validate_slug(slug: &str, kind: &str) -> Result<()> {
    if slug.is_empty()
        || slug.len() > 64
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || slug.starts_with('-')
    {
        return Err(AgentOsError::PathSafety(format!(
            "invalid {kind} identifier '{slug}': must match [A-Za-z0-9_][A-Za-z0-9_-]{{0,63}}"
        )));
    }
    Ok(())
}

/// Checks whether a path is a regular file and executable on Unix (or a file on Windows).
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Returns true if metadata represents a symlink or (on Windows) a reparse point / junction.
#[cfg(windows)]
pub fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

/// Returns true if metadata represents a symlink.
#[cfg(not(windows))]
pub fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Rejects paths whose leaf is a symlink or Windows reparse point/junction (including dangling symlinks).
pub fn ensure_not_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_reparse(&meta) => Err(AgentOsError::PathSafety(format!(
            "refusing symlink or reparse target: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AgentOsError::Io(e)),
    }
}

/// Validates that `target` is lexically and canonically inside `root`, with no symlinks or
/// Windows junctions in any ancestor or at the leaf.
pub fn ensure_path_within_root(root: &Path, target: &Path) -> Result<()> {
    for comp in target.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(AgentOsError::PathSafety(format!(
                "refusing parent traversal in: {}",
                target.display()
            )));
        }
    }
    let rel = target.strip_prefix(root).map_err(|_| {
        AgentOsError::PathSafety(format!(
            "path {} is outside allowed root {}",
            target.display(),
            root.display()
        ))
    })?;
    safe_join(root, rel)?;
    ensure_not_symlink(target)?;
    Ok(())
}

/// Safely joins `rel` onto `base`, preventing path traversal (`..`), absolute paths,
/// dangling symlinks, and symlink escapes in both existing and non-existent target paths.
pub fn safe_join(base: &Path, rel: &Path) -> Result<PathBuf> {
    if rel.is_absolute() {
        return Err(AgentOsError::PathSafety(format!(
            "refusing absolute relative path: {}",
            rel.display()
        )));
    }
    for comp in rel.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AgentOsError::PathSafety(format!(
                    "refusing path traversal in: {}",
                    rel.display()
                )));
            }
            Component::Normal(_) | Component::CurDir => {}
        }
    }

    let joined = base.join(rel);

    if base.exists() {
        let canon_base = std::fs::canonicalize(base)?;

        // Check every intermediate component for symlinks (even if leaf does not exist yet).
        let mut cursor = base.to_path_buf();
        for comp in rel.components() {
            if let Component::Normal(part) = comp {
                cursor.push(part);
                if let Ok(meta) = std::fs::symlink_metadata(&cursor) {
                    if is_symlink_or_reparse(&meta) {
                        return Err(AgentOsError::PathSafety(format!(
                            "refusing symlink or junction component in managed path: {}",
                            cursor.display()
                        )));
                    }
                }
            }
        }

        // Verify the deepest existing ancestor resolves inside `canon_base`.
        let mut ancestor = joined.as_path();
        loop {
            if ancestor.exists() {
                let canon_anc = std::fs::canonicalize(ancestor)?;
                if !canon_anc.starts_with(&canon_base) {
                    return Err(AgentOsError::PathSafety(format!(
                        "symlink escape outside base directory: {}",
                        joined.display()
                    )));
                }
                break;
            }
            match ancestor.parent() {
                Some(p) => ancestor = p,
                None => break,
            }
        }
    }

    Ok(joined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn safe_join_rejects_traversal_and_absolute() {
        let tmp = TempDir::new().unwrap();
        assert!(safe_join(tmp.path(), Path::new("../escape")).is_err());
        assert!(safe_join(tmp.path(), Path::new("a/../../escape")).is_err());
        #[cfg(windows)]
        assert!(safe_join(tmp.path(), Path::new(r"C:\Windows\System32")).is_err());
        #[cfg(unix)]
        assert!(safe_join(tmp.path(), Path::new("/etc/passwd")).is_err());
        assert!(safe_join(tmp.path(), Path::new("skills/global/SKILL.md")).is_ok());
    }

    #[test]
    fn validate_slug_rejects_traversal_and_symbols() {
        assert!(validate_slug("backend", "profile").is_ok());
        assert!(validate_slug("windows-work_1", "profile").is_ok());
        assert!(validate_slug("../evil", "profile").is_err());
        assert!(validate_slug("a/b", "profile").is_err());
        assert!(validate_slug("", "profile").is_err());
        assert!(validate_slug("-leading-dash", "profile").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn safe_join_rejects_symlink_ancestor_for_nonexistent_leaf() {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path().join("base");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, base.join("link")).unwrap();
        let err = safe_join(&base, Path::new("link/new_file.md")).unwrap_err();
        assert!(matches!(err, AgentOsError::PathSafety(_)));
    }

    #[cfg(windows)]
    #[test]
    fn safe_join_and_root_check_reject_windows_junction() {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path().join("base");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let link = base.join("junc");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(status.status.success(), "mklink /J failed: {:?}", status);

        let err = safe_join(&base, Path::new("junc/new_file.md")).unwrap_err();
        assert!(matches!(err, AgentOsError::PathSafety(_)));
        let err2 = ensure_path_within_root(&base, &link.join("new_file.md")).unwrap_err();
        assert!(matches!(err2, AgentOsError::PathSafety(_)));
    }
}
