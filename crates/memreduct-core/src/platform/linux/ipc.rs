use serde_json;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::error::CoreError;
use crate::ipc::{IpcRequest, IpcResponse};

pub const DEFAULT_SYSTEM_SOCKET: &str = "/run/memreduct/memreduct.sock";
pub fn resolve_socket_path() -> PathBuf {
    PathBuf::from(DEFAULT_SYSTEM_SOCKET)
}

pub fn send_ipc_request<P: AsRef<Path>>(
    socket_path: P,
    request: &IpcRequest,
) -> Result<IpcResponse, CoreError> {
    let mut stream =
        UnixStream::connect(socket_path.as_ref()).map_err(|source| CoreError::IpcConnect {
            path: socket_path.as_ref().to_path_buf(),
            source,
        })?;

    // Protect background threads against deadlocks if the daemon hangs or blocks
    stream.set_read_timeout(Some(std::time::Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(5)))?;

    let mut payload = serde_json::to_vec(request)?;
    payload.push(b'\n');

    stream.write_all(&payload)?;
    stream.flush()?;

    const MAX_RESPONSE: u64 = 1024 * 1024;
    let mut reader = BufReader::new(stream.take(MAX_RESPONSE));
    let mut response_line = Vec::new();
    reader.read_until(b'\n', &mut response_line)?;
    if !response_line.ends_with(b"\n") {
        return Err(CoreError::Ipc(
            "Incomplete or oversized daemon response".into(),
        ));
    }

    let response: IpcResponse = serde_json::from_slice(&response_line)?;
    Ok(response)
}
