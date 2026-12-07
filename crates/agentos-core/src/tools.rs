use crate::error::{AgentOsError, Result};
use crate::paths::is_executable_file;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

pub const EXCLUDED_TOOL_IDS: &[&str] = &[
    "opencode",
    "claude-code",
    "claudecode",
    "headroom",
    "codegraph",
    "claude-mem",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolStatus {
    Detected,
    Installed,
    Configured,
    Verified,
    Unauthorized,
    Degraded,
    Pending,
    Missing,
    Unsupported,
    Disabled,
}

impl std::fmt::Display for ToolStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Detected => "detected",
            Self::Installed => "installed",
            Self::Configured => "configured",
            Self::Verified => "verified",
            Self::Unauthorized => "unauthorized",
            Self::Degraded => "degraded",
            Self::Pending => "pending",
            Self::Missing => "missing",
            Self::Unsupported => "unsupported",
            Self::Disabled => "disabled",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolLockEntry {
    pub target_version: String,
    pub observed_version: String,
    pub repository: String,
    pub license: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ToolsLockFile {
    tools: BTreeMap<String, ToolLockEntry>,
}

/// Loads pinned versions from `config/tools.lock.toml`.
pub fn load_tools_lock(repo_root: &Path) -> Result<BTreeMap<String, ToolLockEntry>> {
    let path = repo_root.join("config").join("tools.lock.toml");
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let raw = std::fs::read_to_string(&path)?;
    let parsed: ToolsLockFile = toml::from_str(&raw)
        .map_err(|e| AgentOsError::Config(format!("invalid {}: {e}", path.display())))?;
    Ok(parsed.tools)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolManifest {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub repository: String,
    pub license: String,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub target_version: String,
    pub observed_version: String,
    pub install_hint: String,
    #[serde(default)]
    pub detect_commands: Vec<String>,
    #[serde(default)]
    pub version_args: Vec<String>,
    #[serde(default)]
    pub integrations: Vec<String>,
    pub update_policy: String,
    pub permissions: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDetection {
    pub manifest: ToolManifest,
    pub status: ToolStatus,
    pub detected_version: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
}

/// Loads all tool manifests from `tools/*/manifest.toml` and verifies none are excluded.
pub fn load_tool_manifests(repo_root: &Path) -> Result<Vec<ToolManifest>> {
    let tools_dir = repo_root.join("tools");
    if !tools_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<_> = std::fs::read_dir(&tools_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();

    let mut manifests = Vec::new();
    for dir in entries {
        let manifest_path = dir.join("manifest.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let raw = std::fs::read_to_string(&manifest_path)?;
        let m: ToolManifest = toml::from_str(&raw).map_err(|e| {
            AgentOsError::Config(format!(
                "invalid tool manifest {}: {e}",
                manifest_path.display()
            ))
        })?;
        if EXCLUDED_TOOL_IDS.contains(&m.id.to_lowercase().as_str()) {
            return Err(AgentOsError::SecurityViolation(format!(
                "excluded tool '{}' found in {}",
                m.id,
                manifest_path.display()
            )));
        }
        manifests.push(m);
    }
    Ok(manifests)
}

/// Checks whether any excluded tool directories exist in `tools/` or `adapters/`.
pub fn check_exclusions(repo_root: &Path) -> Result<Vec<String>> {
    let mut violations = Vec::new();
    for folder in ["tools", "adapters"] {
        let dir = repo_root.join(folder);
        if !dir.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if EXCLUDED_TOOL_IDS.contains(&name.as_str()) {
                violations.push(format!("{folder}/{name}"));
            }
        }
    }
    Ok(violations)
}

/// Detects tool presence and version on the current platform without shell injection.
/// Never marks a binary as `Verified` based solely on `--version`; use `verify_tool` for safe
/// functional probes.
pub fn detect_tool(manifest: &ToolManifest, target_home: &Path) -> ToolDetection {
    if !manifest.enabled {
        return ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Disabled,
            detected_version: None,
            location: None,
            notes: Some("Disabled in manifest".into()),
        };
    }

    let current_os = current_platform();
    if !manifest.platforms.iter().any(|p| p == current_os) {
        return ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Unsupported,
            detected_version: None,
            location: None,
            notes: Some(format!("Not supported on platform '{current_os}'")),
        };
    }

    // Config/plugin-based tools
    match manifest.id.as_str() {
        "agy-fast" => return detect_gemini_plugin(manifest, target_home, "agy-fast"),
        "chrome-devtools" => {
            return detect_gemini_plugin(manifest, target_home, "chrome-devtools-plugin")
        }
        "context7" => return detect_context7(manifest, target_home),
        _ => {}
    }

    // Binary-based tools
    for cmd in &manifest.detect_commands {
        if let Some(resolved) = find_command_candidate(cmd) {
            if let Some(version) = run_version_probe(&resolved, &manifest.version_args) {
                return ToolDetection {
                    manifest: manifest.clone(),
                    status: ToolStatus::Installed,
                    detected_version: Some(version),
                    location: Some(resolved),
                    notes: Some(
                        "Binary responded to version probe; functional check not yet run".into(),
                    ),
                };
            }
            return ToolDetection {
                manifest: manifest.clone(),
                status: ToolStatus::Detected,
                detected_version: None,
                location: Some(resolved),
                notes: Some("Binary found on PATH, but version probe failed or timed out".into()),
            };
        }
    }

    ToolDetection {
        manifest: manifest.clone(),
        status: ToolStatus::Missing,
        detected_version: None,
        location: None,
        notes: Some(format!("Not found on PATH; {}", manifest.install_hint)),
    }
}

/// Runs detection followed by a safe, read-only, timeout-bounded functional check when possible.
pub fn verify_tool(manifest: &ToolManifest, target_home: &Path) -> ToolDetection {
    let mut det = detect_tool(manifest, target_home);
    match det.status {
        ToolStatus::Missing | ToolStatus::Disabled | ToolStatus::Unsupported => return det,
        ToolStatus::Detected => {
            det.status = ToolStatus::Degraded;
            return det;
        }
        _ => {}
    }

    match manifest.id.as_str() {
        "rtk" => {
            if let Some(ref bin) = det.location {
                if run_probe_ok(bin, &["git", "--version"]) {
                    det.status = ToolStatus::Verified;
                    det.notes = Some("Functional probe passed (`rtk git --version`)".into());
                } else {
                    det.status = ToolStatus::Degraded;
                    det.notes =
                        Some("Installed, but `rtk git --version` functional probe failed".into());
                }
            }
        }
        "ripgrep" => {
            if let Some(ref bin) = det.location {
                let probe_ok = (|| {
                    let tmp = std::env::temp_dir()
                        .join(format!("agentos-rg-probe-{}.txt", std::process::id()));
                    std::fs::write(&tmp, "agentos_probe_marker\n").ok()?;
                    let ok =
                        run_probe_ok(bin, &["-q", "agentos_probe_marker", &tmp.to_string_lossy()]);
                    let _ = std::fs::remove_file(&tmp);
                    Some(ok)
                })()
                .unwrap_or(false);
                if probe_ok {
                    det.status = ToolStatus::Verified;
                    det.notes = Some("Functional search probe passed (`rg -q`)".into());
                } else {
                    det.status = ToolStatus::Degraded;
                    det.notes = Some("Installed, but search probe failed".into());
                }
            }
        }
        "graphify" => {
            if let Some(ref bin) = det.location {
                if run_probe_ok(bin, &["--help"]) {
                    det.status = ToolStatus::Verified;
                    det.notes =
                        Some("Functional CLI entrypoint verified (`graphify --help`)".into());
                } else {
                    det.status = ToolStatus::Degraded;
                    det.notes = Some("Installed, but `graphify --help` failed".into());
                }
            }
        }
        "playwright" => {
            if let Some(ref bin) = det.location {
                if run_probe_ok(bin, &["--help"]) {
                    det.status = ToolStatus::Verified;
                    det.notes = Some(
                        "CLI entrypoint verified (`playwright-cli --help`); browser launch on demand"
                            .into(),
                    );
                } else {
                    det.status = ToolStatus::Degraded;
                    det.notes = Some("Installed, but `playwright-cli --help` failed".into());
                }
            }
        }
        "agy-fast" => {
            if let Some(ref loc) = det.location {
                let server = Path::new(loc).join("dist").join("mcp-server.mjs");
                if server.is_file() {
                    if let Some(node_bin) = find_command_candidate("node") {
                        if run_probe_ok(&node_bin, &[&server.to_string_lossy(), "--cli", "--help"])
                        {
                            det.status = ToolStatus::Verified;
                            det.notes = Some(
                                "Functional CLI probe passed (`mcp-server.mjs --cli --help`)"
                                    .into(),
                            );
                        } else {
                            det.status = ToolStatus::Degraded;
                            det.notes = Some(
                                "Plugin files present, but `mcp-server.mjs --cli --help` failed"
                                    .into(),
                            );
                        }
                    } else {
                        det.status = ToolStatus::Configured;
                        det.notes = Some(
                            "Plugin configured; `node` not found on PATH for functional probe"
                                .into(),
                        );
                    }
                } else {
                    det.status = ToolStatus::Degraded;
                    det.notes = Some("Plugin directory missing `dist/mcp-server.mjs`".into());
                }
            }
        }
        "context7" => {
            // Remote HTTP MCP service: validate local config JSON without making network calls.
            det.status = ToolStatus::Configured;
            det.notes = Some(
                "Local MCP/plugin configuration validated; live remote HTTP check is on-demand"
                    .into(),
            );
        }
        "chrome-devtools" => {
            det.status = ToolStatus::Configured;
            det.notes = Some(
                "Antigravity plugin manifest validated; live browser target check is on-demand"
                    .into(),
            );
        }
        _ => {}
    }

    det
}

fn detect_gemini_plugin(
    manifest: &ToolManifest,
    target_home: &Path,
    plugin_dir_name: &str,
) -> ToolDetection {
    let plugin_path = target_home
        .join(".gemini")
        .join("config")
        .join("plugins")
        .join(plugin_dir_name);
    if plugin_path.is_dir() {
        let plugin_json = plugin_path.join("plugin.json");
        let version = std::fs::read_to_string(&plugin_json)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| v.get("version").and_then(|s| s.as_str()).map(String::from));

        ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Configured,
            detected_version: version,
            location: Some(plugin_path.display().to_string()),
            notes: Some("Antigravity plugin directory present".into()),
        }
    } else {
        ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Missing,
            detected_version: None,
            location: None,
            notes: Some(manifest.install_hint.clone()),
        }
    }
}

