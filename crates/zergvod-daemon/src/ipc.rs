use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::warn;
use zergvod_core::{atomic_write_json, default_local_data_dir};

use crate::runtime::DaemonRuntime;

/// Discovery file written atomically by `ZergVOD` daemon in the user-private app-data directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonEndpointInfo {
    pub port: u16,
    #[serde(default)]
    pub http_port: u16,
    pub token: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEnvelope {
    pub token: String,
    pub command: IpcCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcCommand {
    Status,
    RecordStart {
        #[serde(default)]
        out_path: Option<PathBuf>,
    },
    RecordStop,
    RecordToggle {
        #[serde(default)]
        out_path: Option<PathBuf>,
    },
    SaveClip {
        #[serde(default)]
        duration_secs: Option<u32>,
        #[serde(default)]
        out_path: Option<PathBuf>,
    },
    Mark {
        #[serde(default)]
        label: Option<String>,
    },
    /// Brings the open window to the front, on its settings page or its library.
    ShowWindow {
        settings: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl IpcResponse {
    pub fn ok(message: impl Into<String>, data: Option<serde_json::Value>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            data: None,
        }
    }
}

/// User-private path for the loopback IPC discovery file (`%LOCALAPPDATA%\ZergVOD\daemon.ipc.json`
/// on Windows, `$XDG_RUNTIME_DIR/zergvod/daemon.ipc.json` or app-data dir on Unix).
pub fn default_ipc_discovery_path() -> PathBuf {
    default_local_data_dir().join("daemon.ipc.json")
}

/// Generates a cryptographically strong 256-bit hex session token from the OS CSPRNG
/// (`BCryptGenRandom` on Windows, `/dev/urandom` on Unix).
pub fn generate_session_token() -> String {
    let mut raw = [0u8; 32];
    fill_os_random(&mut raw);
    let mut out = String::with_capacity(64);
    for b in raw {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn fill_os_random(buf: &mut [u8]) {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut core::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status == 0 {
            return;
        }
    }

    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = fs::File::open("/dev/urandom") {
            if f.read_exact(buf).is_ok() {
                return;
            }
        }
    }

    // Fallback entropy mixer (only reachable if OS CSPRNG fails unexpectedly).
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (idx, chunk) in buf.chunks_mut(8).enumerate() {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        h.write_usize(idx);
        let word = h.finish().to_le_bytes();
        let n = chunk.len().min(8);
        chunk[..n].copy_from_slice(&word[..n]);
    }
}

/// Starts a loopback-only (`127.0.0.1:0`) authenticated JSON-line IPC server.
pub struct IpcServer {
    listener: TcpListener,
    pub endpoint: DaemonEndpointInfo,
    discovery_path: PathBuf,
    runtime: Arc<DaemonRuntime>,
}

impl IpcServer {
    pub fn bind_with_http(
        discovery_path: PathBuf,
        runtime: Arc<DaemonRuntime>,
        http_port: u16,
        shared_token: Option<String>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        runtime.set_wake_port(port);
        let endpoint = DaemonEndpointInfo {
            port,
            http_port,
            token: shared_token.unwrap_or_else(generate_session_token),
            pid: std::process::id(),
        };
        if let Err(err) = atomic_write_json(&discovery_path, &endpoint) {
            return Err(std::io::Error::other(err.to_string()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&discovery_path, fs::Permissions::from_mode(0o600));
        }
        Ok(Self {
            listener,
            endpoint,
            discovery_path,
            runtime,
        })
    }

    pub fn run_until_shutdown(self) -> std::io::Result<()> {
        // True event-driven blocking accept() -> 0 wakeups/sec and 0.000% CPU while idle.
        for incoming in self.listener.incoming() {
            if self.runtime.should_shutdown() {
                break;
            }
            match incoming {
                Ok(stream) => {
                    let _ = self.handle_connection(stream);
                    if self.runtime.should_shutdown() {
                        break;
                    }
                }
                Err(err) => {
                    if self.runtime.should_shutdown() {
                        break;
                    }
                    warn!(error = %err, "IPC accept error");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        Ok(())
    }

    fn handle_connection(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(12)));
        let mut line = String::new();
        {
            use std::io::Read;
            let mut reader = BufReader::new((&stream).take(64 * 1024));
            reader.read_line(&mut line)?;
        }

        let response = match serde_json::from_str::<IpcEnvelope>(&line) {
            Ok(env) if constant_time_eq(env.token.as_bytes(), self.endpoint.token.as_bytes()) => {
                self.runtime.handle_command(env.command)
            }
            Ok(_) => IpcResponse::err("unauthorized: invalid IPC token"),
            Err(err) => IpcResponse::err(format!("malformed IPC request: {err}")),
        };

        let mut bytes =
            serde_json::to_vec(&response).map_err(|e| std::io::Error::other(e.to_string()))?;
        bytes.push(b'\n');
        stream.write_all(&bytes)?;
        stream.flush()?;
        Ok(())
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.discovery_path);
    }
}

/// Sends a single authenticated command to a running `zergvod-daemon` over `127.0.0.1`.
pub fn send_ipc_command(discovery_path: &Path, command: IpcCommand) -> Result<IpcResponse, String> {
    let raw = fs::read_to_string(discovery_path).map_err(|e| {
        format!(
            "ZergVOD daemon is not running (cannot read {}): {e}",
            discovery_path.display()
        )
    })?;
    let endpoint: DaemonEndpointInfo =
        serde_json::from_str(&raw).map_err(|e| format!("corrupt IPC discovery file: {e}"))?;
    send_ipc_command_to(&endpoint, command)
}

pub fn send_ipc_command_to(
    endpoint: &DaemonEndpointInfo,
    command: IpcCommand,
) -> Result<IpcResponse, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|e| format!("failed to connect to ZergVOD daemon on {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(12)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let env = IpcEnvelope {
        token: endpoint.token.clone(),
        command,
    };
    let mut payload = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    payload.push(b'\n');
    stream.write_all(&payload).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;

    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| format!("invalid daemon response: {e}"))
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Paths;
    use tempfile::tempdir;
    use zergvod_core::AppConfig;

    #[test]
    fn ipc_enforces_token_auth_and_answers_when_nothing_is_captured() {
        let dir = tempdir().expect("tempdir");
        let disc = dir.path().join("daemon.ipc.json");
        let config = AppConfig {
            instant_replay_enabled: false,
            ..AppConfig::default()
        };
        let rt = Arc::new(DaemonRuntime::new(config, Paths::below(dir.path())));
        let server = IpcServer::bind_with_http(disc.clone(), rt, 0, None).expect("bind ipc");
        let bad_endpoint = DaemonEndpointInfo {
            port: server.endpoint.port,
            http_port: 0,
            token: "0".repeat(64),
            pid: server.endpoint.pid,
        };

        let handle = std::thread::spawn(move || {
            let _ = server.run_until_shutdown();
        });

        // 1. Wrong token must be rejected.
        let unauth = send_ipc_command_to(&bad_endpoint, IpcCommand::Status).expect("send unauth");
        assert!(!unauth.ok);
        assert!(unauth.message.contains("unauthorized"));

        // 2. Nothing is recorded, so there is nothing to stop, mark or save.
        let status = send_ipc_command(&disc, IpcCommand::Status).expect("status");
        assert!(status.ok);
        assert_eq!(status.data.as_ref().expect("data")["state"], "idle");
        for command in [
            IpcCommand::RecordStop,
            IpcCommand::Mark { label: None },
            IpcCommand::SaveClip {
                duration_secs: None,
                out_path: None,
            },
        ] {
            assert!(!send_ipc_command(&disc, command).expect("answer").ok);
        }

        let bye = send_ipc_command(&disc, IpcCommand::Shutdown).expect("shutdown");
        assert!(bye.ok);

        handle.join().expect("ipc thread exit");
        assert!(!disc.exists());
    }
}
