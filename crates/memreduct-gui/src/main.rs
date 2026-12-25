use clap::Parser;
use eframe::NativeOptions;
use memreduct_core::cleaner::Cleaner;
use memreduct_core::ipc::resolve_socket_path;
use std::path::PathBuf;

mod app;
mod icon;
mod instance;

mod ui;

use app::MemReductApp;
use icon::generate_app_icon;
use instance::{ensure_tray_running, setup_single_instance_or_focus, window_title};

use ui::linux::configure_egui_style;

#[derive(Parser, Debug)]
#[command(name = "memreduct-gui")]
#[command(about = "Compact system memory monitor and cleaner graphical window")]
struct Args {
    /// Socket/Pipe path to connect to daemon
    #[arg(short, long)]
    socket: Option<PathBuf>,

    /// Polling interval in seconds (default: 1.0)
    #[arg(short, long, default_value = "1.0", value_parser = memreduct_core::metrics::parse_interval)]
    interval: f64,

    /// Do not automatically spawn memreduct-tray
    #[arg(long)]
    no_tray: bool,
}

fn main() -> Result<(), eframe::Error> {
    {
        // On Linux under Wayland (GNOME Mutter / KDE Wayland), the xdg-shell specification
        // intentionally prevents unprivileged clients from setting "Always On Top"
        // (winit's set_window_level on Wayland is a no-op stub).
        // By unsetting WAYLAND_DISPLAY when DISPLAY is present, winit falls back to X11/XWayland,
        // where WindowLevel::AlwaysOnTop (_NET_WM_STATE_ABOVE) and window focusing work reliably.
        // Only do this when the X11 helper tools are actually available; otherwise keep the
        // native Wayland session instead of losing it for a feature that cannot work.
        let x11_helpers_available = ["xwininfo", "xprop"].iter().all(|tool| {
            std::env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file()))
                .unwrap_or(false)
        });
        if std::env::var("DISPLAY").is_ok() && x11_helpers_available {
            unsafe {
                std::env::remove_var("WAYLAND_DISPLAY");
            }
        }
    }

    tracing_subscriber::fmt::init();
    let args = Args::parse();

    // 1. Single Instance check: if already running, focus existing window and exit
    let focus_rx = match setup_single_instance_or_focus() {
        Some(rx) => rx,
        None => return Ok(()),
    };

    // 2. Ensure system tray indicator is active in the background
    if !args.no_tray && !Cleaner::is_privileged() {
        ensure_tray_running();
    }

    let socket_path = args.socket.unwrap_or_else(resolve_socket_path);
    let initial_config = memreduct_core::AppConfig::load();
    let initial_level = if initial_config.always_on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    };

    let viewport = egui::ViewportBuilder::default()
        .with_app_id("memreduct")
        .with_title(window_title())
        .with_window_level(initial_level)
        .with_icon(generate_app_icon());

    let viewport = {
        const SIZE: [f32; 2] = [420.0, 600.0];
        viewport
            .with_inner_size(SIZE)
            .with_min_inner_size(SIZE)
            .with_max_inner_size(SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
    };

    let native_options = NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Mem Reduct",
        native_options,
        Box::new(move |cc| {
            configure_egui_style(&cc.egui_ctx);
            Ok(Box::new(MemReductApp::new(
                socket_path,
                args.interval,
                Some(focus_rx),
            )))
        }),
    )
}
