use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::metrics::MemoryMetrics;
use crate::platform::PlatformCleaner;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanTarget {
    All,
    AllCaches,
    PageCache,
    DentriesInodes,
    CompactMemory,
    Swap,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanResult {
    pub freed_bytes: i64,
    pub before: MemoryMetrics,
    pub after: MemoryMetrics,
    pub actions_performed: Vec<String>,
    pub warnings: Vec<String>,
}

pub struct Cleaner;

impl Cleaner {
    pub fn is_privileged() -> bool {
        PlatformCleaner::is_privileged()
    }

    pub fn clean(target: CleanTarget) -> Result<CleanResult, CoreError> {
        PlatformCleaner::clean(target)
    }
}
