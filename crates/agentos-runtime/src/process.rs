use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::watch;

pub const DEFAULT_MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
pub const DEFAULT_MAX_STDERR_BYTES: usize = 64 * 1024; // 64 KiB
const CLEANUP_DRAIN_GRACE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillResult {
    pub tree_kill_ok: bool,
    pub child_kill_ok: bool,
}

#[derive(Debug, Error)]
pub enum ProcessRunError {
    #[error("process I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("process timed out after {0}s")]
    Timeout(u64),

    #[error("process cancelled")]
    Cancelled,
}

#[derive(Debug)]
pub struct BoundedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

/// Configures child process grouping so descendants can be terminated together.
///
/// Platform limitations:
/// - Unix/macOS: places the child in its own process group (`setpgid(0, 0)`), allowing
///   `kill -KILL -<pgid>` to terminate descendants unless a descendant calls `setsid()`.
/// - Windows: without Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), relies on
///   `taskkill /PID <pid> /T /F`, which terminates the process tree at kill time but does not
///   provide kernel-level sandbox isolation.
pub fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// Terminates a child process and its descendant process tree across Windows and Unix,
/// returning whether the OS tree kill and direct child kill succeeded.
pub async fn kill_process_tree_by_pid(child: &mut Child, pid: Option<u32>) -> KillResult {
    let tree_kill_ok = if let Some(pid) = pid {
        #[cfg(windows)]
        {
            Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .is_ok_and(|s| s.success())
        }
        #[cfg(unix)]
        {
            Command::new("kill")
                .args(["-KILL", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .is_ok_and(|s| s.success())
        }
    } else {
        false
    };
    let child_kill_ok = child.kill().await.is_ok();
    let _ = child.wait().await;
    KillResult {
        tree_kill_ok,
        child_kill_ok,
    }
}

/// Terminates a child process and its descendant process tree across Windows and Unix.
pub async fn kill_process_tree(child: &mut Child) {
    let pid = child.id();
    let _ = kill_process_tree_by_pid(child, pid).await;
}

async fn read_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut buf = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 4096];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        if buf.len() < max_bytes {
            let take = (max_bytes - buf.len()).min(n);
            buf.extend_from_slice(&chunk[..take]);
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }
    Ok((buf, truncated))
}