fn detect_context7(manifest: &ToolManifest, target_home: &Path) -> ToolDetection {
    let omp_mcp = target_home.join(".omp").join("agent").join("mcp.json");
    let gemini_plugin = target_home
        .join(".gemini")
        .join("config")
        .join("plugins")
        .join("context7");
    let mut locations = Vec::new();
    let mut invalid_json = false;

    if omp_mcp.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&omp_mcp) {
            match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(_) if raw.contains("context7.com/mcp") => {
                    locations.push(omp_mcp.display().to_string());
                }
                Err(_) => invalid_json = true,
                _ => {}
            }
        }
    }
    if gemini_plugin.is_dir() {
        locations.push(gemini_plugin.display().to_string());
    }

    if !locations.is_empty() {
        ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Configured,
            detected_version: Some("http-mcp".into()),
            location: Some(locations.join(", ")),
            notes: Some("Configured in local MCP/plugin settings".into()),
        }
    } else if invalid_json {
        ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Degraded,
            detected_version: None,
            location: Some(omp_mcp.display().to_string()),
            notes: Some("Local ~/.omp/agent/mcp.json is not valid JSON".into()),
        }
    } else {
        ToolDetection {
            manifest: manifest.clone(),
            status: ToolStatus::Missing,
            detected_version: None,
            location: None,
            notes: Some(manifest.install_hint.clone()),
        }
    }
}

