use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use tracing::info;

use std::os::unix::net::{UnixListener, UnixStream};

/// Checks if an existing GUI instance is already running.
/// If running, asks it to focus its window and returns None (caller should exit).
/// If not running, sets up listener and returns the focus receiver channel.
pub fn setup_single_instance_or_focus() -> Option<Receiver<()>> {
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

        let socket_path = get_gui_socket_path();
        let uid = unsafe { libc::getuid() };
        let ours = |meta: &std::fs::Metadata| meta.file_type().is_socket() && meta.uid() == uid;

        // 1. Try to connect to an existing instance owned by this user.
        if std::fs::symlink_metadata(&socket_path).is_ok_and(|meta| ours(&meta))
            && let Ok(mut stream) = UnixStream::connect(&socket_path)
        {
            use std::io::Write;
            info!("Existing Mem Reduct GUI instance found. Sending focus command...");
            let _ = stream.write_all(b"focus\n");
            return None;
        }

        // 2. Remove only a stale socket that belongs to this user.
        if std::fs::symlink_metadata(&socket_path).is_ok_and(|meta| ours(&meta)) {
            let _ = std::fs::remove_file(&socket_path);
        }

        // 3. Create listener for future instances, readable only by this user.
        if let Ok(listener) = UnixListener::bind(&socket_path) {
            let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    use std::io::Read;
                    let mut buf = [0u8; 16];
                    let _ = stream.read(&mut buf);
                    let _ = tx.send(());
                }
            });
            Some(rx)
        } else {
            let (_, rx) = channel();
            Some(rx)
        }
    }
}

pub fn window_title() -> &'static str {
    "Mem Reduct"
}

fn get_gui_socket_path() -> PathBuf {
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(runtime).join("memreduct-gui.sock");
    }
    let uid = unsafe { libc::getuid() };
    std::env::temp_dir().join(format!("memreduct-gui-{}.sock", uid))
}

/// Checks whether `memreduct-tray` is currently active for the current user.
pub fn is_tray_running() -> bool {
    {
        use std::os::unix::fs::MetadataExt;
        let current_uid = unsafe { libc::getuid() };
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata()
                    && meta.uid() == current_uid
                    && let Ok(exe) = std::fs::read_link(entry.path().join("exe"))
                    && exe.file_name().is_some_and(|name| name == "memreduct-tray")
                {
                    return true;
                }
            }
        }
        false
    }
}

/// Automatically ensures that `memreduct-tray` is running in the background.
/// If not already active, spawns it as a detached background process.
pub fn ensure_tray_running() {
    if is_tray_running() {
        info!("Mem Reduct system tray is already active.");
        return;
    }

    info!("Starting Mem Reduct system tray in background...");

    let tray_binary = std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.parent().map(|dir| {
                let candidate = dir.join("memreduct-tray");

                if candidate.exists() {
                    candidate
                } else {
                    PathBuf::from(default_tray_bin_name())
                }
            })
        })
        .unwrap_or_else(|| PathBuf::from(default_tray_bin_name()));

    let mut cmd = std::process::Command::new(tray_binary);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    {
        use std::os::unix::process::CommandExt;
        // Detach process into a new session
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    let _ = cmd.spawn();
}

fn default_tray_bin_name() -> &'static str {
    "memreduct-tray"
}
