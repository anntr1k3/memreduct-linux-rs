use nix::unistd::Uid;
use std::fs::OpenOptions;
use std::io::Write;
use std::process::Command;
use tracing::{info, warn};

use crate::cleaner::{CleanResult, CleanTarget};
use crate::error::CoreError;
use crate::metrics::{MemoryMetrics, format_bytes};

pub struct LinuxCleaner;

impl LinuxCleaner {
    pub fn is_privileged() -> bool {
        Uid::current().is_root()
    }

    pub fn clean(target: CleanTarget) -> Result<CleanResult, CoreError> {
        if !Self::is_privileged() {
            return Err(CoreError::PermissionDenied(
                "Cleaning operations require root privileges or CAP_SYS_ADMIN".into(),
            ));
        }

        let before = MemoryMetrics::fetch()?;
        let mut actions = Vec::new();
        let mut warnings = Vec::new();

        match target {
            CleanTarget::PageCache => {
                Self::sync_disks();
                Self::drop_caches(1)?;
                actions.push("Flushed dirty pages and dropped Page Cache (1)".into());
            }
            CleanTarget::DentriesInodes => {
                Self::sync_disks();
                Self::drop_caches(2)?;
                actions.push("Flushed dirty pages and dropped Dentries & Inodes (2)".into());
            }
            CleanTarget::AllCaches | CleanTarget::StandbyList | CleanTarget::StandbyPriority0 => {
                Self::sync_disks();
                Self::drop_caches(3)?;
                actions.push("Flushed dirty pages and dropped All Caches (3)".into());
            }
            CleanTarget::CompactMemory => {
                Self::compact_memory()?;
                actions.push("Compacted physical memory (HugePages defragmentation)".into());
            }
            CleanTarget::Swap => {
                actions.push(Self::clear_swap(&before).map_err(CoreError::Platform)?);
            }
            CleanTarget::All
            | CleanTarget::WorkingSets
            | CleanTarget::ModifiedPageList
            | CleanTarget::SystemFileCache => {
                Self::sync_disks();
                Self::drop_caches(3)?;
                actions.push("Flushed dirty pages and dropped All Caches (3)".into());

                if let Err(e) = Self::compact_memory() {
                    warnings.push(format!("Memory compaction skipped or failed: {}", e));
                } else {
                    actions.push("Compacted physical memory".into());
                }
            }
        }

        let after = MemoryMetrics::fetch()?;
        let freed_bytes = before.used_bytes as i64 - after.used_bytes as i64;

        info!(
            "Memory clean completed for {:?}. Freed: {} bytes",
            target, freed_bytes
        );

        Ok(CleanResult {
            freed_bytes,
            before,
            after,
            actions_performed: actions,
            warnings,
        })
    }

    fn sync_disks() {
        unsafe {
            libc::sync();
        }
    }

    fn drop_caches(level: u8) -> Result<(), CoreError> {
        let mut file = OpenOptions::new()
            .write(true)
            .open("/proc/sys/vm/drop_caches")
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    CoreError::PermissionDenied("Cannot write to /proc/sys/vm/drop_caches".into())
                } else {
                    CoreError::Io(e)
                }
            })?;

        let val = format!("{}\n", level);
        file.write_all(val.as_bytes())?;
        file.flush()?;
        Ok(())
    }

    fn compact_memory() -> Result<(), CoreError> {
        let mut file = OpenOptions::new()
            .write(true)
            .open("/proc/sys/vm/compact_memory")
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    CoreError::PermissionDenied(
                        "Cannot write to /proc/sys/vm/compact_memory".into(),
                    )
                } else {
                    CoreError::Io(e)
                }
            })?;

        file.write_all(b"1\n")?;
        file.flush()?;
        Ok(())
    }

    fn get_active_swaps() -> Result<Vec<SwapDevice>, String> {
        let content = std::fs::read_to_string("/proc/swaps")
            .map_err(|e| format!("Cannot read active swap devices: {e}"))?;
        let mut devices: Vec<SwapDevice> = content
            .lines()
            .skip(1)
            .map(|line| {
                let mut fields = line.split_whitespace();
                let path = fields.next().ok_or("Missing swap path")?;
                let priority = fields
                    .nth(3)
                    .and_then(|value| value.parse().ok())
                    .ok_or("Missing or invalid swap priority")?;
                Ok::<_, String>(SwapDevice {
                    path: path
                        .replace("\\040", " ")
                        .replace("\\011", "\t")
                        .replace("\\012", "\n")
                        .replace("\\134", "\\"),
                    priority,
                })
            })
            .collect::<Result<_, _>>()?;
        // Negative priorities are assigned by the kernel in activation order.
        devices.sort_by_key(|device| std::cmp::Reverse(device.priority));
        Ok(devices)
    }

    fn clear_swap(current: &MemoryMetrics) -> Result<String, String> {
        if current.swap_used_bytes == 0 {
            return Ok("Swap is already empty, skipped swap reset".into());
        }

        // Safety check: Available RAM must be at least SwapUsed * 1.2
        let required_headroom = (current.swap_used_bytes as f64 * 1.2) as u64;
        if current.available_bytes < required_headroom {
            let msg = format!(
                "Swap reset skipped for safety: Available RAM ({}) is less than required headroom ({}) for {} of swap data",
                format_bytes(current.available_bytes),
                format_bytes(required_headroom),
                format_bytes(current.swap_used_bytes)
            );
            warn!("{}", msg);
            return Err(msg);
        }

        reset_swap(
            Self::get_active_swaps,
            |devices| {
                for device in devices {
                    run_swap_command("swapoff", &["--", &device.path])
                        .map_err(|err| format!("{}: {err}", device.path))?;
                }
                Ok(())
            },
            |device| {
                if device.priority >= 0 {
                    run_swap_command(
                        "swapon",
                        &[
                            "--priority",
                            &device.priority.to_string(),
                            "--",
                            &device.path,
                        ],
                    )
                } else {
                    run_swap_command("swapon", &["--", &device.path])
                }
            },
        )?;
        Ok("Flushed Swap into RAM and re-enabled all previously active Swap devices".into())
    }
}

