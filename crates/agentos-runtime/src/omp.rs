use crate::frame::{
    encode_jsonl, validate_utf8_line, FrameError, OmpFrameDecoder, DEFAULT_MAX_FRAME_BYTES,
    DEFAULT_MAX_REASSEMBLED_BYTES,
};
use crate::process::{configure_process_group, kill_process_tree};
use crate::{DiscoveredModel, ModelAccessState, RunEvent, RunResult};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, watch};

const MAX_STDERR_BUFFER_BYTES: usize = 8 * 1024;
pub const OMP_READ_ONLY_TOOLS: &[&str] = &["read", "grep", "glob"];

#[derive(Debug, Error)]
pub enum OmpError {
    #[error("omp binary not found on PATH or ~/.bun/bin")]
    BinaryNotFound,

    #[error("omp process I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("omp frame error: {0}")]
    Frame(#[from] FrameError),

    #[error("omp authentication failed: {0}")]
    AuthFailed(String),

    #[error("omp RPC command '{command}' failed: {message}")]
    RpcCommand { command: String, message: String },

    #[error("omp RPC handshake failed: {0}")]
    Handshake(String),

    #[error("omp RPC closed stdout unexpectedly{stderr_hint}")]
    UnexpectedEof { stderr_hint: String },

    #[error("omp operation timed out after {0}s")]
    Timeout(u64),

    #[error("omp operation cancelled")]
    Cancelled,

    #[error("omp execution policy violation: {0}")]
    PolicyViolation(String),
}

#[derive(Debug, Clone, Default)]
pub struct OmpLaunchConfig {
    pub binary_path: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub minimal_config: Option<PathBuf>,
    pub session_id: Option<String>,
    pub session_dir: Option<PathBuf>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub max_time: Option<String>,
    pub max_cost: Option<f64>,
    pub minimal_flags: bool,
    pub no_session: bool,
    pub read_only: bool,
    pub allowed_tools: Option<Vec<String>>,
    pub approval_mode: Option<String>,
    pub no_pty: bool,
}

/// Validates and builds CLI arguments for `omp --mode rpc` while enforcing `read_only`
/// tool restrictions and ensuring `--minimal` never disables policy rules.
pub fn build_omp_args(config: &OmpLaunchConfig) -> Result<Vec<String>, OmpError> {
    let mut args = vec![
        "--mode".to_string(),
        "rpc".to_string(),
        "--no-ui".to_string(),
    ];

    if let Some(cfg) = &config.minimal_config {
        args.push("--config".to_string());
        args.push(cfg.to_string_lossy().to_string());
    }
    if let Some(sid) = &config.session_id {
        args.push("--session-id".to_string());
        args.push(sid.clone());
    }
    if let Some(sdir) = &config.session_dir {
        args.push("--session-dir".to_string());
        args.push(sdir.to_string_lossy().to_string());
    }
    if let Some(model) = &config.model {
        args.push("--model".to_string());
        args.push(model.clone());
    }
    if let Some(thinking) = &config.thinking {
        args.push("--thinking".to_string());
        args.push(thinking.clone());
    }
    if let Some(max_time) = &config.max_time {
        args.push("--max-time".to_string());
        args.push(max_time.clone());
    }
    if let Some(max_cost) = config.max_cost {
        args.push("--max-cost".to_string());
        args.push(max_cost.to_string());
    }
    if config.minimal_flags {
        // Deliberately omit `--no-rules` so `--minimal` never disables policy rules.
        args.extend([
            "--no-lsp".to_string(),
            "--no-extensions".to_string(),
            "--no-title".to_string(),
        ]);
    }
    if config.no_session {
        args.push("--no-session".to_string());
    }

    if config.read_only {
        let allowed: Vec<String> = match &config.allowed_tools {
            Some(list) => list.clone(),
            None => OMP_READ_ONLY_TOOLS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        };
        if allowed.is_empty() {
            return Err(OmpError::PolicyViolation(
                "read-only OMP execution requires a non-empty read-only tool allowlist".into(),
            ));
        }
        for tool in &allowed {
            if !OMP_READ_ONLY_TOOLS.contains(&tool.as_str()) {
                return Err(OmpError::PolicyViolation(format!(
                    "tool '{tool}' is not permitted in read-only OMP mode"
                )));
            }
        }
        // Placed after `--config` so CLI flags override `tools.approvalMode` in minimal-config.yml.
        args.push("--no-tools".to_string());
        args.push("--tools".to_string());
        args.push(allowed.join(","));
        args.push("--no-pty".to_string());
        args.push("--approval-mode".to_string());
        args.push("always-ask".to_string());
    } else {
        if let Some(tools) = &config.allowed_tools {
            if !tools.is_empty() {
                args.push("--tools".to_string());
                args.push(tools.join(","));
            }
        }
        if config.no_pty {
            args.push("--no-pty".to_string());
        }
        if let Some(mode) = &config.approval_mode {
            args.push("--approval-mode".to_string());
            args.push(mode.clone());
        }
    }

    Ok(args)
}

#[derive(Debug, Clone)]
pub struct OmpReadyInfo {
    pub protocol_version: u64,
    pub supported_versions: Vec<u64>,
    pub max_frame_bytes: usize,
    pub max_reassembled_bytes: usize,
}

use crate::is_executable_file;

/// Discovers the `omp` executable on the current machine.
pub fn find_omp_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("AGENTOS_OMP_BIN") {
        let p = PathBuf::from(explicit);
        if is_executable_file(&p) {
            return Some(p);
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &["omp.exe", "omp.cmd", "omp"]
    } else {
        &["omp"]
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

    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        for n in names {
            let bun_bin = Path::new(&home).join(".bun").join("bin").join(n);
            if is_executable_file(&bun_bin) {
                return Some(bun_bin);
            }
        }
    }

    None
}

/// Queries `omp --version`.
pub async fn omp_version() -> Result<String, OmpError> {
    let bin = find_omp_binary().ok_or(OmpError::BinaryNotFound)?;
    let out = Command::new(bin).arg("--version").output().await?;
    if !out.status.success() {
        return Err(OmpError::Handshake("omp --version exited non-zero".into()));
    }
    let line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("unknown")
        .trim()
        .to_string();
    Ok(line)
}

/// Queries `omp usage accounts` to list authenticated provider names (never returns emails/tokens).
pub async fn authorized_providers() -> HashSet<String> {
    let Some(bin) = find_omp_binary() else {
        return HashSet::new();
    };
    let Ok(out) = Command::new(bin).args(["usage", "accounts"]).output().await else {
        return HashSet::new();
    };
    if !out.status.success() {
        return HashSet::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut providers = HashSet::new();
    for line in text.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.contains(':') {
                providers.insert(trimmed.to_string());
            }
        }
    }
    providers
}

