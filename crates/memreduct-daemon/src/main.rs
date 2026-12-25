use clap::Parser;
use memreduct_core::cleaner::{CleanTarget, Cleaner};
use memreduct_core::ipc::{IpcRequest, IpcResponse};
use memreduct_core::metrics::MemoryMetrics;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::signal;
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tracing::{info, warn};

use std::fs;

use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};

use std::path::Path;

use tokio::net::UnixListener;

#[derive(Parser, Debug)]
#[command(name = "memreduct-daemon")]
#[command(about = "Privileged memory management daemon and helper for Mem Reduct")]
struct Args {
    /// Socket/Pipe path to bind to
    #[arg(short, long)]
    socket: Option<PathBuf>,

    /// Run as a one-shot helper to clean memory directly and exit
    #[arg(long)]
    clean: Option<String>,

    /// Print output in JSON when running one-shot
    #[arg(long)]
    json: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();

    // Restrict the socket from the instant it is bound, before any worker threads
    // are started. Don't change the umask of the one-shot helper.

    if args.clean.is_none() {
        nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o007));
    }
    run(args)
}

#[tokio::main]
async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    // Check if one-shot clean mode is requested (e.g. called via pkexec / UAC elevation)
    if let Some(target_str) = args.clean {
        let target = match target_str.to_lowercase().as_str() {
            "pagecache" | "page-cache" => CleanTarget::PageCache,
            "dentries" | "inodes" | "dentries-inodes" => CleanTarget::DentriesInodes,
            "caches" | "all-caches" => CleanTarget::AllCaches,
            "compact" | "compact-memory" => CleanTarget::CompactMemory,
            "swap" => CleanTarget::Swap,
            "all" => CleanTarget::All,
            other => {
                eprintln!(
                    "Unknown clean target '{}'. Valid options: all, caches, pagecache, dentries, compact, swap",
                    other
                );
                std::process::exit(1);
            }
        };

        match Cleaner::clean(target) {
            Ok(res) => {
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    println!("Memory cleaned successfully ({:?}):", target);
                    for action in &res.actions_performed {
                        println!(" - {}", action);
                    }
                    for warn in &res.warnings {
                        println!(" ! Warning: {}", warn);
                    }
                    let freed = res.freed_bytes;
                    if freed >= 0 {
                        println!("Freed: {}", memreduct_core::format_bytes(freed as u64));
                    } else {
                        println!("Freed: -{}", memreduct_core::format_bytes((-freed) as u64));
                    }
                }
                return Ok(());
            }
            Err(e) => {
                eprintln!("Cleaning failed: {}", e);
                std::process::exit(1);
            }
        }
    }

    if !Cleaner::is_privileged() {
        warn!(
            "memreduct-daemon is not running with administrative privileges. Memory cleaning operations may fail!"
        );
    }

    let shutdown_signal = async {
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut sigterm =
                signal(SignalKind::terminate()).expect("Failed to register SIGTERM handler");
            tokio::select! {
                _ = signal::ctrl_c() => {
                    info!("Received SIGINT (Ctrl+C). Initiating graceful shutdown...");
                }
                _ = sigterm.recv() => {
                    info!("Received SIGTERM from systemd/init. Initiating graceful shutdown...");
                }
            }
        }
    };

    {
        let socket_path = local_socket_path(args.socket)?;
        info!("Starting memreduct-daemon on {:?}", socket_path);

        let (listener, _socket_lock) = bind_local_socket(&socket_path).await?;
        let bound_socket = fs::symlink_metadata(&socket_path)?;

        let result = tokio::select! {
            result = run_unix_server(listener) => result,
            _ = shutdown_signal => Ok(()),
        };
        // Only unlink a socket that still belongs to us; a replaced path may
        // have been bound by another process after our listener was closed.
        if let Ok(meta) = fs::symlink_metadata(&socket_path)
            && meta.file_type().is_socket()
            && meta.dev() == bound_socket.dev()
            && meta.ino() == bound_socket.ino()
            && let Err(err) = fs::remove_file(&socket_path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            warn!("Could not remove socket {}: {err}", socket_path.display());
        }
        result?;
    }

    info!("memreduct-daemon stopped.");
    Ok(())
}

fn local_socket_path(explicit_path: Option<PathBuf>) -> std::io::Result<PathBuf> {
    let path = explicit_path
        .unwrap_or_else(|| PathBuf::from(memreduct_core::platform::DEFAULT_SYSTEM_SOCKET));
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "Missing socket filename")
    })?;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    if nix::unistd::Uid::effective().is_root() {
        // Binding, chmod and unlink operate on pathnames. Keep them out of
        // directories that unprivileged users can replace or modify.
        for dir in parent.ancestors() {
            let metadata = fs::metadata(dir)?;
            if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("Unsafe privileged socket directory: {}", dir.display()),
                ));
            }
        }
    }
    Ok(parent.join(name))
}

