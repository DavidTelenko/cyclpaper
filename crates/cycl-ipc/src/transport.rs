//! AF_UNIX domain socket transport (newline-delimited JSON) for Unix and Windows 10+.

use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use thiserror::Error;
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

use crate::daemon::WallpaperHost;
use crate::protocol::{
    MAX_LINE_BYTES, PROTOCOL_VERSION, Request, RequestEnvelope, Response, ResponseEnvelope,
};

/// Default client read/write timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("IPC socket `{path}` is already in use by another daemon")]
    AlreadyRunning { path: PathBuf },
    #[error("cannot connect to daemon at `{path}`: {source}")]
    Connect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("IPC I/O error on `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid IPC frame: {0}")]
    Protocol(String),
    #[error("protocol version mismatch: expected {expected}, got {got}")]
    VersionMismatch { expected: u32, got: u32 },
}

/// Returns `true` if a filesystem socket entry currently exists at `path`.
///
/// Uses `symlink_metadata` so Windows `AF_UNIX` reparse points are detected reliably without
/// attempting to follow them.
pub fn socket_exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Default IPC socket path:
/// - Unix: `$XDG_RUNTIME_DIR/cyclpaper.sock`, falling back to `/tmp/cyclpaper.sock`.
/// - Windows: `$XDG_RUNTIME_DIR/cyclpaper.sock`, else `%LOCALAPPDATA%\cyclpaper\cyclpaper.sock`,
///   falling back to `%TEMP%\cyclpaper.sock`.
pub fn default_socket_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("cyclpaper.sock");
    }
    #[cfg(windows)]
    {
        if let Ok(dir) = std::env::var("LOCALAPPDATA")
            && !dir.is_empty()
        {
            return PathBuf::from(dir).join("cyclpaper").join("cyclpaper.sock");
        }
        std::env::temp_dir().join("cyclpaper.sock")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/tmp/cyclpaper.sock")
    }
}

/// Default config path:
/// - `$XDG_CONFIG_HOME/cyclpaper/config.json`
/// - Windows: `%APPDATA%\cyclpaper\config.json` or `%USERPROFILE%\.config\cyclpaper\config.json`
/// - Unix: `$HOME/.config/cyclpaper/config.json`
pub fn default_config_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("cyclpaper").join("config.json");
    }
    #[cfg(windows)]
    if let Ok(dir) = std::env::var("APPDATA")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("cyclpaper").join("config.json");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home)
            .join(".config")
            .join("cyclpaper")
            .join("config.json");
    }
    #[cfg(windows)]
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        return PathBuf::from(profile)
            .join(".config")
            .join("cyclpaper")
            .join("config.json");
    }
    PathBuf::from("cyclpaper.json")
}

fn read_bounded_line(stream: &UnixStream, max_bytes: usize) -> Result<String, IpcError> {
    let mut reader = BufReader::new(stream.take(max_bytes as u64 + 1));
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| IpcError::Protocol(format!("failed reading line: {e}")))?;
    if line.is_empty() {
        return Err(IpcError::Protocol("peer closed connection".into()));
    }
    if line.len() > max_bytes {
        return Err(IpcError::Protocol(format!(
            "message exceeds {max_bytes} byte limit"
        )));
    }
    Ok(line)
}

/// Sends a single [`Request`] to `socket` with [`DEFAULT_TIMEOUT`] and returns the [`Response`].
pub fn send(socket: &Path, request: Request) -> Result<Response, IpcError> {
    send_with_timeout(socket, request, DEFAULT_TIMEOUT)
}