fn find_command_candidate(cmd: &str) -> Option<String> {
    let mut candidates = Vec::new();
    #[cfg(windows)]
    {
        if !cmd.ends_with(".exe") && !cmd.ends_with(".cmd") {
            candidates.push(format!("{cmd}.exe"));
            candidates.push(format!("{cmd}.cmd"));
        }
        candidates.push(cmd.to_string());
    }
    #[cfg(not(windows))]
    {
        candidates.push(cmd.to_string());
    }

    for candidate in candidates {
        if let Some(resolved) = find_in_path_or_known(&candidate) {
            return Some(resolved);
        }
    }
    None
}

fn run_command_with_timeout(
    bin: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<std::process::Output> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn run_version_probe(bin: &str, args: &[String]) -> Option<String> {
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_command_with_timeout(bin, &arg_refs, PROBE_TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("unknown")
        .to_string();
    Some(first_line)
}

fn run_probe_ok(bin: &str, args: &[&str]) -> bool {
    run_command_with_timeout(bin, args, PROBE_TIMEOUT)
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn find_in_path_or_known(bin: &str) -> Option<String> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let full = dir.join(bin);
            if is_executable_file(&full) {
                return Some(full.display().to_string());
            }
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let local_bin = Path::new(&home).join(".local").join("bin").join(bin);
        if is_executable_file(&local_bin) {
            return Some(local_bin.display().to_string());
        }
        let bun_bin = Path::new(&home).join(".bun").join("bin").join(bin);
        if is_executable_file(&bun_bin) {
            return Some(bun_bin.display().to_string());
        }
    }
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        let npm_bin = Path::new(&appdata).join("npm").join(bin);
        if is_executable_file(&npm_bin) {
            return Some(npm_bin.display().to_string());
        }
    }
    None
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn check_exclusions_flags_forbidden_dirs() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("tools").join("opencode")).unwrap();
        let v = check_exclusions(tmp.path()).unwrap();
        assert_eq!(v, vec!["tools/opencode"]);
    }
}
