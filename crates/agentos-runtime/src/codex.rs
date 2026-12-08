use crate::process::{
    collect_bounded_output, ProcessRunError, DEFAULT_MAX_STDERR_BYTES, DEFAULT_MAX_STDOUT_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::process::Command;
use tokio::sync::watch;

#[derive(Debug, Error)]
pub enum CodexError {
    #[error("Codex CLI binary not found on PATH")]
    BinaryNotFound,

    #[error("Codex process I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Codex invalid arguments: {0}")]
    InvalidArgs(String),

    #[error("Codex authentication required (run `codex login`): {0}")]
    Unauthorized(String),

    #[error("Codex execution timed out after {0}s")]
    Timeout(u64),

    #[error("Codex execution cancelled")]
    Cancelled,

    #[error("Codex returned invalid or incomplete output: {0}")]
    InvalidOutput(String),

    #[error("Codex exited with status {code}: {stderr}")]
    Failed { code: i32, stderr: String },
}

#[derive(Debug, Clone)]
pub struct CodexExecConfig {
    pub binary_path: Option<PathBuf>,
    pub cwd: PathBuf,
    pub prompt: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub sandbox: String,
    pub ephemeral: bool,
    pub skip_git_repo_check: bool,
    pub ignore_user_config: bool,
    pub timeout: Duration,
}

impl Default for CodexExecConfig {
    fn default() -> Self {
        Self {
            binary_path: None,
            cwd: PathBuf::from("."),
            prompt: String::new(),
            model: None,
            reasoning_effort: None,
            sandbox: "workspace-write".to_string(),
            ephemeral: false,
            skip_git_repo_check: false,
            ignore_user_config: false,
            timeout: Duration::from_secs(180),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexRunResult {
    pub session_id: Option<String>,
    pub assistant_text: String,
    pub events_count: usize,
    pub exit_code: i32,
}

use crate::is_executable_file;

pub fn find_codex_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("AGENTOS_CODEX_BIN") {
        let p = PathBuf::from(explicit);
        if is_executable_file(&p) {
            return Some(p);
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd", "codex"]
    } else {
        &["codex"]
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for n in names {
                let candidate = dir.join(n);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

pub async fn codex_version() -> Option<String> {
    let bin = find_codex_binary()?;
    let fut = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(5), fut)
        .await
        .ok()?
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

/// Verifies Codex local login status without extracting credentials (`codex login status` writes to stderr).
pub async fn codex_authenticated() -> Result<bool, CodexError> {
    let bin = find_codex_binary().ok_or(CodexError::BinaryNotFound)?;
    let fut = Command::new(bin)
        .args(["login", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .map_err(|_| CodexError::Timeout(10))??;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    Ok(out.status.success()
        && combined.contains("logged in")
        && !combined.contains("not logged in"))
}

/// Runs `codex exec --json` headlessly with sandbox, timeout, and structured JSONL parsing.
pub async fn run_exec(config: &CodexExecConfig) -> Result<CodexRunResult, CodexError> {
    run_exec_with_cancel(config, None).await
}

/// Runs `codex exec --json` headlessly with cancellation, bounded output, and strict JSONL verification.
pub async fn run_exec_with_cancel(
    config: &CodexExecConfig,
    cancel_rx: Option<&mut watch::Receiver<bool>>,
) -> Result<CodexRunResult, CodexError> {
    if config.prompt.trim().is_empty() || config.prompt.contains('\0') {
        return Err(CodexError::InvalidArgs(
            "prompt must be non-empty and contain no NUL bytes".into(),
        ));
    }
    if config.timeout.as_secs() == 0 {
        return Err(CodexError::InvalidArgs("timeout must be >= 1s".into()));
    }
    if !config.cwd.is_dir() {
        return Err(CodexError::InvalidArgs(format!(
            "cwd does not exist or is not a directory: {}",
            config.cwd.display()
        )));
    }

    let bin = match &config.binary_path {
        Some(p) => p.clone(),
        None => find_codex_binary().ok_or(CodexError::BinaryNotFound)?,
    };

    let mut cmd = Command::new(bin);
    cmd.arg("exec")
        .arg("--json")
        .arg("-C")
        .arg(&config.cwd)
        .args(["-s", &config.sandbox]);

    if let Some(ref model) = config.model {
        cmd.args(["-m", model]);
    }
    if let Some(ref effort) = config.reasoning_effort {
        cmd.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
    }
    if config.ephemeral {
        cmd.arg("--ephemeral");
    }
    if config.skip_git_repo_check {
        cmd.arg("--skip-git-repo-check");
    }
    if config.ignore_user_config {
        cmd.arg("--ignore-user-config");
    }
    cmd.arg(&config.prompt);

    let out = collect_bounded_output(
        &mut cmd,
        config.timeout,
        cancel_rx,
        DEFAULT_MAX_STDOUT_BYTES,
        DEFAULT_MAX_STDERR_BYTES,
    )
    .await
    .map_err(|e| match e {
        ProcessRunError::Io(io) => CodexError::Io(io),
        ProcessRunError::Timeout(s) => CodexError::Timeout(s),
        ProcessRunError::Cancelled => CodexError::Cancelled,
    })?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let exit_code = out.status.code().unwrap_or(1);

    if !out.status.success() {
        let lower = format!("{stdout}\n{stderr}").to_lowercase();
        if lower.contains("not logged in")
            || lower.contains("unauthorized")
            || lower.contains("401")
            || lower.contains("authentication")
        {
            return Err(CodexError::Unauthorized(stderr.trim().to_string()));
        }
        return Err(CodexError::Failed {
            code: exit_code,
            stderr: stderr.trim().chars().take(400).collect(),
        });
    }

    let parsed = parse_codex_jsonl_strict(&stdout);
    if let Some(err_msg) = parsed.terminal_error {
        let lower = err_msg.to_lowercase();
        if lower.contains("not logged in")
            || lower.contains("unauthorized")
            || lower.contains("401")
            || lower.contains("authentication")
        {
            return Err(CodexError::Unauthorized(err_msg));
        }
        return Err(CodexError::Failed {
            code: exit_code,
            stderr: err_msg,
        });
    }
    if parsed.events_count == 0 && parsed.invalid_lines > 0 {
        return Err(CodexError::InvalidOutput(format!(
            "{} non-JSON line(s) with 0 valid JSONL events",
            parsed.invalid_lines
        )));
    }
    if !parsed.has_completion && parsed.assistant_text.is_empty() {
        return Err(CodexError::InvalidOutput(
            "incomplete output: no completion event or agent_message".into(),
        ));
    }

    Ok(CodexRunResult {
        session_id: parsed.session_id,
        assistant_text: parsed.assistant_text,
        events_count: parsed.events_count,
        exit_code,
    })
}

struct ParsedCodexJsonl {
    session_id: Option<String>,
    assistant_text: String,
    events_count: usize,
    invalid_lines: usize,
    terminal_error: Option<String>,
    has_completion: bool,
}

fn parse_codex_jsonl_strict(stdout: &str) -> ParsedCodexJsonl {
    let mut session_id: Option<String> = None;
    let mut last_message = String::new();
    let mut events_count = 0usize;
    let mut invalid_lines = 0usize;
    let mut terminal_error: Option<String> = None;
    let mut has_completion = false;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            invalid_lines += 1;
            continue;
        };
        events_count += 1;

        if session_id.is_none() {
            if let Some(tid) = val
                .get("thread_id")
                .or_else(|| val.get("session_id"))
                .and_then(Value::as_str)
            {
                session_id = Some(tid.to_string());
            }
        }

        let ftype = val.get("type").and_then(Value::as_str).unwrap_or("");
        if ftype == "error" || ftype == "turn.failed" {
            let msg = val
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(Value::as_str)
                .or_else(|| val.get("message").and_then(Value::as_str))
                .unwrap_or("codex provider error");
            terminal_error = Some(msg.to_string());
        }
        if ftype == "turn.completed" {
            has_completion = true;
        }

        if ftype == "item.completed"
            && val.pointer("/item/type").and_then(Value::as_str) == Some("agent_message")
        {
            if let Some(txt) = val.pointer("/item/text").and_then(Value::as_str) {
                last_message = txt.to_string();
                has_completion = true;
            }
        } else if let Some(res) = val.get("result").and_then(Value::as_str) {
            last_message = res.to_string();
            has_completion = true;
        }
    }

    ParsedCodexJsonl {
        session_id,
        assistant_text: last_message,
        events_count,
        invalid_lines,
        terminal_error,
        has_completion,
    }
}

/// Parses `codex exec --json` JSONL events to extract thread/session ID and final agent message.
pub fn parse_codex_jsonl(stdout: &str) -> (Option<String>, String, usize) {
    let p = parse_codex_jsonl_strict(stdout);
    (p.session_id, p.assistant_text, p.events_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_jsonl_thread_and_agent_message() {
        let fixture = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"th_01abc\"}\n",
            "{\"type\":\"turn.started\"}\n",
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"i1\",\"type\":\"agent_message\",\"text\":\"Added add() and tests.\"}}\n",
            "{\"type\":\"turn.completed\"}\n"
        );
        let (sid, text, count) = parse_codex_jsonl(fixture);
        assert_eq!(sid.as_deref(), Some("th_01abc"));
        assert_eq!(text, "Added add() and tests.");
        assert_eq!(count, 4);
    }

    #[test]
    fn rejects_invalid_jsonl_and_turn_failed_event() {
        let bad = parse_codex_jsonl_strict("not json\n");
        assert_eq!(bad.events_count, 0);
        assert_eq!(bad.invalid_lines, 1);

        let err_evt = parse_codex_jsonl_strict(
            "{\"type\":\"thread.started\",\"thread_id\":\"th-1\"}\n{\"type\":\"turn.failed\",\"message\":\"unauthorized\"}\n",
        );
        assert_eq!(err_evt.terminal_error.as_deref(), Some("unauthorized"));
    }
}
