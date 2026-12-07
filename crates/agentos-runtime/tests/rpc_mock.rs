use agentos_runtime::frame::FrameError;
use agentos_runtime::omp::{OmpError, OmpLaunchConfig, OmpRpcClient};
use agentos_runtime::RunEvent;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

fn run_mock_omp_server(mode: &str) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();

    let (supported, max_frame) = match mode {
        "v1_only" | "eof_with_stderr" => (json!([1]), 1048576),
        "oversized_inbound" => (json!([1]), 256),
        _ => (json!([1, 2]), 1048576),
    };

    let ready = json!({
        "type": "ready",
        "protocolVersion": 1,
        "supportedProtocolVersions": supported,
        "maxFrameBytes": max_frame,
        "maxReassembledFrameBytes": 67108864,
        "supportsBashExcludeFromContext": true
    });
    writeln!(stdout, "{ready}").unwrap();
    stdout.flush().unwrap();

    if mode == "eof_with_stderr" {
        writeln!(stderr, "fatal crash: simulated child exit").unwrap();
        stderr.flush().unwrap();
        return;
    }

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = serde_json::from_str(trimmed).unwrap();
        let id = req.get("id").and_then(Value::as_str).unwrap_or("");
        let cmd = req.get("type").and_then(Value::as_str).unwrap_or("");

        match cmd {
            "negotiate_protocol" => {
                if mode == "v2_rejected" {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "negotiate_protocol", "success": false, "error": "v2 disabled" })
                    )
                    .unwrap();
                } else {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "negotiate_protocol", "success": true, "data": { "protocolVersion": 2 } })
                    )
                    .unwrap();
                }
            }
            "open_session" => {
                writeln!(
                    stdout,
                    "{}",
                    json!({ "id": id, "type": "response", "command": "open_session", "success": true, "data": { "sessionId": req["sessionId"] } })
                )
                .unwrap();
            }
            "set_model" => {
                let provider = req.get("provider").and_then(Value::as_str).unwrap_or("");
                if provider == "unauthorized-provider" {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "set_model", "success": false, "error": "401 Unauthorized: token expired" })
                    )
                    .unwrap();
                } else {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "set_model", "success": true, "data": { "provider": provider, "modelId": req["modelId"] } })
                    )
                    .unwrap();
                }
            }
            "get_available_models" => {
                writeln!(
                    stdout,
                    "{}",
                    json!({ "id": id, "type": "response", "command": "get_available_models", "success": true, "data": { "models": [{"provider": "openai-codex", "id": "gpt-5.3-codex"}] } })
                )
                .unwrap();
            }
            "get_state" => {
                if mode == "oversized_inbound" {
                    let big = "x".repeat(512);
                    writeln!(
                        stdout,
                        "{{\"type\":\"response\",\"id\":\"{id}\",\"data\":\"{big}\"}}"
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                if mode == "invalid_utf8_inbound" {
                    stdout.write_all(&[0xff, 0xfe, b'\n']).unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                if mode == "eof_mid_chunk" {
                    let c0 = STANDARD.encode("{\"partial\":");
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "type": "rpc_chunk", "chunkId": "chk-trunc", "index": 0, "count": 2, "byteLength": 24, "data": c0 })
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    return;
                }
                if mode == "v1_only" || mode == "v2_rejected" {
                    writeln!(
                        stdout,
                        "{}",
                        json!({
                            "id": id,
                            "type": "response",
                            "command": "get_state",
                            "success": true,
                            "data": { "sessionId": "mock-v1-sess", "isStreaming": false }
                        })
                    )
                    .unwrap();
                } else {
                    // Emit as a 2-chunk v2 rpc_chunk sequence to verify chunk reassembly over real stdio
                    let full = json!({
                        "id": id,
                        "type": "response",
                        "command": "get_state",
                        "success": true,
                        "data": { "sessionId": "mock-sess-1", "isStreaming": false }
                    })
                    .to_string();
                    let bytes = full.as_bytes();
                    let mid = bytes.len() / 2;
                    let c0 = STANDARD.encode(&bytes[..mid]);
                    let c1 = STANDARD.encode(&bytes[mid..]);
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "type": "rpc_chunk", "chunkId": "chk-state", "index": 0, "count": 2, "byteLength": bytes.len(), "data": c0 })
                    )
                    .unwrap();
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "type": "rpc_chunk", "chunkId": "chk-state", "index": 1, "count": 2, "byteLength": bytes.len(), "data": c1 })
                    )
                    .unwrap();
                }
            }
            "prompt" => {
                if mode == "auth_error" {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "prompt", "success": false, "error": "401 Unauthorized: login required" })
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                if mode == "cancel_wait" {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "prompt", "success": true, "data": { "agentInvoked": true } })
                    )
                    .unwrap();
                    writeln!(
                        stdout,
                        "{}",
                        json!({
                            "type": "message_update",
                            "assistantMessageEvent": { "type": "text_delta", "delta": "PARTIAL_" }
                        })
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    // Wait for client's abort command in main loop
                    continue;
                }
                if mode == "backpressure" {
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "id": id, "type": "response", "command": "prompt", "success": true, "data": { "agentInvoked": true } })
                    )
                    .unwrap();
                    for i in 0..20 {
                        writeln!(
                            stdout,
                            "{}",
                            json!({
                                "type": "message_update",
                                "assistantMessageEvent": { "type": "text_delta", "delta": format!("{i},") }
                            })
                        )
                        .unwrap();
                    }
                    writeln!(
                        stdout,
                        "{}",
                        json!({ "type": "prompt_result", "id": id, "agentInvoked": true, "status": "completed", "sessionSettled": true })
                    )
                    .unwrap();
                    stdout.flush().unwrap();
                    continue;
                }

                writeln!(
                    stdout,
                    "{}",
                    json!({ "id": id, "type": "response", "command": "prompt", "success": true, "data": { "agentInvoked": true } })
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{}",
                    json!({ "type": "notice", "level": "info", "message": "mock notice" })
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{}",
                    json!({ "type": "tool_execution_start", "toolName": "read" })
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{}",
                    json!({ "type": "tool_execution_end", "toolName": "read", "isError": false })
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{}",
                    json!({
                        "type": "message_update",
                        "assistantMessageEvent": { "type": "text_delta", "delta": "MOCK_OK" }
                    })
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{}",
                    json!({
                        "type": "message_end",
                        "message": { "role": "assistant", "content": [{ "type": "text", "text": "MOCK_OK" }] }
                    })
                )
                .unwrap();
                writeln!(
                    stdout,
                    "{}",
                    json!({ "type": "prompt_result", "id": id, "agentInvoked": true, "status": "completed", "sessionSettled": true })
                )
                .unwrap();
            }
            "abort" => {
                writeln!(
                    stdout,
                    "{}",
                    json!({ "id": id, "type": "response", "command": "abort", "success": true })
                )
                .unwrap();
            }
            other => {
                writeln!(
                    stdout,
                    "{}",
                    json!({ "id": id, "type": "response", "command": other, "success": true })
                )
                .unwrap();
            }
        }
        stdout.flush().unwrap();
    }
}

