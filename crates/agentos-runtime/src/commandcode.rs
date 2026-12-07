use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum CommandCodeError {
    #[error("Command Code binary not found (avoiding system32\\cmd.exe)")]
    BinaryNotFound,

    #[error("Command Code process error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Command Code authentication required (run `commandcode login`): {0}")]
    Unauthorized(String),

    #[error("Command Code timed out after {0}s")]
    Timeout(u64),

    #[error("Command Code exited with status {code}: {stderr}")]
    Failed { code: i32, stderr: String },
}

#[derive(Debug, Clone)]
pub struct CommandCodeConfig {
    pub binary_path: Option<PathBuf>,
    pub cwd: PathBuf,
    pub prompt: String,
    pub max_turns: u32,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission_mode: Option<String>,
    pub timeout: Duration,
}

impl Default for CommandCodeConfig {
    fn default() -> Self {
        Self {
            binary_path: None,
            cwd: PathBuf::from("."),
            prompt: String::new(),
            max_turns: 10,
            model: None,
            effort: None,
            permission_mode: Some("accept-edits".to_string()),
            timeout: Duration::from_secs(180),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandCodeRunResult {
    pub session_id: Option<String>,
    pub assistant_text: String,
    pub events_count: usize,
    pub exit_code: i32,
}

use crate::is_executable_file;

/// Safely locates the Command Code CLI binary without picking up `C:\Windows\System32\cmd.exe`.
pub fn find_commandcode_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("AGENTOS_COMMANDCODE_BIN") {
        let p = PathBuf::from(explicit);
        if is_executable_file(&p) && !is_windows_cmd_exe(&p) {
            return Some(p);
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &[
            "commandcode.cmd",
            "command-code.cmd",
            "cmdc.cmd",
            "commandcode.exe",
        ]
    } else {
        &["commandcode", "command-code", "cmd"]
    };

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for n in names {
                let candidate = dir.join(n);
                if is_executable_file(&candidate) && !is_windows_cmd_exe(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        for n in names {
            let candidate = Path::new(&appdata).join("npm").join(n);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let local_cmd = Path::new(&home).join(".local").join("bin").join("cmd");
        if is_executable_file(&local_cmd) && !is_windows_cmd_exe(&local_cmd) {
            return Some(local_cmd);
        }
    }

    None
}

fn is_windows_cmd_exe(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_lowercase();
    lower.ends_with(r"\system32\cmd.exe") || lower.ends_with(r"\syswow64\cmd.exe")
}

pub async fn commandcode_version() -> Result<String, CommandCodeError> {
    let bin = find_commandcode_binary().ok_or(CommandCodeError::BinaryNotFound)?;
    let fut = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .map_err(|_| CommandCodeError::Timeout(10))??;
    if !out.status.success() {
        return Err(CommandCodeError::Failed {
            code: out.status.code().unwrap_or(1),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub async fn commandcode_authenticated() -> Result<bool, CommandCodeError> {
    let bin = find_commandcode_binary().ok_or(CommandCodeError::BinaryNotFound)?;
    let fut = Command::new(bin)
        .arg("status")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(15), fut)
        .await
        .map_err(|_| CommandCodeError::Timeout(15))??;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    Ok(out.status.success()
        && combined.contains("authenticated")
        && !combined.contains("not authenticated"))
}

/// Runs Command Code in headless `-p` NDJSON mode with explicit turn cap, permission mode, and timeout.
pub async fn run_headless_config(
    config: &CommandCodeConfig,
) -> Result<CommandCodeRunResult, CommandCodeError> {
    let bin = match &config.binary_path {
        Some(p) => p.clone(),
        None => find_commandcode_binary().ok_or(CommandCodeError::BinaryNotFound)?,
    };

    let mut cmd = Command::new(bin);
    cmd.current_dir(&config.cwd)
        .args([
            "-p",
            &config.prompt,
            "--output-format",
            "json",
            "--max-turns",
            &config.max_turns.to_string(),
            "--skip-onboarding",
            "--no-auto-update",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    if let Some(ref m) = config.model {
        cmd.args(["--model", m]);
    }
    if let Some(ref eff) = config.effort {
        cmd.args(["--effort", eff]);
    }
    if let Some(ref pm) = config.permission_mode {
        cmd.args(["--permission-mode", pm]);
    }

    let out = tokio::time::timeout(config.timeout, cmd.output())
        .await
        .map_err(|_| CommandCodeError::Timeout(config.timeout.as_secs()))??;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let exit_code = out.status.code().unwrap_or(1);

    if !out.status.success() {
        let lower = format!("{stdout}\n{stderr}").to_lowercase();
        if lower.contains("not authenticated")
            || lower.contains("unauthorized")
            || lower.contains("401")
        {
            return Err(CommandCodeError::Unauthorized(stderr.trim().to_string()));
        }
        return Err(CommandCodeError::Failed {
            code: exit_code,
            stderr: stderr.trim().chars().take(400).collect(),
        });
    }

    let (session_id, assistant_text, events_count) = parse_commandcode_ndjson(&stdout);
    Ok(CommandCodeRunResult {
        session_id,
        assistant_text,
        events_count,
        exit_code,
    })
}

/// Convenience wrapper for headless execution.
pub async fn run_headless(
    prompt: &str,
    cwd: &Path,
    max_turns: u32,
    model: Option<&str>,
) -> Result<String, CommandCodeError> {
    let cfg = CommandCodeConfig {
        cwd: cwd.to_path_buf(),
        prompt: prompt.to_string(),
        max_turns,
        model: model.map(String::from),
        ..Default::default()
    };
    Ok(run_headless_config(&cfg).await?.assistant_text)
}

pub fn parse_commandcode_ndjson(stdout: &str) -> (Option<String>, String, usize) {
    let mut session_id: Option<String> = None;
    let mut final_text = String::new();
    let mut events_count = 0usize;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        events_count += 1;
        if session_id.is_none() {
            if let Some(sid) = val
                .get("session_id")
                .or_else(|| val.get("sessionId"))
                .and_then(Value::as_str)
            {
                session_id = Some(sid.to_string());
            }
        }
        if let Some(res) = val.get("result").and_then(Value::as_str) {
            final_text = res.to_string();
        }
    }
    if final_text.is_empty() {
        final_text = stdout.trim().to_string();
    }
    (session_id, final_text, events_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_system32_cmd_exe() {
        assert!(is_windows_cmd_exe(Path::new(
            r"C:\WINDOWS\system32\cmd.exe"
        )));
        assert!(!is_windows_cmd_exe(Path::new(
            r"C:\Users\u\AppData\Roaming\npm\commandcode.cmd"
        )));
    }

    #[test]
    fn parses_commandcode_ndjson_session_and_result() {
        let fixture = concat!(
            "{\"type\":\"system\",\"session_id\":\"cc-sess-42\"}\n",
            "{\"type\":\"assistant\",\"message\":\"working\"}\n",
            "{\"type\":\"result\",\"session_id\":\"cc-sess-42\",\"result\":\"Change verified\"}\n"
        );
        let (sid, text, count) = parse_commandcode_ndjson(fixture);
        assert_eq!(sid.as_deref(), Some("cc-sess-42"));
        assert_eq!(text, "Change verified");
        assert_eq!(count, 3);
    }
}