/// Sends a single [`Request`] to `socket` with a custom timeout.
pub fn send_with_timeout(
    socket: &Path,
    request: Request,
    timeout: Duration,
) -> Result<Response, IpcError> {
    let mut stream = UnixStream::connect(socket).map_err(|source| IpcError::Connect {
        path: socket.to_path_buf(),
        source,
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let env = RequestEnvelope::new(request);
    let mut payload = serde_json::to_string(&env).map_err(|e| IpcError::Protocol(e.to_string()))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|source| IpcError::Io {
            path: socket.to_path_buf(),
            source,
        })?;
    stream.flush().map_err(|source| IpcError::Io {
        path: socket.to_path_buf(),
        source,
    })?;

    let line = read_bounded_line(&stream, MAX_LINE_BYTES)?;
    let reply: ResponseEnvelope =
        serde_json::from_str(line.trim()).map_err(|e| IpcError::Protocol(e.to_string()))?;
    if reply.version != PROTOCOL_VERSION {
        return Err(IpcError::VersionMismatch {
            expected: PROTOCOL_VERSION,
            got: reply.version,
        });
    }
    Ok(reply.response)
}

type Pending = (Request, mpsc::SyncSender<Response>);

/// Background `AF_UNIX` listener that queues incoming requests for the host event loop.
///
/// Removing the socket file and joining the accept thread happens automatically on [`Drop`].
pub struct IpcListener {
    path: PathBuf,
    rx: Option<mpsc::Receiver<Pending>>,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl IpcListener {
    /// Binds `path` and spawns the accept thread, invoking `on_wake` whenever a request arrives.
    pub fn bind<F>(path: &Path, on_wake: F) -> Result<Self, IpcError>
    where
        F: Fn() + Send + 'static,
    {
        if socket_exists(path) {
            match UnixStream::connect(path) {
                Ok(_) => {
                    return Err(IpcError::AlreadyRunning {
                        path: path.to_path_buf(),
                    });
                }
                Err(_) => {
                    // Stale socket file from a crashed daemon; remove it.
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| IpcError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let listener = UnixListener::bind(path).map_err(|source| IpcError::Io {
            path: path.to_path_buf(),
            source,
        })?;

        let (tx, rx) = mpsc::channel::<Pending>();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);

        let thread = std::thread::Builder::new()
            .name("cycl-ipc".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if shutdown_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = stream else {
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(DEFAULT_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(DEFAULT_TIMEOUT));
                    let response = match read_bounded_line(&stream, MAX_LINE_BYTES) {
                        Ok(line) => match serde_json::from_str::<RequestEnvelope>(line.trim()) {
                            Ok(env) if env.version != PROTOCOL_VERSION => Response::Err {
                                message: format!(
                                    "protocol version mismatch: expected {PROTOCOL_VERSION}, got {}",
                                    env.version
                                ),
                            },
                            Ok(env) => {
                                if shutdown_bg.load(Ordering::Acquire) {
                                    Response::Err {
                                        message: "daemon shutting down".into(),
                                    }
                                } else {
                                    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                                    if tx.send((env.request, reply_tx)).is_err() {
                                        break;
                                    }
                                    on_wake();
                                    reply_rx.recv().unwrap_or(Response::Err {
                                        message: "daemon shutting down".into(),
                                    })
                                }
                            }
                            Err(e) => Response::Err {
                                message: format!("invalid request JSON: {e}"),
                            },
                        },
                        Err(e) => Response::Err {
                            message: e.to_string(),
                        },
                    };
                    let env = ResponseEnvelope::new(response);
                    if let Ok(mut out) = serde_json::to_string(&env) {
                        out.push('\n');
                        let _ = stream.write_all(out.as_bytes());
                        let _ = stream.flush();
                    }
                }
            })
            .map_err(|source| IpcError::Io {
                path: path.to_path_buf(),
                source,
            })?;

        Ok(Self {
            path: path.to_path_buf(),
            rx: Some(rx),
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// Processes all currently queued IPC requests against `host`, returning how many ran.
    pub fn drain(&self, host: &mut impl WallpaperHost) -> usize {
        let Some(rx) = &self.rx else {
            return 0;
        };
        let mut count = 0;
        while let Ok((req, reply)) = rx.try_recv() {
            let resp = host.handle(req);
            let _ = reply.send(resp);
            count += 1;
        }
        count
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Drop the receiver before joining so any in-flight request waiting on `reply_rx.recv()`
        // (such as a client polling `Status` right after `Stop`) unblocks immediately instead of
        // deadlocking `handle.join()`.
        drop(self.rx.take());
        // Unblock `listener.incoming()` cleanly.
        let _ = UnixStream::connect(&self.path);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{DaemonConfig, DaemonEngine};
    use cycl_core::render::PixelFormat;

    #[test]
    fn roundtrip_over_unix_socket() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("cyclpaper.sock");
        let (wake_tx, wake_rx) = mpsc::channel();
        let listener = IpcListener::bind(&sock, move || {
            let _ = wake_tx.send(());
        })
        .unwrap();

        // Second bind while live must fail with AlreadyRunning.
        assert!(matches!(
            IpcListener::bind(&sock, || {}),
            Err(IpcError::AlreadyRunning { .. })
        ));

        let mut engine = DaemonEngine::new(DaemonConfig {
            socket_path: sock.clone(),
            initial_path: None,
            initial_variant: None,
            fps_cap: 60,
            pause_on_fullscreen: false,
            pixel_format: PixelFormat::Argb32,
        })
        .unwrap();

        let sock_client = sock.clone();
        let client = std::thread::spawn(move || {
            let st = send(&sock_client, Request::Status).unwrap();
            let stop = send(&sock_client, Request::Stop).unwrap();
            (st, stop)
        });

        while !engine.should_stop() {
            let _ = wake_rx.recv_timeout(Duration::from_millis(50));
            listener.drain(&mut engine);
        }

        let (st, stop) = client.join().unwrap();
        assert!(matches!(st, Response::Ok { .. }));
        assert_eq!(stop, Response::Stopping);
        drop(listener);
        assert!(
            !socket_exists(&sock),
            "socket file should be removed on drop"
        );
    }

    #[test]
    fn drop_does_not_deadlock_with_undrained_in_flight_request() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("shutdown-race.sock");
        let (wake_tx, wake_rx) = mpsc::channel();
        let listener = IpcListener::bind(&sock, move || {
            let _ = wake_tx.send(());
        })
        .unwrap();

        let sock_client = sock.clone();
        let client = std::thread::spawn(move || send(&sock_client, Request::Status));

        // Wait until the background accept thread has queued the request and is blocked waiting
        // for a reply that will never be drained.
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Dropping the listener must unblock the worker thread, reply cleanly, and remove the file.
        drop(listener);
        assert!(!socket_exists(&sock));
        let reply = client.join().unwrap().unwrap();
        assert!(matches!(reply, Response::Err { .. }));
    }
}
