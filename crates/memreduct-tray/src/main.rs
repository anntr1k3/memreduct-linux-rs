use clap::Parser;
use memreduct_core::config::AppConfig;
use memreduct_core::ipc::resolve_socket_path;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::PathBuf;

mod config;
mod icon;

mod linux;

#[derive(Parser, Debug)]
#[command(name = "memreduct-tray")]
#[command(about = "System memory monitor and cleaner tray application")]
struct Args {
    /// Socket/Pipe path to connect to
    #[arg(short, long)]
    socket: Option<PathBuf>,

    /// Polling interval in seconds (default: 1.0)
    #[arg(short, long, default_value = "1.0", value_parser = memreduct_core::metrics::parse_interval)]
    interval: f64,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();
    let Some(_instance_lock) = lock_tray_instance()? else {
        return Ok(());
    };
    let socket_path = args.socket.unwrap_or_else(resolve_socket_path);

    {
        linux::run_tray(socket_path, args.interval).await?;
    }

    Ok(())
}

fn lock_tray_instance() -> io::Result<Option<File>> {
    let path = AppConfig::config_path().with_file_name("tray.lock");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err),
    }
}
