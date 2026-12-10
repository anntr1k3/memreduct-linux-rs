use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::metrics::MemoryMetrics;
use crate::platform::PlatformCleaner;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanTarget {
    // Cross-platform
    All,
    AllCaches,

    // Linux specific
    PageCache,
    DentriesInodes,
    CompactMemory,
    Swap,

    // Windows specific
    StandbyList,
    StandbyPriority0,
    ModifiedPageList,
    WorkingSets,
    SystemFileCache,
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