/// Queries `omp models --json` and annotates models whose provider is locally authenticated.
pub async fn list_models(provider_filter: Option<&str>) -> Result<Vec<DiscoveredModel>, OmpError> {
    let bin = find_omp_binary().ok_or(OmpError::BinaryNotFound)?;
    let mut cmd = Command::new(bin);
    cmd.arg("models");
    if let Some(p) = provider_filter {
        cmd.arg(p);
    }
    cmd.arg("--json");

    let out = cmd.output().await?;
    if !out.status.success() {
        return Err(OmpError::Handshake("omp models --json failed".into()));
    }

    let auth_providers = authorized_providers().await;
    parse_omp_models_json(&out.stdout, &auth_providers)
}

/// Parses `omp models --json` output. Authentication of the parent provider yields
/// `ModelAccessState::ProviderAuthenticated`, never model-level `Authorized` or `Verified`.
pub fn parse_omp_models_json(
    stdout: &[u8],
    auth_providers: &HashSet<String>,
) -> Result<Vec<DiscoveredModel>, OmpError> {
    let parsed: Value = serde_json::from_slice(stdout)
        .map_err(|e| OmpError::Handshake(format!("invalid models json: {e}")))?;

    let arr = parsed
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut models = Vec::with_capacity(arr.len());
    for m in arr {
        let provider = m
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let id = m
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let selector = m
            .get("selector")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("{provider}/{id}"));
        let name = m
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&id)
            .to_string();
        let context_window = m.get("contextWindow").and_then(Value::as_u64);
        let access_state = if auth_providers.contains(&provider) {
            ModelAccessState::ProviderAuthenticated
        } else {
            ModelAccessState::Discovered
        };
        models.push(DiscoveredModel {
            provider,
            id,
            selector,
            name,
            context_window,
            access_state,
        });
    }
    Ok(models)
}

