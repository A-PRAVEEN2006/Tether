use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tracing::debug;

/// Minimal async QMP (QEMU Machine Protocol) client over TCP.
pub struct QmpClient {
    reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
}

impl QmpClient {
    /// Connect to QEMU QMP TCP endpoint and complete capability negotiation.
    pub async fn connect(addr: &str) -> Result<Self> {
        let stream = TcpStream::connect(addr)
            .await
            .with_context(|| format!("Failed to connect to QMP at {addr}"))?;
        let (read_half, write_half) = stream.into_split();
        let mut client = Self {
            reader: BufReader::new(read_half),
            writer: write_half,
        };

        // Read QMP greeting
        let greeting = client.read_line_json().await?;
        debug!(?greeting, "QMP greeting");

        // Negotiate capabilities
        let resp = client.execute("qmp_capabilities", None).await?;
        debug!(?resp, "QMP capabilities negotiated");
        Ok(client)
    }

    async fn read_line_json(&mut self) -> Result<Value> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.reader.read_line(&mut line).await?;
            if n == 0 {
                bail!("QMP connection closed by QEMU");
            }
            let val: Value = serde_json::from_str(line.trim())
                .with_context(|| format!("Invalid QMP JSON: {line}"))?;
            // Skip asynchronous QMP events while waiting for command reply
            if val.get("event").is_some() {
                debug!(?val, "Ignoring async QMP event");
                continue;
            }
            return Ok(val);
        }
    }

    pub async fn execute(&mut self, command: &str, arguments: Option<Value>) -> Result<Value> {
        let payload = match arguments {
            Some(args) => json!({ "execute": command, "arguments": args }),
            None => json!({ "execute": command }),
        };
        let mut serialized = serde_json::to_string(&payload)?;
        serialized.push('\n');
        self.writer.write_all(serialized.as_bytes()).await?;
        self.writer.flush().await?;

        let reply = self.read_line_json().await?;
        if let Some(err) = reply.get("error") {
            bail!("QMP command '{command}' failed: {err}");
        }
        Ok(reply)
    }

    pub async fn query_status(&mut self) -> Result<Value> {
        self.execute("query-status", None).await
    }

    pub async fn quit(&mut self) -> Result<()> {
        let _ = self.execute("quit", None).await?;
        Ok(())
    }

    /// Execute an HMP command via QMP `human-monitor-command`.
    pub async fn hmp(&mut self, command_line: &str) -> Result<String> {
        let reply = self
            .execute(
                "human-monitor-command",
                Some(json!({ "command-line": command_line })),
            )
            .await?;
        let text = reply
            .get("return")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if text.contains("Error") || text.contains("Could not") {
            bail!("HMP command '{command_line}' failed: {text}");
        }
        Ok(text)
    }

    /// Save a live VM + disk snapshot (`savevm <name>`).
    pub async fn save_vm(&mut self, name: &str) -> Result<String> {
        validate_snapshot_name(name)?;
        self.hmp(&format!("savevm {name}")).await
    }

    /// Restore a live VM + disk snapshot (`loadvm <name>`).
    pub async fn load_vm(&mut self, name: &str) -> Result<String> {
        validate_snapshot_name(name)?;
        self.hmp(&format!("loadvm {name}")).await
    }

    /// Delete a VM snapshot (`delvm <name>`).
    #[allow(dead_code)]
    pub async fn delete_vm(&mut self, name: &str) -> Result<String> {
        validate_snapshot_name(name)?;
        self.hmp(&format!("delvm {name}")).await
    }
}

fn validate_snapshot_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        bail!("Invalid snapshot name '{name}': use only ASCII letters, digits, '-', '_', or '.'");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_snapshot_names() {
        assert!(validate_snapshot_name("clean-boot_1.0").is_ok());
        assert!(validate_snapshot_name("").is_err());
        assert!(validate_snapshot_name("bad name").is_err());
        assert!(validate_snapshot_name("bad;cmd").is_err());
    }
}