fn socket_lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    name.into()
}

async fn bind_local_socket(path: &Path) -> std::io::Result<(UnixListener, fs::File)> {
    use std::fs::TryLockError;
    use std::io::{Error, ErrorKind};
    use tokio::net::UnixStream;

    // Keep this file in place: unlinking it would let another process lock a
    // different inode while the current daemon still holds the original lock.
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(socket_lock_path(path))?;
    let metadata = lock.metadata()?;
    let uid = u32::from(nix::unistd::geteuid());
    if !metadata.is_file() || metadata.uid() != uid {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "Unsafe socket lock file",
        ));
    }
    lock.try_lock().map_err(|err| match err {
        TryLockError::WouldBlock => {
            Error::new(ErrorKind::AddrInUse, "Another daemon holds the socket lock")
        }
        TryLockError::Error(err) => err,
    })?;

    match fs::symlink_metadata(path) {
        Ok(existing) if existing.file_type().is_socket() && existing.uid() == uid => {
            // Older daemons do not take the lock. Only reclaim a socket that
            // refuses the connection and still has the same inode.
            if !matches!(
                timeout(IO_TIMEOUT, UnixStream::connect(path)).await,
                Ok(Err(err)) if err.kind() == ErrorKind::ConnectionRefused
            ) {
                return Err(Error::new(ErrorKind::AddrInUse, "Socket is already in use"));
            }
            let current = fs::symlink_metadata(path)?;
            if current.dev() != existing.dev() || current.ino() != existing.ino() {
                return Err(Error::new(
                    ErrorKind::AddrInUse,
                    "Socket changed during recovery",
                ));
            }
            fs::remove_file(path)?;
        }
        Ok(_) => {
            return Err(Error::new(
                ErrorKind::AddrInUse,
                "Socket path is already occupied",
            ));
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    let listener = UnixListener::bind(path)?;
    if let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(0o660)) {
        let _ = fs::remove_file(path);
        return Err(err);
    }
    Ok((listener, lock))
}

#[cfg(test)]
mod unix_socket_tests {
    use super::*;

    #[tokio::test]
    async fn stale_socket_can_be_rebound_after_the_listener_exits() {
        let dir = std::env::temp_dir().join(format!("memreduct-stale-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("daemon.sock");
        drop(UnixListener::bind(&path).unwrap());

        let _bound = bind_local_socket(&path).await.unwrap();
        fs::remove_file(&path).unwrap();
        fs::remove_file(socket_lock_path(&path)).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[tokio::test]
    async fn socket_is_restricted_and_a_second_bind_leaves_it_in_place() {
        let dir =
            std::env::temp_dir().join(format!("memreduct-socket-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("daemon.sock");
        let _listener = bind_local_socket(&path).await.unwrap();
        let metadata = fs::metadata(&path).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o660);
        assert!(bind_local_socket(&path).await.is_err());
        assert_eq!(fs::metadata(&path).unwrap().ino(), metadata.ino());
        fs::remove_file(&path).unwrap();
        fs::remove_file(socket_lock_path(&path)).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[tokio::test]
    async fn binding_preserves_a_live_legacy_listener_and_a_regular_file() {
        let dir =
            std::env::temp_dir().join(format!("memreduct-legacy-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("daemon.sock");
        let listener = UnixListener::bind(&path).unwrap();
        assert!(bind_local_socket(&path).await.is_err());
        assert!(path.exists());
        drop(listener);
        fs::remove_file(&path).unwrap();
        fs::write(&path, "unrelated").unwrap();
        assert!(bind_local_socket(&path).await.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "unrelated");
        fs::remove_file(&path).unwrap();
        fs::remove_file(socket_lock_path(&path)).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}

async fn run_unix_server(listener: UnixListener) -> std::io::Result<()> {
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let cleanup = Arc::new(Semaphore::new(1));
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(connection) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let cleanup = cleanup.clone();
        tokio::spawn(async move {
            let _connection = connection;
            if let Err(e) = handle_client(stream, cleanup).await {
                warn!("Client error: {}", e);
            }
        });
    }
}

const MAX_CONNECTIONS: usize = 32;
const MAX_LINE_LEN: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

async fn read_frame(
    reader: &mut (impl AsyncBufRead + Unpin),
    frame: &mut Vec<u8>,
) -> std::io::Result<bool> {
    frame.clear();
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            return if frame.is_empty() {
                Ok(false)
            } else {
                Err(std::io::ErrorKind::UnexpectedEof.into())
            };
        }
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let count = newline.map_or(bytes.len(), |index| index + 1);
        if count > MAX_LINE_LEN - frame.len() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Request payload exceeds maximum allowed size",
            ));
        }
        frame.extend_from_slice(&bytes[..count]);
        reader.consume(count);
        if newline.is_some() {
            return Ok(true);
        }
    }
}

async fn handle_client<S>(
    stream: S,
    cleanup: Arc<Semaphore>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut buf_reader = BufReader::new(reader);
    let mut frame = Vec::new();
    while timeout(IO_TIMEOUT, read_frame(&mut buf_reader, &mut frame)).await?? {
        let trimmed = frame.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }

        let request: Result<IpcRequest, _> = serde_json::from_slice(trimmed);
        let response = match request {
            Ok(IpcRequest::Ping) => IpcResponse::Pong,
            Ok(IpcRequest::GetMetrics) => match MemoryMetrics::fetch() {
                Ok(metrics) => IpcResponse::Metrics(Box::new(metrics)),
                Err(e) => IpcResponse::Error(format!("Failed to read metrics: {}", e)),
            },
            Ok(IpcRequest::Clean(target)) => match cleanup.clone().try_acquire_owned() {
                Ok(permit) => match tokio::task::spawn_blocking(move || {
                    let _permit = permit;

                    Cleaner::clean(target)
                })
                .await?
                {
                    Ok(result) => IpcResponse::CleanResult(Box::new(result)),
                    Err(e) => IpcResponse::Error(format!("Cleaning failed: {}", e)),
                },
                Err(_) => IpcResponse::Error("Memory cleaning is already in progress".into()),
            },
            Err(e) => IpcResponse::Error(format!("Invalid or unsupported request: {e}")),
        };

        let mut res_bytes = serde_json::to_vec(&response)?;
        res_bytes.push(b'\n');
        timeout(IO_TIMEOUT, async {
            writer.write_all(&res_bytes).await?;
            writer.flush().await
        })
        .await??;
    }

    Ok(())
}

#[cfg(test)]
mod ipc_tests {
    use super::*;

