use serde::{Deserialize, Serialize};

use crate::cleaner::{CleanResult, CleanTarget};
use crate::metrics::MemoryMetrics;
use crate::platform;

pub use platform::{resolve_socket_path, send_ipc_request};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum IpcRequest {
    Ping,
    GetMetrics,
    Clean(CleanTarget),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum IpcResponse {
    Pong,
    Metrics(Box<MemoryMetrics>),
    CleanResult(Box<CleanResult>),
    Error(String),
}
