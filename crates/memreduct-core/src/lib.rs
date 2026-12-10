pub mod autoclean;
pub mod cleaner;
pub mod config;
pub mod elevate;
pub mod error;
pub mod ipc;
pub mod metrics;
pub mod platform;

pub use cleaner::{CleanResult, CleanTarget, Cleaner};
pub use config::{AppConfig, TrayConfig, tr};
pub use error::CoreError;
pub use ipc::{IpcRequest, IpcResponse, resolve_socket_path, send_ipc_request};
pub use metrics::{MemoryMetrics, PsiMetrics, ZramMetrics, format_bytes};