struct SwapDevice {
    path: String,
    priority: i32,
}

fn run_swap_command(program: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|e| format!("Failed to execute {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed: {status}"))
    }
}

fn reset_swap(
    mut active_swaps: impl FnMut() -> Result<Vec<SwapDevice>, String>,
    swapoff: impl FnOnce(&[SwapDevice]) -> Result<(), String>,
    mut swapon: impl FnMut(&SwapDevice) -> Result<(), String>,
) -> Result<(), String> {
    let original = active_swaps()?;
    if original.is_empty() {
        return Err("No active swap devices found before reset".into());
    }
    let mut errors = Vec::new();
    if let Err(err) = swapoff(&original) {
        errors.push(err);
    }
    // A failed swapoff can still have disabled some devices. A failed inventory
    // must not prevent a best-effort restoration of all original devices.
    let remaining = active_swaps().unwrap_or_default();
    let mut enable_errors = Vec::new();
    for device in original
        .iter()
        .filter(|device| !has_swap(&remaining, device))
    {
        if let Err(err) = swapon(device) {
            enable_errors.push(format!("{}: {err}", device.path));
        }
    }
    match active_swaps() {
        Ok(restored) => {
            let missing: Vec<_> = original
                .iter()
                .filter(|device| !has_swap(&restored, device))
                .map(|device| device.path.as_str())
                .collect();
            if !missing.is_empty() {
                errors.push(format!("Swap devices not restored: {}", missing.join(", ")));
            }
        }
        Err(err) => {
            errors.push(format!("Could not verify swap restoration: {err}"));
        }
    }
    // A failed swapon must be reported even if another actor re-activated the
    // device before the final inventory, otherwise the reset looks successful
    // while a device was briefly left disabled.
    errors.extend(enable_errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn has_swap(devices: &[SwapDevice], expected: &SwapDevice) -> bool {
    devices.iter().any(|device| device.path == expected.path)
}

#[cfg(test)]
mod tests {
    use super::{SwapDevice, reset_swap};

    fn devices(paths: &[&str]) -> Vec<SwapDevice> {
        paths
            .iter()
            .map(|path| SwapDevice {
                path: (*path).into(),
                priority: -2,
            })
            .collect()
    }

    #[test]
    fn restores_devices_even_when_swapoff_only_partly_succeeds() {
        let mut snapshots = [
            devices(&["/dev/a", "/dev/b"]),
            devices(&["/dev/b"]),
            devices(&["/dev/a", "/dev/b"]),
        ]
        .into_iter();
        let mut enabled = Vec::new();
        let error = reset_swap(
            || Ok(snapshots.next().unwrap()),
            |_| Err("swapoff failed".into()),
            |device| {
                enabled.push(device.path.clone());
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(enabled, ["/dev/a"]);
        assert_eq!(error, "swapoff failed");
    }

    #[test]
    fn reports_each_missing_device_even_if_some_devices_were_restored() {
        let mut snapshots = [
            devices(&["/dev/a", "/dev/b"]),
            devices(&[]),
            devices(&["/dev/a"]),
        ]
        .into_iter();
        let error = reset_swap(
            || Ok(snapshots.next().unwrap()),
            |_| Ok(()),
            |device| {
                if device.path == "/dev/b" {
                    Err("enable failed".into())
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert!(error.contains("Swap devices not restored: /dev/b"));
        assert!(error.contains("/dev/b: enable failed"));
    }

    #[test]
    fn reports_swapon_failure_even_if_the_device_reappears() {
        let mut snapshots = [devices(&["/dev/a"]), devices(&[]), devices(&["/dev/a"])].into_iter();
        let error = reset_swap(
            || Ok(snapshots.next().unwrap()),
            |_| Ok(()),
            |_| Err("enable failed".into()),
        )
        .unwrap_err();
        assert!(error.contains("/dev/a: enable failed"));
    }

    #[test]
    fn does_not_disable_swap_without_an_initial_inventory() {
        let error = reset_swap(
            || Err("inventory failed".into()),
            |_| panic!("must not disable swap"),
            |_| panic!("must not enable swap"),
        )
        .unwrap_err();
        assert_eq!(error, "inventory failed");
    }
}