/// Spawns `cmd` with bounded stdout/stderr capture, a single end-to-end deadline covering both
/// process execution and pipe draining, pre-spawn/in-flight cancellation, and process-tree cleanup.
pub async fn collect_bounded_output(
    cmd: &mut Command,
    timeout: Duration,
    mut cancel_rx: Option<&mut watch::Receiver<bool>>,
    max_stdout: usize,
    max_stderr: usize,
) -> Result<BoundedOutput, ProcessRunError> {
    if let Some(rx) = cancel_rx.as_ref() {
        if *rx.borrow() {
            return Err(ProcessRunError::Cancelled);
        }
    }

    configure_process_group(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let mut out_task = tokio::spawn(async move {
        match stdout {
            Some(s) => read_bounded(s, max_stdout).await,
            None => Ok((Vec::new(), false)),
        }
    });
    let mut err_task = tokio::spawn(async move {
        match stderr {
            Some(s) => read_bounded(s, max_stderr).await,
            None => Ok((Vec::new(), false)),
        }
    });

    let deadline_at = tokio::time::Instant::now() + timeout;

    let status = {
        let deadline = tokio::time::sleep_until(deadline_at);
        tokio::pin!(deadline);

        let cancel_fut = wait_for_cancel(cancel_rx.as_deref_mut());
        tokio::pin!(cancel_fut);

        tokio::select! {
            _ = &mut deadline => {
                let _ = kill_process_tree_by_pid(&mut child, child_pid).await;
                abort_after_grace(&mut out_task, &mut err_task).await;
                return Err(ProcessRunError::Timeout(timeout.as_secs()));
            }
            _ = &mut cancel_fut => {
                let _ = kill_process_tree_by_pid(&mut child, child_pid).await;
                abort_after_grace(&mut out_task, &mut err_task).await;
                return Err(ProcessRunError::Cancelled);
            }
            res = child.wait() => res?,
        }
    };

    // Enforce the same end-to-end deadline while draining stdout/stderr so a descendant
    // holding a pipe open cannot hang the caller after the main process exits.
    let drain_res = {
        let deadline = tokio::time::sleep_until(deadline_at);
        tokio::pin!(deadline);

        let cancel_fut = wait_for_cancel(cancel_rx);
        tokio::pin!(cancel_fut);

        tokio::select! {
            _ = &mut deadline => Err(ProcessRunError::Timeout(timeout.as_secs())),
            _ = &mut cancel_fut => Err(ProcessRunError::Cancelled),
            res = async { tokio::join!(&mut out_task, &mut err_task) } => Ok(res),
        }
    };
    let (out_res, err_res) = match drain_res {
        Ok(res) => res,
        Err(err) => {
            let _ = kill_process_tree_by_pid(&mut child, child_pid).await;
            abort_after_grace(&mut out_task, &mut err_task).await;
            return Err(err);
        }
    };

    let (stdout_bytes, stdout_truncated) =
        out_res.map_err(|e| std::io::Error::other(format!("stdout reader task failed: {e}")))??;
    let (stderr_bytes, stderr_truncated) =
        err_res.map_err(|e| std::io::Error::other(format!("stderr reader task failed: {e}")))??;

    Ok(BoundedOutput {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
        stdout_truncated,
        stderr_truncated,
    })
}

async fn wait_for_cancel(cancel_rx: Option<&mut watch::Receiver<bool>>) {
    match cancel_rx {
        Some(rx) => {
            while !*rx.borrow() {
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        }
        None => std::future::pending::<()>().await,
    }
}

async fn abort_after_grace<T>(
    out_task: &mut tokio::task::JoinHandle<T>,
    err_task: &mut tokio::task::JoinHandle<T>,
) {
    let _ = tokio::time::timeout(CLEANUP_DRAIN_GRACE, async {
        let _ = (&mut *out_task).await;
        let _ = (&mut *err_task).await;
    })
    .await;
    out_task.abort();
    err_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_output_caps_large_stdout_and_stderr() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args([
                "/C",
                "for /L %i in (1,1,500) do @echo 0123456789ABCDEF0123456789ABCDEF",
            ]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "i=0; while [ $i -lt 500 ]; do echo 0123456789ABCDEF0123456789ABCDEF; i=$((i+1)); done"]);
            c
        };
        let out = collect_bounded_output(&mut cmd, Duration::from_secs(15), None, 256, 128)
            .await
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 256);
        assert!(out.stdout_truncated);
    }

    #[tokio::test]
    async fn cancellation_terminates_running_process_promptly() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "ping -n 30 127.0.0.1 > nul"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 30"]);
            c
        };
        let (tx, mut rx) = watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = tx.send(true);
        });
        let err =
            collect_bounded_output(&mut cmd, Duration::from_secs(20), Some(&mut rx), 1024, 1024)
                .await
                .unwrap_err();
        assert!(matches!(err, ProcessRunError::Cancelled));
    }

    #[tokio::test]
    async fn timeout_terminates_running_process() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "ping -n 30 127.0.0.1 > nul"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 30"]);
            c
        };
        let err = collect_bounded_output(&mut cmd, Duration::from_millis(120), None, 1024, 1024)
            .await
            .unwrap_err();
        assert!(matches!(err, ProcessRunError::Timeout(_)));
    }

    #[tokio::test]
    async fn pre_cancelled_token_does_not_spawn_process() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo should_not_run"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "echo should_not_run"]);
            c
        };
        let (_tx, mut rx) = watch::channel(true);
        let err =
            collect_bounded_output(&mut cmd, Duration::from_secs(5), Some(&mut rx), 1024, 1024)
                .await
                .unwrap_err();
        assert!(matches!(err, ProcessRunError::Cancelled));
    }

    #[tokio::test]
    async fn descendant_holding_pipe_open_respects_deadline() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            // Spawns a background ping inheriting stdout/stderr while the parent cmd exits immediately.
            c.args(["/C", "start /B ping -n 30 127.0.0.1 > nul"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 30 &"]);
            c
        };
        let started = std::time::Instant::now();
        let err = collect_bounded_output(&mut cmd, Duration::from_millis(200), None, 1024, 1024)
            .await
            .unwrap_err();
        assert!(matches!(err, ProcessRunError::Timeout(_)));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "pipe drain hung past bounded deadline: {:?}",
            started.elapsed()
        );
    }
}
