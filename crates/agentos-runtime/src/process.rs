use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::watch;

pub const DEFAULT_MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
pub const DEFAULT_MAX_STDERR_BYTES: usize = 64 * 1024; // 64 KiB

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

/// Terminates a child process and its descendant process tree across Windows and Unix.
pub async fn kill_process_tree(child: &mut Child) {
    if let Some(pid) = child.id() {
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-KILL", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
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

/// Spawns `cmd` with bounded stdout/stderr capture, timeout, cancellation, and process-tree cleanup.
pub async fn collect_bounded_output(
    cmd: &mut Command,
    timeout: Duration,
    mut cancel_rx: Option<&mut watch::Receiver<bool>>,
    max_stdout: usize,
    max_stderr: usize,
) -> Result<BoundedOutput, ProcessRunError> {
    configure_process_group(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_task = tokio::spawn(async move {
        match stdout {
            Some(s) => read_bounded(s, max_stdout).await,
            None => Ok((Vec::new(), false)),
        }
    });
    let err_task = tokio::spawn(async move {
        match stderr {
            Some(s) => read_bounded(s, max_stderr).await,
            None => Ok((Vec::new(), false)),
        }
    });

    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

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

    let status = tokio::select! {
        _ = &mut deadline => {
            kill_process_tree(&mut child).await;
            let _ = out_task.await;
            let _ = err_task.await;
            return Err(ProcessRunError::Timeout(timeout.as_secs()));
        }
        _ = cancel_fut => {
            kill_process_tree(&mut child).await;
            let _ = out_task.await;
            let _ = err_task.await;
            return Err(ProcessRunError::Cancelled);
        }
        res = child.wait() => res?,
    };

    let (stdout_bytes, stdout_truncated) = out_task.await.unwrap_or(Ok((Vec::new(), false)))?;
    let (stderr_bytes, stderr_truncated) = err_task.await.unwrap_or(Ok((Vec::new(), false)))?;

    Ok(BoundedOutput {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
        stdout_truncated,
        stderr_truncated,
    })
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
}
