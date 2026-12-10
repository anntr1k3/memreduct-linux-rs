use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::error::CoreError;
use crate::metrics::{MemoryMetrics, PsiMetrics, PsiWindow, ZramMetrics};

pub fn fetch_metrics() -> Result<MemoryMetrics, CoreError> {
    let meminfo_str = fs::read_to_string("/proc/meminfo")?;
    let mut metrics = parse_meminfo(&meminfo_str)?;

    metrics.psi = parse_psi_file("/proc/pressure/memory").ok();
    metrics.zram = scan_zram_devices();

    Ok(metrics)
}

pub fn parse_meminfo(content: &str) -> Result<MemoryMetrics, CoreError> {
    let mut raw: HashMap<&str, u64> = HashMap::new();

    for line in content.lines() {
        let mut parts = line.splitn(2, ':');
        if let (Some(key), Some(rest)) = (parts.next(), parts.next()) {
            let key = key.trim();
            let num_str = rest.split_whitespace().next().unwrap_or("0");
            if let Ok(val) = num_str.parse::<u64>() {
                // /proc/meminfo gives numbers in kB unless specified otherwise
                raw.insert(key, val * 1024);
            }
        }
    }

    let total_bytes = *raw
        .get("MemTotal")
        .ok_or(CoreError::MissingField("MemTotal"))?;
    let free_bytes = *raw.get("MemFree").unwrap_or(&0);

    // MemAvailable was added in Linux 3.14. Fallback calculation if missing:
    let available_bytes = match raw.get("MemAvailable") {
        Some(&avail) => avail,
        None => {
            let buffers = *raw.get("Buffers").unwrap_or(&0);
            let cached = *raw.get("Cached").unwrap_or(&0);
            free_bytes + buffers + cached
        }
    };

    let used_bytes = total_bytes.saturating_sub(available_bytes);

    let buffers_bytes = *raw.get("Buffers").unwrap_or(&0);
    let cached_bytes = *raw.get("Cached").unwrap_or(&0);
    let swap_cached_bytes = *raw.get("SwapCached").unwrap_or(&0);
    let active_bytes = *raw.get("Active").unwrap_or(&0);
    let inactive_bytes = *raw.get("Inactive").unwrap_or(&0);
    let shmem_bytes = *raw.get("Shmem").unwrap_or(&0);
    let slab_bytes = *raw.get("Slab").unwrap_or(&0);
    let sreclaimable_bytes = *raw.get("SReclaimable").unwrap_or(&0);
    let sunreclaim_bytes = *raw.get("SUnreclaim").unwrap_or(&0);
    let dirty_bytes = *raw.get("Dirty").unwrap_or(&0);
    let writeback_bytes = *raw.get("Writeback").unwrap_or(&0);
    let anon_pages_bytes = *raw.get("AnonPages").unwrap_or(&0);
    let mapped_bytes = *raw.get("Mapped").unwrap_or(&0);
    let kreclaimable_bytes = *raw.get("KReclaimable").unwrap_or(&sreclaimable_bytes);

    let swap_total_bytes = *raw.get("SwapTotal").unwrap_or(&0);
    let swap_free_bytes = *raw.get("SwapFree").unwrap_or(&0);
    let swap_used_bytes = swap_total_bytes.saturating_sub(swap_free_bytes);

    // Reclaimable cache = Buffers + Cached (minus Shmem) + SReclaimable
    let file_cache = cached_bytes.saturating_sub(shmem_bytes);
    let reclaimable_cache_bytes = buffers_bytes + file_cache + sreclaimable_bytes;

    Ok(MemoryMetrics {
        total_bytes,
        free_bytes,
        available_bytes,
        used_bytes,
        buffers_bytes,
        cached_bytes,
        swap_cached_bytes,
        active_bytes,
        inactive_bytes,
        shmem_bytes,
        slab_bytes,
        sreclaimable_bytes,
        sunreclaim_bytes,
        dirty_bytes,
        writeback_bytes,
        anon_pages_bytes,
        mapped_bytes,
        kreclaimable_bytes,
        swap_total_bytes,
        swap_free_bytes,
        swap_used_bytes,
        swap_metrics_available: true,
        reclaimable_cache_bytes,
        psi: None,
        zram: Vec::new(),
    })
}

pub fn parse_psi_file<P: AsRef<Path>>(path: P) -> Result<PsiMetrics, CoreError> {
    let content = fs::read_to_string(path)?;
    parse_psi_str(&content)
}

pub fn parse_psi_str(content: &str) -> Result<PsiMetrics, CoreError> {
    let mut some = None;
    let mut full = None;

    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }

        let prefix = parts[0];
        let mut avg10 = 0.0;
        let mut avg60 = 0.0;
        let mut avg300 = 0.0;
        let mut total_us = 0;

        for part in &parts[1..] {
            let mut kv = part.split('=');
            if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
                match k {
                    "avg10" => avg10 = v.parse::<f64>().unwrap_or(0.0),
                    "avg60" => avg60 = v.parse::<f64>().unwrap_or(0.0),
                    "avg300" => avg300 = v.parse::<f64>().unwrap_or(0.0),
                    "total" => total_us = v.parse::<u64>().unwrap_or(0),
                    _ => {}
                }
            }
        }

        let window = PsiWindow {
            avg10,
            avg60,
            avg300,
            total_us,
        };

        match prefix {
            "some" => some = Some(window),
            "full" => full = Some(window),
            _ => {}
        }
    }

    if let (Some(some), Some(full)) = (some, full) {
        Ok(PsiMetrics { some, full })
    } else {
        Err(CoreError::MissingField("psi format incomplete"))
    }
}

pub fn scan_zram_devices() -> Vec<ZramMetrics> {
    let mut zrams = Vec::new();
    let block_dir = Path::new("/sys/block");
    if !block_dir.exists() {
        return zrams;
    }

    if let Ok(entries) = fs::read_dir(block_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("zram") {
                let dev_path = entry.path();
                let disk_size = read_sysfs_u64(&dev_path.join("disksize")).unwrap_or(0);
                let usage = fs::read_to_string(dev_path.join("mm_stat"))
                    .ok()
                    .and_then(|value| parse_zram_mm_stat(&value));
                if disk_size > 0
                    && let Some((orig_size, compr_size, mem_used)) = usage
                {
                    zrams.push(ZramMetrics {
                        device: name,
                        disk_size_bytes: disk_size,
                        orig_data_bytes: orig_size,
                        compr_data_bytes: compr_size,
                        mem_used_bytes: mem_used,
                    });
                }
            }
        }
    }

    zrams
}

fn parse_zram_mm_stat(value: &str) -> Option<(u64, u64, u64)> {
    let mut fields = value.split_whitespace();
    Some((
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ))
}

fn read_sysfs_u64(path: &Path) -> Option<u64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

#[cfg(test)]
mod tests {
    use super::parse_zram_mm_stat;

    #[test]
    fn reads_usage_from_the_first_three_mm_stat_fields() {
        assert_eq!(
            parse_zram_mm_stat(" 65536  32768  36864 0 0 2 1\n"),
            Some((65536, 32768, 36864))
        );
        assert_eq!(parse_zram_mm_stat("65536 x 36864"), None);
        assert_eq!(parse_zram_mm_stat("65536 32768"), None);
    }
}