fn make_wrapper(dir: &tempfile::TempDir, mode: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    #[cfg(windows)]
    {
        let p = dir.path().join(format!("mock-omp-{mode}.cmd"));
        std::fs::write(
            &p,
            format!(
                "@echo off\r\nset AGENTOS_TEST_MOCK_OMP_SERVER={mode}\r\n\"{}\"\r\n",
                exe.display()
            ),
        )
        .unwrap();
        p
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.path().join(format!("mock-omp-{mode}.sh"));
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nAGENTOS_TEST_MOCK_OMP_SERVER={mode} exec \"{}\"\n",
                exe.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    }
}

fn main() {
    if let Ok(mode) = std::env::var("AGENTOS_TEST_MOCK_OMP_SERVER") {
        run_mock_omp_server(&mode);
        return;
    }

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let dir = tempfile::TempDir::new().unwrap();

        // 1. v2 negotiation, rpc_chunk, set_model, streaming events, graceful shutdown
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "v2_normal")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            assert_eq!(client.ready.protocol_version, 2);

            let state = client.get_state().await.unwrap();
            assert_eq!(state["data"]["sessionId"], "mock-sess-1");

            let models = client.get_available_models().await.unwrap();
            assert_eq!(models["data"]["models"][0]["provider"], "openai-codex");

            // Provider switching succeeds for authorized provider and returns AuthFailed for unauthorized
            client
                .set_model("openai-codex", "gpt-5.3-codex")
                .await
                .unwrap();
            let auth_err = client
                .set_model("unauthorized-provider", "foo")
                .await
                .unwrap_err();
            assert!(matches!(auth_err, OmpError::AuthFailed(_)));

            let mut deltas = Vec::new();
            let mut saw_tool_start = false;
            let mut saw_tool_end = false;
            let mut saw_notice = false;
            let res = client
                .prompt_and_wait("say ok", Duration::from_secs(10), None, |evt| match evt {
                    RunEvent::TextDelta(t) => deltas.push(t),
                    RunEvent::ToolStart(_) => saw_tool_start = true,
                    RunEvent::ToolEnd { is_error, .. } => {
                        assert!(!is_error);
                        saw_tool_end = true;
                    }
                    RunEvent::Notice(_) => saw_notice = true,
                })
                .await
                .unwrap();

            assert_eq!(res.status, "completed");
            assert_eq!(res.assistant_text, "MOCK_OK");
            assert_eq!(deltas, vec!["MOCK_OK"]);
            assert!(saw_tool_start && saw_tool_end && saw_notice);

            client.abort().await.unwrap();
            client
                .open_session(Some("mock-sess-1"), None, None, None)
                .await
                .unwrap();
            client.shutdown().await.unwrap();
        }

        // 2. v1-only and v2-rejected fallback
        for mode in ["v1_only", "v2_rejected"] {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, mode)),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            assert_eq!(client.ready.protocol_version, 1);
            let st = client.get_state().await.unwrap();
            assert_eq!(st["data"]["sessionId"], "mock-v1-sess");
            client.shutdown().await.unwrap();
        }

        // 3. Backpressure with bounded channel (cap=2, 20 deltas)
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "backpressure")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            let (tx, mut rx) = mpsc::channel(2);
            let consumer = tokio::spawn(async move {
                let mut count = 0usize;
                while let Some(evt) = rx.recv().await {
                    if matches!(evt, RunEvent::TextDelta(_)) {
                        count += 1;
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                }
                count
            });
            let res = client
                .prompt_with_channel("burst", Duration::from_secs(10), None, tx)
                .await
                .unwrap();
            assert_eq!(res.status, "completed");
            let delivered = consumer.await.unwrap();
            assert_eq!(delivered, 20);
            client.shutdown().await.unwrap();
        }

        // 4. Auth failure classification on prompt
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "auth_error")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            let err = client
                .prompt_and_wait("hi", Duration::from_secs(5), None, |_| {})
                .await
                .unwrap_err();
            assert!(matches!(err, OmpError::AuthFailed(_)));
            client.shutdown().await.unwrap();
        }

        // 5. Cancellation via watch channel triggers abort and returns Cancelled
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "cancel_wait")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            let (tx, mut rx) = watch::channel(false);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let _ = tx.send(true);
            });
            let err = client
                .prompt_and_wait("long", Duration::from_secs(10), Some(&mut rx), |_| {})
                .await
                .unwrap_err();
            assert!(matches!(err, OmpError::Cancelled));
            client.shutdown().await.unwrap();
        }

        // 6. Unexpected EOF with stderr diagnostics captured
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "eof_with_stderr")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            let err = client.get_state().await.unwrap_err();
            assert!(matches!(err, OmpError::UnexpectedEof { .. }));
            assert!(err.to_string().contains("fatal crash"));
            client.shutdown().await.unwrap();
        }

        // 7. Unexpected EOF mid rpc_chunk sequence
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "eof_mid_chunk")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            let err = client.get_state().await.unwrap_err();
            assert!(matches!(err, OmpError::Frame(FrameError::ChunkProtocol(_))));
            client.shutdown().await.unwrap();
        }

        // 8. Inbound frame exceeding maxFrameBytes
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "oversized_inbound")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            let err = client.get_state().await.unwrap_err();
            assert!(matches!(
                err,
                OmpError::Frame(FrameError::InboundTooLarge { .. })
            ));
            client.shutdown().await.unwrap();
        }

        // 9. Invalid UTF-8 on inbound JSONL line
        {
            let cfg = OmpLaunchConfig {
                binary_path: Some(make_wrapper(&dir, "invalid_utf8_inbound")),
                ..Default::default()
            };
            let mut client = OmpRpcClient::spawn(&cfg, Duration::from_secs(10))
                .await
                .unwrap();
            let err = client.get_state().await.unwrap_err();
            assert!(matches!(err, OmpError::Frame(FrameError::Utf8(_))));
            client.shutdown().await.unwrap();
        }

        println!("rpc_mock: all 9 protocol scenarios ok");
    });
}
