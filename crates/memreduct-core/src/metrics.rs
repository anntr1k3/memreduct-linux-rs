use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::platform::fetch_metrics;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PsiWindow {
    pub avg10: f64,
    pub avg60: f64,
    pub avg300: f64,
    pub total_us: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PsiMetrics {
    pub some: PsiWindow,
    pub full: PsiWindow,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ZramMetrics {
    pub device: String,
    pub disk_size_bytes: u64,
    pub orig_data_bytes: u64,
    pub compr_data_bytes: u64,
    pub mem_used_bytes: u64,
}

impl ZramMetrics {
    pub fn compression_ratio(&self) -> f64 {
        if self.compr_data_bytes == 0 {
            1.0
        } else {
            self.orig_data_bytes as f64 / self.compr_data_bytes as f64
        }
    }

    pub fn space_saved_bytes(&self) -> u64 {
        self.orig_data_bytes.saturating_sub(self.compr_data_bytes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryMetrics {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,

    pub buffers_bytes: u64,
    pub cached_bytes: u64,
    pub swap_cached_bytes: u64,
    pub active_bytes: u64,
    pub inactive_bytes: u64,
    pub shmem_bytes: u64,
    pub slab_bytes: u64,
    pub sreclaimable_bytes: u64,
    pub sunreclaim_bytes: u64,
    pub dirty_bytes: u64,
    pub writeback_bytes: u64,
    pub anon_pages_bytes: u64,
    pub mapped_bytes: u64,
    pub kreclaimable_bytes: u64,

    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
    pub swap_used_bytes: u64,
    #[serde(default = "swap_metrics_available_by_default")]
    pub swap_metrics_available: bool,

    pub reclaimable_cache_bytes: u64,

    pub psi: Option<PsiMetrics>,
    pub zram: Vec<ZramMetrics>,
}

fn swap_metrics_available_by_default() -> bool {
    true
}

impl MemoryMetrics {
    pub fn used_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64) * 100.0
        }
    }

    pub fn available_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.available_bytes as f64 / self.total_bytes as f64) * 100.0
        }
    }

    pub fn cached_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.cached_bytes as f64 / self.total_bytes as f64) * 100.0
        }
    }

    pub fn swap_used_percent(&self) -> f64 {
        if self.swap_total_bytes == 0 {
            0.0
        } else {
            (self.swap_used_bytes as f64 / self.swap_total_bytes as f64) * 100.0
        }
    }

    pub fn fetch() -> Result<Self, CoreError> {
        fetch_metrics()
    }
}

pub fn parse_interval(input: &str) -> Result<f64, &'static str> {
    let seconds: f64 = input.parse().map_err(|_| "expected seconds")?;
    if seconds <= 0.0 || std::time::Duration::try_from_secs_f64(seconds).is_err() {
        return Err("expected a positive, finite interval within the supported range");
    }
    Ok(seconds)
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_meminfo() {
        let sample = r#"
MemTotal:       16240212 kB
MemFree:          833536 kB
MemAvailable:   11283920 kB
Buffers:          344168 kB
Cached:         10825728 kB
SwapCached:        14232 kB
Active:          8432100 kB
Inactive:        6120340 kB
Shmem:            240100 kB
Slab:             684900 kB
SReclaimable:     387200 kB
SUnreclaim:       297700 kB
Dirty:             15920 kB
Writeback:             0 kB
AnonPages:       3420100 kB
Mapped:          1240100 kB
SwapTotal:       4194300 kB
SwapFree:        4051980 kB
"#;
        let m = crate::platform::linux::metrics::parse_meminfo(sample).unwrap();
        assert_eq!(m.total_bytes, 16240212 * 1024);
        assert_eq!(m.available_bytes, 11283920 * 1024);
        assert_eq!(m.swap_used_bytes, (4194300 - 4051980) * 1024);
    }

    #[test]
    fn old_ipc_metrics_decode_with_swap_available() {
        let sample = crate::platform::linux::metrics::parse_meminfo("MemTotal: 1024 kB").unwrap();
        let mut payload = serde_json::to_value(sample).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .remove("swap_metrics_available");
        let decoded: MemoryMetrics = serde_json::from_value(payload).unwrap();
        assert!(decoded.swap_metrics_available);
        assert_eq!(decoded.swap_total_bytes, 0);
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.00 GiB");
    }
}
