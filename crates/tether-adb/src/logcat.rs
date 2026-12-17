use anyhow::{Context, Result};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

/// Live `adb logcat` line stream.
pub struct LogcatStream {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl LogcatStream {
    pub async fn spawn(adb_bin: &Path, serial: &str, filter: Option<&str>) -> Result<Self> {
        let mut cmd = Command::new(adb_bin);
        cmd.args(["-s", serial, "logcat", "-v", "time"]);
        if let Some(f) = filter.map(str::trim).filter(|s| !s.is_empty()) {
            // Allow space-separated filter specs like "ActivityManager:I *:S"
            for token in f.split_whitespace() {
                cmd.arg(token);
            }
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());

        let mut child = cmd
            .spawn()
            .with_context(|| format!("Failed to spawn adb logcat using {:?}", adb_bin))?;
        let stdout = child
            .stdout
            .take()
            .context("adb logcat stdout was not captured")?;
        let lines = BufReader::new(stdout).lines();

        Ok(Self { child, lines })
    }

    /// Read the next logcat line, or `Ok(None)` when EOF is reached.
    pub async fn next_line(&mut self) -> Result<Option<String>> {
        let line = self.lines.next_line().await?;
        Ok(line)
    }

    /// Terminate the underlying `adb logcat` child process.
    pub async fn stop(mut self) -> Result<()> {
        let _ = self.child.kill().await;
        Ok(())
    }
}

impl Drop for LogcatStream {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}