    #[tokio::test]
    async fn linux_socket_rejects_windows_targets_before_scheduling_cleanup() {
        let (client, server) = tokio::io::duplex(2048);
        let handler = tokio::spawn(handle_client(server, Arc::new(Semaphore::new(0))));
        let mut client = BufReader::new(client);
        for target in [
            "working_sets",
            "standby_list",
            "standby_priority0",
            "modified_page_list",
            "system_file_cache",
        ] {
            let request = format!("{{\"type\":\"Clean\",\"payload\":\"{target}\"}}\n");
            client
                .get_mut()
                .write_all(request.as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            client.read_line(&mut line).await.unwrap();
            let response: IpcResponse = serde_json::from_str(&line).unwrap();
            assert!(matches!(response, IpcResponse::Error(message) if message.contains(target)));
        }
        drop(client);
        handler.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn supported_cleanup_checks_the_concurrency_limit() {
        let (mut client, server) = tokio::io::duplex(1024);
        let handler = tokio::spawn(handle_client(server, Arc::new(Semaphore::new(0))));
        let mut request = serde_json::to_vec(&IpcRequest::Clean(CleanTarget::AllCaches)).unwrap();
        request.push(b'\n');
        client.write_all(&request).await.unwrap();
        let mut client = BufReader::new(client);
        let mut line = String::new();
        client.read_line(&mut line).await.unwrap();
        let response: IpcResponse = serde_json::from_str(&line).unwrap();
        assert!(
            matches!(response, IpcResponse::Error(message) if message.contains("already in progress"))
        );
        drop(client);
        handler.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn accepts_a_frame_at_the_limit_and_keeps_the_next_frame() {
        let mut input = vec![b'x'; MAX_LINE_LEN - 1];
        input.extend_from_slice(b"\n\"Ping\"\n");
        let mut reader = BufReader::new(input.as_slice());
        let mut frame = Vec::new();
        assert!(read_frame(&mut reader, &mut frame).await.unwrap());
        assert_eq!(frame.len(), MAX_LINE_LEN);
        assert!(read_frame(&mut reader, &mut frame).await.unwrap());
        assert_eq!(frame, b"\"Ping\"\n");
        assert!(!read_frame(&mut reader, &mut frame).await.unwrap());
    }

    #[tokio::test]
    async fn reports_a_truncated_frame() {
        let mut reader = BufReader::new(&b"\"Ping\""[..]);
        let error = read_frame(&mut reader, &mut Vec::new()).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn refuses_to_accumulate_more_than_one_frame() {
        let input = vec![b'x'; MAX_LINE_LEN + 1];
        let mut reader = BufReader::new(input.as_slice());
        let mut frame = Vec::new();
        let error = read_frame(&mut reader, &mut frame).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(frame.len() <= MAX_LINE_LEN);
    }
}