/// Async stdio RPC client for `omp --mode rpc`.
pub struct OmpRpcClient {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    decoder: OmpFrameDecoder,
    pub ready: OmpReadyInfo,
    next_id: u64,
}

impl OmpRpcClient {
    /// Spawns `omp --mode rpc`, waits for `ready`, and negotiates protocol v2 when supported.
    pub async fn spawn(
        config: &OmpLaunchConfig,
        startup_timeout: Duration,
    ) -> Result<Self, OmpError> {
        let bin = match &config.binary_path {
            Some(p) => p.clone(),
            None => find_omp_binary().ok_or(OmpError::BinaryNotFound)?,
        };

        let launch_args = build_omp_args(config)?;
        let mut cmd = Command::new(bin);
        cmd.args(&launch_args);
        if let Some(cwd) = &config.cwd {
            cmd.current_dir(cwd);
        }

        configure_process_group(&mut cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| OmpError::Handshake("failed to capture child stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| OmpError::Handshake("failed to capture child stdout".into()))?;
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let buf_ref = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut chunk = [0u8; 1024];
                while let Ok(n) = stderr.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut guard) = buf_ref.lock() {
                        guard.extend_from_slice(&chunk[..n]);
                        if guard.len() > MAX_STDERR_BUFFER_BYTES {
                            let excess = guard.len() - MAX_STDERR_BUFFER_BYTES;
                            guard.drain(..excess);
                        }
                    }
                }
            });
        }

        let mut client = Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            stderr_tail,
            decoder: OmpFrameDecoder::default(),
            ready: OmpReadyInfo {
                protocol_version: 1,
                supported_versions: vec![1],
                max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
                max_reassembled_bytes: DEFAULT_MAX_REASSEMBLED_BYTES,
            },
            next_id: 1,
        };

        client.wait_for_ready(startup_timeout).await?;

        if client.ready.supported_versions.contains(&2) {
            match client
                .call_command(
                    "negotiate_protocol",
                    json!({ "protocolVersion": 2 }),
                    Duration::from_secs(10),
                )
                .await
            {
                Ok(resp) if resp.get("success").and_then(Value::as_bool) == Some(true) => {
                    client.decoder.set_v2_enabled(true);
                    client.ready.protocol_version = 2;
                }
                // Graceful fallback to v1 if server explicitly rejects v2 negotiation
                Ok(_) | Err(OmpError::RpcCommand { .. }) => {
                    client.decoder.set_v2_enabled(false);
                    client.ready.protocol_version = 1;
                }
                Err(e) => return Err(e),
            }
        }

        if config.read_only {
            if let Err(err) = client
                .verify_tool_policy(true, config.allowed_tools.as_deref())
                .await
            {
                kill_process_tree(&mut client.child).await;
                return Err(err);
            }
        }

        Ok(client)
    }

    /// Queries `get_state` and verifies that active `dumpTools` comply with the execution policy
    /// before any prompt is sent.
    pub async fn verify_tool_policy(
        &mut self,
        read_only: bool,
        allowed_tools: Option<&[String]>,
    ) -> Result<Vec<String>, OmpError> {
        let state = self.get_state().await?;
        validate_dump_tools_policy(&state, read_only, allowed_tools)
    }

    async fn wait_for_ready(&mut self, timeout: Duration) -> Result<(), OmpError> {
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                _ = &mut deadline => {
                    return Err(OmpError::Timeout(timeout.as_secs()));
                }
                frame = self.read_next_frame() => {
                    let frame = frame?;
                    match frame.get("type").and_then(Value::as_str) {
                        Some("ready") => {
                            let supported = frame
                                .get("supportedProtocolVersions")
                                .and_then(Value::as_array)
                                .map(|a| a.iter().filter_map(Value::as_u64).collect::<Vec<_>>())
                                .unwrap_or_else(|| vec![1]);
                            let max_frame = frame
                                .get("maxFrameBytes")
                                .and_then(Value::as_u64)
                                .unwrap_or(DEFAULT_MAX_FRAME_BYTES as u64) as usize;
                            let max_reassembled = frame
                                .get("maxReassembledFrameBytes")
                                .and_then(Value::as_u64)
                                .unwrap_or(DEFAULT_MAX_REASSEMBLED_BYTES as u64) as usize;
                            self.decoder.set_max_reassembled_bytes(max_reassembled);
                            self.ready = OmpReadyInfo {
                                protocol_version: frame.get("protocolVersion").and_then(Value::as_u64).unwrap_or(1),
                                supported_versions: supported,
                                max_frame_bytes: max_frame,
                                max_reassembled_bytes: max_reassembled,
                            };
                            return Ok(());
                        }
                        Some("notice") => {
                            let level = frame.get("level").and_then(Value::as_str).unwrap_or("info");
                            if level == "error" {
                                let msg = frame.get("message").and_then(Value::as_str).unwrap_or("startup error");
                                return Err(OmpError::Handshake(msg.to_string()));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn next_req_id(&mut self) -> String {
        let id = format!("agentos-{}", self.next_id);
        self.next_id += 1;
        id
    }

    async fn send_raw(&mut self, mut payload: Value) -> Result<String, OmpError> {
        let id = if let Some(existing) = payload.get("id").and_then(Value::as_str) {
            existing.to_string()
        } else {
            let new_id = self.next_req_id();
            payload["id"] = Value::String(new_id.clone());
            new_id
        };

        let line = encode_jsonl(&payload, self.ready.max_frame_bytes)?;
        let write_res = {
            let stdin = self
                .stdin
                .as_mut()
                .ok_or_else(|| OmpError::Handshake("stdin already closed".into()))?;
            match stdin.write_all(line.as_bytes()).await {
                Ok(()) => stdin.flush().await,
                Err(e) => Err(e),
            }
        };
        if let Err(e) = write_res {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Err(OmpError::UnexpectedEof {
                    stderr_hint: self.stderr_hint(),
                });
            }
            return Err(OmpError::Io(e));
        }
        Ok(id)
    }

    fn stderr_hint(&self) -> String {
        let Ok(guard) = self.stderr_tail.lock() else {
            return String::new();
        };
        let tail = String::from_utf8_lossy(&guard).trim().to_string();
        if tail.is_empty() {
            String::new()
        } else {
            let short: String = tail.chars().take(300).collect();
            format!(" (stderr: {short})")
        }
    }

    async fn read_bounded_line(&mut self) -> Result<Option<String>, OmpError> {
        let max_bytes = self.ready.max_frame_bytes;
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let available = self.stdout.fill_buf().await?;
            if available.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                if buf.len() + pos > max_bytes {
                    let excess_len = buf.len() + pos;
                    self.stdout.consume(take);
                    return Err(OmpError::Frame(FrameError::InboundTooLarge {
                        len: excess_len,
                        max: max_bytes,
                    }));
                }
                buf.extend_from_slice(&available[..pos]);
                self.stdout.consume(take);
                break;
            } else {
                let avail_len = available.len();
                if buf.len() + avail_len > max_bytes {
                    let excess_len = buf.len() + avail_len;
                    self.stdout.consume(avail_len);
                    return Err(OmpError::Frame(FrameError::InboundTooLarge {
                        len: excess_len,
                        max: max_bytes,
                    }));
                }
                buf.extend_from_slice(available);
                self.stdout.consume(avail_len);
            }
        }
        if buf.ends_with(b"\r") {
            buf.pop();
        }
        let line = validate_utf8_line(buf)?;
        Ok(Some(line))
    }

    async fn read_next_frame(&mut self) -> Result<Value, OmpError> {
        loop {
            let Some(line) = self.read_bounded_line().await? else {
                if self.decoder.has_pending_chunk() {
                    self.decoder.clear_pending();
                    return Err(OmpError::Frame(FrameError::ChunkProtocol(
                        "unexpected EOF mid-rpc_chunk sequence".into(),
                    )));
                }
                return Err(OmpError::UnexpectedEof {
                    stderr_hint: self.stderr_hint(),
                });
            };
            if let Some(frame) = self.decoder.feed_line(&line)? {
                return Ok(frame);
            }
        }
    }

    /// Sends a command and waits for its correlated `RpcResponse`.
    pub async fn call_command(
        &mut self,
        command_type: &str,
        mut extra_fields: Value,
        timeout: Duration,
    ) -> Result<Value, OmpError> {
        if let Some(obj) = extra_fields.as_object_mut() {
            obj.insert("type".into(), Value::String(command_type.to_string()));
        } else {
            extra_fields = json!({ "type": command_type });
        }

        let req_id = self.send_raw(extra_fields).await?;
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                _ = &mut deadline => {
                    return Err(OmpError::Timeout(timeout.as_secs()));
                }
                frame = self.read_next_frame() => {
                    let frame = frame?;
                    if frame.get("type").and_then(Value::as_str) == Some("response")
                        && frame.get("id").and_then(Value::as_str) == Some(req_id.as_str())
                    {
                        if frame.get("success").and_then(Value::as_bool) != Some(true) {
                            let err_msg = frame.get("error").and_then(Value::as_str).unwrap_or("unknown RPC error");
                            return Err(classify_rpc_error(command_type, err_msg));
                        }
                        return Ok(frame);
                    }
                }
            }
        }
    }

    pub async fn get_state(&mut self) -> Result<Value, OmpError> {
        self.call_command("get_state", json!({}), Duration::from_secs(10))
            .await
    }

    pub async fn get_available_models(&mut self) -> Result<Value, OmpError> {
        self.call_command("get_available_models", json!({}), Duration::from_secs(10))
            .await
    }

    /// Switches active provider/model inside the live OMP RPC session.
    pub async fn set_model(&mut self, provider: &str, model_id: &str) -> Result<Value, OmpError> {
        self.call_command(
            "set_model",
            json!({ "provider": provider, "modelId": model_id }),
            Duration::from_secs(10),
        )
        .await
    }

    pub async fn open_session(
        &mut self,
        session_id: Option<&str>,
        session_dir: Option<&Path>,
        provider: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Value, OmpError> {
        let mut payload = json!({});
        if let Some(id) = session_id {
            payload["sessionId"] = Value::String(id.to_string());
        }
        if let Some(dir) = session_dir {
            payload["sessionDir"] = Value::String(dir.display().to_string());
        }
        if let Some(p) = provider {
            payload["provider"] = Value::String(p.to_string());
        }
        if let Some(m) = model_id {
            payload["modelId"] = Value::String(m.to_string());
        }
        self.call_command("open_session", payload, Duration::from_secs(15))
            .await
    }

    pub async fn abort(&mut self) -> Result<(), OmpError> {
        self.call_command("abort", json!({}), Duration::from_secs(5))
            .await?;
        Ok(())
    }

    /// Sends a `prompt` and delivers events through a bounded `mpsc::Sender` to enforce backpressure.
    pub async fn prompt_with_channel(
        &mut self,
        message: &str,
        timeout: Duration,
        cancel_rx: Option<&mut watch::Receiver<bool>>,
        event_tx: mpsc::Sender<RunEvent>,
    ) -> Result<RunResult, OmpError> {
        if message.trim().is_empty() || message.contains('\0') {
            return Err(OmpError::RpcCommand {
                command: "prompt".into(),
                message: "prompt must be non-empty and contain no NUL bytes".into(),
            });
        }
        let req_id = self
            .send_raw(json!({
                "type": "prompt",
                "message": message
            }))
            .await?;

        let mut collected_text = String::new();
        let mut last_assistant_text = String::new();
        let mut cancel_rx = cancel_rx;
        let final_status: String;

        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        loop {
            let cancel_fut = async {
                match cancel_rx.as_mut() {
                    Some(rx) => {
                        while !*rx.borrow() {
                            if rx.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                        }
                    }
                    None => std::future::pending::<()>().await,
                }
            };

            tokio::select! {
                _ = &mut deadline => {
                    let _ = self.abort().await;
                    kill_process_tree(&mut self.child).await;
                    return Err(OmpError::Timeout(timeout.as_secs()));
                }
                _ = cancel_fut => {
                    let _ = self.abort().await;
                    kill_process_tree(&mut self.child).await;
                    return Err(OmpError::Cancelled);
                }
                frame = self.read_next_frame() => {
                    let frame = frame?;
                    let ftype = frame.get("type").and_then(Value::as_str).unwrap_or("");
                    match ftype {
                        "response" if frame.get("id").and_then(Value::as_str) == Some(req_id.as_str()) => {
                            if frame.get("success").and_then(Value::as_bool) != Some(true) {
                                let msg = frame.get("error").and_then(Value::as_str).unwrap_or("prompt failed");
                                return Err(classify_rpc_error("prompt", msg));
                            }
                            if frame.pointer("/data/agentInvoked").and_then(Value::as_bool) == Some(false) {
                                final_status = "completed_locally".into();
                                break;
                            }
                        }
                        "message_update" => {
                            if let Some(delta) = frame.pointer("/assistantMessageEvent/delta").and_then(Value::as_str) {
                                let evt_type = frame.pointer("/assistantMessageEvent/type").and_then(Value::as_str).unwrap_or("");
                                if evt_type == "text_delta" {
                                    collected_text.push_str(delta);
                                    let _ = event_tx.send(RunEvent::TextDelta(delta.to_string())).await;
                                }
                            }
                        }
                        "message_end" => {
                            if frame.pointer("/message/role").and_then(Value::as_str) == Some("assistant") {
                                if let Some(txt) = extract_assistant_text(&frame["message"]) {
                                    if !txt.is_empty() {
                                        last_assistant_text = txt;
                                    }
                                }
                            }
                        }
                        "tool_execution_start" => {
                            let name = frame.get("toolName").and_then(Value::as_str).unwrap_or("tool");
                            let _ = event_tx.send(RunEvent::ToolStart(name.to_string())).await;
                        }
                        "tool_execution_end" => {
                            let name = frame.get("toolName").and_then(Value::as_str).unwrap_or("tool");
                            let is_err = frame.get("isError").and_then(Value::as_bool).unwrap_or(false);
                            let _ = event_tx.send(RunEvent::ToolEnd {
                                name: name.to_string(),
                                is_error: is_err,
                            }).await;
                        }
                        "notice" => {
                            let msg = frame.get("message").and_then(Value::as_str).unwrap_or("");
                            let _ = event_tx.send(RunEvent::Notice(msg.to_string())).await;
                        }
                        "prompt_result" if frame.get("id").and_then(Value::as_str) == Some(req_id.as_str()) => {
                            final_status = frame
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("completed")
                                .to_string();
                            if final_status == "aborted" || final_status == "cancelled" {
                                return Err(OmpError::Cancelled);
                            }
                            if final_status != "completed" && final_status != "completed_locally" {
                                let err = frame.get("error").and_then(Value::as_str).unwrap_or("prompt failed");
                                return Err(classify_rpc_error("prompt", err));
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        let output_text = if !last_assistant_text.is_empty() {
            last_assistant_text
        } else {
            collected_text
        };

        Ok(RunResult {
            status: final_status,
            assistant_text: output_text,
        })
    }

    /// Sends a `prompt`, streams events to `on_event`, and waits for `prompt_result` (or synchronous completion).
    pub async fn prompt_and_wait<F>(
        &mut self,
        message: &str,
        timeout: Duration,
        mut cancel_rx: Option<&mut watch::Receiver<bool>>,
        mut on_event: F,
    ) -> Result<RunResult, OmpError>
    where
        F: FnMut(RunEvent),
    {
        if message.trim().is_empty() || message.contains('\0') {
            return Err(OmpError::RpcCommand {
                command: "prompt".into(),
                message: "prompt must be non-empty and contain no NUL bytes".into(),
            });
        }
        let req_id = self
            .send_raw(json!({
                "type": "prompt",
                "message": message
            }))
            .await?;

        let mut admitted = false;
        let mut collected_text = String::new();
        let mut last_assistant_text = String::new();
        let final_status: String;

        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        loop {
            let cancel_fut = async {
                match cancel_rx.as_mut() {
                    Some(rx) => {
                        while !*rx.borrow() {
                            if rx.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                        }
                    }
                    None => std::future::pending::<()>().await,
                }
            };

            tokio::select! {
                _ = &mut deadline => {
                    let _ = self.abort().await;
                    kill_process_tree(&mut self.child).await;
                    return Err(OmpError::Timeout(timeout.as_secs()));
                }
                _ = cancel_fut => {
                    let _ = self.abort().await;
                    kill_process_tree(&mut self.child).await;
                    return Err(OmpError::Cancelled);
                }
                frame = self.read_next_frame() => {
                    let frame = frame?;
                    let ftype = frame.get("type").and_then(Value::as_str).unwrap_or("");
                    match ftype {
                        "response" if frame.get("id").and_then(Value::as_str) == Some(req_id.as_str()) => {
                            if frame.get("success").and_then(Value::as_bool) != Some(true) {
                                let msg = frame.get("error").and_then(Value::as_str).unwrap_or("prompt failed");
                                return Err(classify_rpc_error("prompt", msg));
                            }
                            admitted = true;
                            if frame.pointer("/data/agentInvoked").and_then(Value::as_bool) == Some(false) {
                                final_status = "completed_locally".into();
                                break;
                            }
                        }
                        "message_update" => {
                            if let Some(delta) = frame.pointer("/assistantMessageEvent/delta").and_then(Value::as_str) {
                                let evt_type = frame.pointer("/assistantMessageEvent/type").and_then(Value::as_str).unwrap_or("");
                                if evt_type == "text_delta" {
                                    collected_text.push_str(delta);
                                    on_event(RunEvent::TextDelta(delta.to_string()));
                                }
                            }
                        }
                        "message_end" => {
                            if frame.pointer("/message/role").and_then(Value::as_str) == Some("assistant") {
                                if let Some(txt) = extract_assistant_text(&frame["message"]) {
                                    if !txt.is_empty() {
                                        last_assistant_text = txt;
                                    }
                                }
                            }
                        }
                        "tool_execution_start" => {
                            let name = frame.get("toolName").and_then(Value::as_str).unwrap_or("tool");
                            on_event(RunEvent::ToolStart(name.to_string()));
                        }
                        "tool_execution_end" => {
                            let name = frame.get("toolName").and_then(Value::as_str).unwrap_or("tool");
                            let is_err = frame.get("isError").and_then(Value::as_bool).unwrap_or(false);
                            on_event(RunEvent::ToolEnd {
                                name: name.to_string(),
                                is_error: is_err,
                            });
                        }
                        "notice" => {
                            let msg = frame.get("message").and_then(Value::as_str).unwrap_or("");
                            on_event(RunEvent::Notice(msg.to_string()));
                        }
                        "prompt_result" if frame.get("id").and_then(Value::as_str) == Some(req_id.as_str()) => {
                            final_status = frame
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("completed")
                                .to_string();
                            if final_status == "aborted" || final_status == "cancelled" {
                                return Err(OmpError::Cancelled);
                            }
                            if final_status != "completed" && final_status != "completed_locally" {
                                let err = frame.get("error").and_then(Value::as_str).unwrap_or("prompt failed");
                                return Err(classify_rpc_error("prompt", err));
                            }
                            let _ = admitted;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        let output_text = if !last_assistant_text.is_empty() {
            last_assistant_text
        } else {
            collected_text
        };

        Ok(RunResult {
            status: final_status,
            assistant_text: output_text,
        })
    }

    /// Gracefully shuts down the OMP child process without leaving orphans.
    pub async fn shutdown(mut self) -> Result<(), OmpError> {
        drop(self.stdin.take());
        match tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await {
            Ok(Ok(_)) => Ok(()),
            _ => {
                kill_process_tree(&mut self.child).await;
                Ok(())
            }
        }
    }
}

fn classify_rpc_error(command: &str, message: &str) -> OmpError {
    let lower = message.to_lowercase();
    if lower.contains("unauthorized")
        || lower.contains("401")
        || lower.contains("authentication")
        || lower.contains("not authenticated")
        || lower.contains("token expired")
        || lower.contains("invalid api key")
    {
        OmpError::AuthFailed(message.to_string())
    } else {
        OmpError::RpcCommand {
            command: command.to_string(),
            message: message.to_string(),
        }
    }
}

fn extract_assistant_text(msg: &Value) -> Option<String> {
    let content = msg.get("content")?.as_array()?;
    let mut buf = String::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(t) = block.get("text").and_then(Value::as_str) {
                buf.push_str(t);
            }
        }
    }
    Some(buf)
}

/// Validates `get_state` response's `data.dumpTools` against `read_only` and `allowed_tools`.
pub fn validate_dump_tools_policy(
    state_response: &Value,
    read_only: bool,
    allowed_tools: Option<&[String]>,
) -> Result<Vec<String>, OmpError> {
    let tools_arr = state_response
        .pointer("/data/dumpTools")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            OmpError::PolicyViolation(
                "OMP get_state response missing data.dumpTools; cannot verify tool restrictions"
                    .into(),
            )
        })?;

    let mut active_tools = Vec::with_capacity(tools_arr.len());
    for entry in tools_arr {
        if let Some(name) = entry.get("name").and_then(Value::as_str) {
            active_tools.push(name.to_string());
        }
    }

    if read_only {
        let allowlist: HashSet<&str> = match allowed_tools {
            Some(list) => list.iter().map(String::as_str).collect(),
            None => OMP_READ_ONLY_TOOLS.iter().copied().collect(),
        };
        if allowlist.is_empty() || allowlist.iter().any(|t| !OMP_READ_ONLY_TOOLS.contains(t)) {
            return Err(OmpError::PolicyViolation(
                "invalid read-only tool allowlist".into(),
            ));
        }
        let disallowed: Vec<&str> = active_tools
            .iter()
            .map(String::as_str)
            .filter(|name| !allowlist.contains(name))
            .collect();
        if !disallowed.is_empty() {
            return Err(OmpError::PolicyViolation(format!(
                "read-only policy violated: OMP exposed disallowed tool(s): {}",
                disallowed.join(", ")
            )));
        }
    }

    Ok(active_tools)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_omp_args_enforces_read_only_and_keeps_rules_under_minimal() {
        let cfg = OmpLaunchConfig {
            minimal_config: Some(PathBuf::from("adapters/omp/minimal-config.yml")),
            minimal_flags: true,
            read_only: true,
            ..Default::default()
        };
        let args = build_omp_args(&cfg).unwrap();
        assert!(args.contains(&"--no-tools".to_string()));
        assert!(args.contains(&"--no-pty".to_string()));
        assert!(!args.contains(&"--no-rules".to_string()));
        let tools_idx = args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(args[tools_idx + 1], "read,grep,glob");
        let mode_idx = args.iter().position(|a| a == "--approval-mode").unwrap();
        assert_eq!(args[mode_idx + 1], "always-ask");
        let cfg_idx = args.iter().position(|a| a == "--config").unwrap();
        assert!(mode_idx > cfg_idx);
    }

    #[test]
    fn build_omp_args_rejects_write_tools_in_read_only_mode() {
        let cfg = OmpLaunchConfig {
            read_only: true,
            allowed_tools: Some(vec!["read".into(), "write".into()]),
            ..Default::default()
        };
        let err = build_omp_args(&cfg).unwrap_err();
        assert!(matches!(err, OmpError::PolicyViolation(_)));
    }

    #[test]
    fn validate_dump_tools_policy_rejects_mutating_tools_for_reviewer() {
        let state = json!({
            "type": "response",
            "command": "get_state",
            "success": true,
            "data": {
                "dumpTools": [
                    { "name": "read" },
                    { "name": "grep" },
                    { "name": "write" },
                    { "name": "bash" }
                ]
            }
        });
        let err = validate_dump_tools_policy(&state, true, None).unwrap_err();
        assert!(matches!(err, OmpError::PolicyViolation(_)));
        assert!(err.to_string().contains("write"));
    }

    #[tokio::test]
    async fn live_omp_read_only_exposes_only_read_grep_glob() {
        if find_omp_binary().is_none() {
            return;
        }
        let cfg = OmpLaunchConfig {
            minimal_flags: true,
            no_session: true,
            read_only: true,
            ..Default::default()
        };
        let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(20))
            .await
            .unwrap();
        let active = client.verify_tool_policy(true, None).await.unwrap();
        assert!(active
            .iter()
            .all(|t| OMP_READ_ONLY_TOOLS.contains(&t.as_str())));
        assert!(!active
            .iter()
            .any(|t| matches!(t.as_str(), "write" | "edit" | "bash" | "eval")));
        client.shutdown().await.unwrap();
    }

    #[test]
    fn parse_omp_models_json_marks_provider_authenticated_not_model_authorized() {
        let raw = br#"{
            "models": [
                { "provider": "openai-codex", "id": "gpt-5.3-codex", "selector": "openai-codex/gpt-5.3-codex", "name": "GPT-5.3 Codex" },
                { "provider": "anthropic", "id": "claude-sonnet", "selector": "anthropic/claude-sonnet", "name": "Claude" }
            ]
        }"#;
        let mut auth = HashSet::new();
        auth.insert("openai-codex".to_string());
        let parsed = parse_omp_models_json(raw, &auth).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0].access_state,
            ModelAccessState::ProviderAuthenticated
        );
        assert_eq!(parsed[1].access_state, ModelAccessState::Discovered);
    }
}
