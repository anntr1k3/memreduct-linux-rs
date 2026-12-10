//! Shared cleanup entry point for the CLI, tray and GUI.
//!
//! All front-ends use the same path: clean directly when already privileged,
//! otherwise ask the daemon over IPC. When the daemon cannot be reached on
//! Unix, a one-shot elevated helper can be started through `pkexec`.
//!
//! The daemon binary is invoked by its canonical `/usr/bin` path because that
//! is the path declared in the installed polkit policy. Source checkouts
//! install a symlink there, so the policy works for every installation
//! method.

use std::path::Path;

use std::path::PathBuf;

use crate::cleaner::{CleanResult, CleanTarget, Cleaner};
use crate::error::CoreError;
use crate::ipc::{IpcRequest, IpcResponse, send_ipc_request};

/// Path used by the polkit policy and installed by every supported installer.
const DAEMON_PATH: &str = "/usr/bin/memreduct-daemon";

/// Ask the daemon (or an elevated one-shot helper) to perform a cleanup.
///
/// `allow_elevation` should be false for background/automatic cleanups, which
/// must never trigger a password prompt.
pub fn clean_with_fallback(
    target: CleanTarget,
    socket_path: &Path,
    allow_elevation: bool,
) -> Result<CleanResult, CoreError> {
    if Cleaner::is_privileged() {
        return Cleaner::clean(target);
    }

    match send_ipc_request(socket_path, &IpcRequest::Clean(target)) {
        Ok(IpcResponse::CleanResult(result)) => Ok(*result),
        Ok(IpcResponse::Error(err)) => Err(CoreError::Platform(err)),
        Ok(_) => Err(CoreError::Ipc("Unexpected IPC response from daemon".into())),
        Err(err) => {
            // A timeout can mean the daemon received the request and is still
            // working. Only retry connection failures, never a lost response.

            if allow_elevation
                && matches!(&err, CoreError::IpcConnect { source, .. }
                if matches!(
                    source.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::PermissionDenied
                ))
            {
                return elevate_with_pkexec(target);
            }

            Err(err)
        }
    }
}

fn elevate_with_pkexec(target: CleanTarget) -> Result<CleanResult, CoreError> {
    let pkexec = find_in_path("pkexec")
        .ok_or_else(|| CoreError::Platform("pkexec is not installed".into()))?;
    if !Path::new(DAEMON_PATH).is_file() {
        return Err(CoreError::Platform(format!(
            "Elevation requires {DAEMON_PATH} to be installed"
        )));
    }

    let output = std::process::Command::new(pkexec)
        .arg(DAEMON_PATH)
        .arg("--clean")
        .arg(target_arg(target))
        .arg("--json")
        .output()
        .map_err(|err| CoreError::Platform(format!("Could not start pkexec: {err}")))?;

    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CoreError::Platform(if detail.is_empty() {
            "Elevation cancelled or failed".into()
        } else {
            format!("Elevation cancelled or failed: {detail}")
        }));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let result: CleanResult = serde_json::from_str(stdout.trim())?;
    Ok(result)
}

/// Search `PATH` without depending on the external `which` utility.
fn find_in_path(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

pub(crate) fn target_arg(target: CleanTarget) -> &'static str {
    match target {
        CleanTarget::PageCache => "pagecache",
        CleanTarget::DentriesInodes => "dentries-inodes",
        CleanTarget::AllCaches => "caches",
        CleanTarget::CompactMemory => "compact",
        CleanTarget::Swap => "swap",
        CleanTarget::All => "all",
        CleanTarget::StandbyList => "standby",
        CleanTarget::StandbyPriority0 => "standby-p0",
        CleanTarget::ModifiedPageList => "modified",
        CleanTarget::WorkingSets => "working-sets",
        CleanTarget::SystemFileCache => "filecache",
    }
}

#[cfg(test)]
mod tests {
    use super::target_arg;
    use crate::CleanTarget;

    #[test]
    fn every_clean_target_has_a_daemon_argument() {
        let targets = [
            CleanTarget::All,
            CleanTarget::AllCaches,
            CleanTarget::PageCache,
            CleanTarget::DentriesInodes,
            CleanTarget::CompactMemory,
            CleanTarget::Swap,
            CleanTarget::StandbyList,
            CleanTarget::StandbyPriority0,
            CleanTarget::ModifiedPageList,
            CleanTarget::WorkingSets,
            CleanTarget::SystemFileCache,
        ];
        for target in targets {
            assert!(!target_arg(target).is_empty());
        }
    }
}
