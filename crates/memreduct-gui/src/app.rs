use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use egui::{Color32, Key, Modifiers, ViewportCommand, WindowLevel};

use memreduct_core::cleaner::{CleanResult, CleanTarget, Cleaner};
use memreduct_core::config::{AppConfig, tr};
use memreduct_core::elevate::clean_with_fallback;
use memreduct_core::ipc::{IpcRequest, IpcResponse, send_ipc_request};
use memreduct_core::metrics::{MemoryMetrics, format_bytes};

use crate::ui::linux::{
    render_about_view, render_memory_view, render_settings_view, render_tab_button,
    secondary_text_color,
};
use crate::ui::memory_view::DEFAULT_CLEAN_TARGET;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Memory,
    Settings,
    About,
}

pub struct MemReductApp {
    socket_path: PathBuf,
    interval: Duration,
    config: AppConfig,
    last_config_reload: Instant,
    metrics: Option<MemoryMetrics>,
    last_fetch: Instant,
    last_msg: Option<String>,
    current_tab: Tab,
    is_cleaning: bool,
    clean_sender: Sender<Result<CleanResult, String>>,
    clean_receiver: Receiver<Result<CleanResult, String>>,
    applied_always_on_top: bool,
    initialized_window_level: bool,
    focus_rx: Option<Receiver<()>>,
    direct_access: bool,
    daemon_online: Option<bool>,
    daemon_probe: Option<Receiver<bool>>,
    last_probe: Option<Instant>,
    settings_error: Option<String>,
}

impl MemReductApp {
    pub fn new(socket_path: PathBuf, interval_secs: f64, focus_rx: Option<Receiver<()>>) -> Self {
        let (clean_sender, clean_receiver) = channel();
        let config = AppConfig::load();
        let applied_always_on_top = config.always_on_top;
        let initial_metrics = MemoryMetrics::fetch().ok();

        Self {
            socket_path,
            interval: Duration::from_secs_f64(interval_secs.max(0.5)),
            config,
            last_config_reload: Instant::now(),
            metrics: initial_metrics,
            last_fetch: Instant::now(),
            last_msg: None,
            current_tab: Tab::Memory,
            is_cleaning: false,
            clean_sender,
            clean_receiver,
            applied_always_on_top,
            initialized_window_level: false,
            focus_rx,
            direct_access: Cleaner::is_privileged(),
            daemon_online: None,
            daemon_probe: None,
            last_probe: None,
            settings_error: None,
        }
    }

    fn trigger_clean(&mut self, target: CleanTarget) {
        if self.is_cleaning {
            return;
        }

        self.is_cleaning = true;
        let tx = self.clean_sender.clone();
        let socket = self.socket_path.clone();
        let is_ru = self.config.is_russian();
        let notify = self.config.notify_on_clean;

        std::thread::spawn(move || {
            let res = clean_with_fallback(target, &socket, true).map_err(|e| e.to_string());

            if let Ok(ref clean_res) = res
                && notify
            {
                let title = tr(is_ru, "Очистка памяти", "Memory Clean");
                let body = cleanup_summary(clean_res, is_ru);
                send_notification(title, &body);
            }

            let _ = tx.send(res);
        });
    }

    fn poll_clean_result(&mut self) {
        if let Ok(res) = self.clean_receiver.try_recv() {
            self.is_cleaning = false;
            let is_ru = self.config.is_russian();

            match res {
                Ok(clean_res) => {
                    let time_str = chrono_time_str();
                    self.last_msg = Some(format!(
                        "{} ({time_str})",
                        cleanup_summary(&clean_res, is_ru)
                    ));
                    self.metrics = Some(clean_res.after);
                }
                Err(err) => {
                    self.last_msg = Some(format!("! {}", err));
                }
            }
        }
    }

    fn update_daemon_status(&mut self) {
        if self.direct_access {
            return;
        }
        if let Some(probe) = &self.daemon_probe {
            match probe.try_recv() {
                Ok(online) => self.daemon_online = Some(online),
                Err(TryRecvError::Disconnected) => self.daemon_online = Some(false),
                Err(TryRecvError::Empty) => return,
            }
            self.daemon_probe = None;
        }
        if self
            .last_probe
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(5))
        {
            let (tx, rx) = channel();
            let socket = self.socket_path.clone();
            self.daemon_probe = Some(rx);
            self.last_probe = Some(Instant::now());
            std::thread::spawn(move || {
                let online = matches!(
                    send_ipc_request(socket, &IpcRequest::Ping),
                    Ok(IpcResponse::Pong)
                );
                let _ = tx.send(online);
            });
        }
    }
}

impl eframe::App for MemReductApp {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        // egui allocates the font atlas at the full reported texture width.
        input.max_texture_side = input.max_texture_side.map(|side| side.min(2048));
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_env = "gnu")]
        if ctx.cumulative_pass_nr() == 2 {
            // Return unused glibc pages once after graphics initialization.
            unsafe { libc::malloc_trim(0) };
        }

        // Check focus requests from secondary instances
        if let Some(ref rx) = self.focus_rx
            && rx.try_recv().is_ok()
        {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        }

        // Poll completed clean requests
        self.poll_clean_result();
        self.update_daemon_status();

        // Check periodic metrics polling
        if self.last_fetch.elapsed() >= self.interval {
            if let Ok(m) = MemoryMetrics::fetch() {
                self.metrics = Some(m);
            }
            self.last_fetch = Instant::now();
        }

        if self.last_config_reload.elapsed() >= Duration::from_secs(2)
            || ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)))
        {
            self.config = AppConfig::load();
            self.last_config_reload = Instant::now();
        }

        // Apply always_on_top if changed or on initial frame
        if !self.initialized_window_level || self.applied_always_on_top != self.config.always_on_top
        {
            let level = if self.config.always_on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            };
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
            apply_window_level_platform(self.config.always_on_top);
            self.applied_always_on_top = self.config.always_on_top;
            self.initialized_window_level = true;
        }

        // Check keyboard shortcuts: Ctrl + F1 triggers clean
        let ctrl_f1 =
            ctx.input(|i| i.key_pressed(Key::F1) && i.modifiers.matches_exact(Modifiers::CTRL));
        if ctrl_f1
            && self.config.hotkey_enabled
            && !self.is_cleaning
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
        {
            self.trigger_clean(DEFAULT_CLEAN_TARGET);
        }

        let is_ru = self.config.is_russian();

        // Top Navigation Panel (Minimalist Segmented Tabs)
        let navigation = egui::TopBottomPanel::top("top_nav");

        let navigation = navigation.frame(
            egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(16, 4)),
        );
        navigation.show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);

                let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
                for (tab, label) in [
                    (Tab::Memory, tr(is_ru, "Память", "Memory")),
                    (Tab::Settings, tr(is_ru, "Настройки", "Settings")),
                    (Tab::About, tr(is_ru, "О программе", "About")),
                ] {
                    let active = self.current_tab == tab;

                    let response = render_tab_button(ui, label, active, width);

                    if response.clicked() {
                        self.current_tab = tab;
                    }
                }
            });
            ui.add_space(4.0);
        });

        // Bottom Status Bar
        let status_panel = egui::TopBottomPanel::bottom("bottom_status");

        let status_panel = status_panel.frame(
            egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(16, 4)),
        );
        status_panel.show(ctx, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                let (mode_text, indicator_color) = if self.direct_access {
                    (
                        tr(is_ru, "Прямой доступ (админ)", "Direct (admin)"),
                        Color32::LIGHT_GREEN,
                    )
                } else {
                    match self.daemon_online {
                        Some(true) => (
                            tr(is_ru, "Служба доступна", "Service available"),
                            Color32::LIGHT_GREEN,
                        ),
                        Some(false) => (
                            tr(is_ru, "Служба недоступна", "Service unavailable"),
                            Color32::LIGHT_RED,
                        ),
                        None => (
                            tr(is_ru, "Проверка службы…", "Checking service…"),
                            Color32::GRAY,
                        ),
                    }
                };

                let (indicator, _) =
                    ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(indicator.center(), 3.0, indicator_color);

                let status_color = secondary_text_color(ui);

                ui.label(
                    egui::RichText::new(mode_text)
                        .size(11.0)
                        .color(status_color),
                );
            });
            ui.add_space(3.0);
        });

        // Central Panel
        let panel = egui::CentralPanel::default();

        let panel = panel.frame(
            egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(16, 12)),
        );
        panel.show(ctx, |ui| match self.current_tab {
            Tab::Memory => {
                let action = render_memory_view(
                    ui,
                    self.metrics.as_ref(),
                    self.is_cleaning,
                    self.last_msg.as_deref(),
                    is_ru,
                    self.direct_access,
                    self.config.hotkey_enabled,
                );
                if let Some(target) = action {
                    self.trigger_clean(target);
                }
            }
            Tab::Settings => {
                let before = self.config.clone();
                let changed = render_settings_view(ui, &mut self.config, is_ru);
                if changed {
                    self.settings_error = self.config.save_changes(&before).err().map(|err| {
                        self.config = before;
                        err.to_string()
                    });
                    if self.applied_always_on_top != self.config.always_on_top {
                        let level = if self.config.always_on_top {
                            WindowLevel::AlwaysOnTop
                        } else {
                            WindowLevel::Normal
                        };
                        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
                        apply_window_level_platform(self.config.always_on_top);
                        self.applied_always_on_top = self.config.always_on_top;
                    }
                }
                if let Some(err) = &self.settings_error {
                    ui.colored_label(Color32::LIGHT_RED, err);
                }
            }
            Tab::About => {
                render_about_view(ui, is_ru);
            }
        });

        // Request next frame repaint for real-time polling
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn apply_window_level_platform(always_on_top: bool) {
    {
        std::thread::spawn(move || {
            // Give window manager a moment to map the window
            std::thread::sleep(Duration::from_millis(150));
            if let Ok(output) = std::process::Command::new("xwininfo")
                .arg("-root")
                .arg("-tree")
                .output()
                && let Ok(tree_str) = String::from_utf8(output.stdout)
            {
                for line in tree_str.lines() {
                    if line.contains("\"memreduct-gui\"")
                        && line.contains("Mem Reduct")
                        && let Some(win_id) = line.split_whitespace().next()
                    {
                        update_x11_window_state_above(win_id, always_on_top);
                        break;
                    }
                }
            }
        });
    }
}

fn update_x11_window_state_above(win_id: &str, always_on_top: bool) {
    let output = std::process::Command::new("xprop")
        .args(["-id", win_id, "_NET_WM_STATE"])
        .output();
    let mut current_atoms: Vec<String> = Vec::new();
    if let Ok(out) = output
        && let Ok(s) = String::from_utf8(out.stdout)
        && let Some(idx) = s.find('=')
    {
        for part in s[idx + 1..].split(',') {
            let atom = part.trim();
            if !atom.is_empty() && !atom.starts_with("not found") {
                current_atoms.push(atom.to_string());
            }
        }
    }

    if always_on_top {
        if !current_atoms.iter().any(|a| a == "_NET_WM_STATE_ABOVE") {
            current_atoms.push("_NET_WM_STATE_ABOVE".to_string());
        }
    } else {
        current_atoms.retain(|a| a != "_NET_WM_STATE_ABOVE");
    }

    if current_atoms.is_empty() {
        let _ = std::process::Command::new("xprop")
            .args(["-id", win_id, "-remove", "_NET_WM_STATE"])
            .status();
    } else {
        let atoms_val = current_atoms.join(", ");
        let _ = std::process::Command::new("xprop")
            .args([
                "-id",
                win_id,
                "-f",
                "_NET_WM_STATE",
                "32a",
                "-set",
                "_NET_WM_STATE",
                &atoms_val,
            ])
            .status();
    }
}

fn cleanup_summary(result: &CleanResult, is_ru: bool) -> String {
    let before = format_bytes(result.before.available_bytes);
    let after = format_bytes(result.after.available_bytes);
    let outcome = if !result.warnings.is_empty() {
        result.warnings.join("; ")
    } else if result.actions_performed.is_empty() {
        tr(is_ru, "Очистка не выполнена", "No cleanup action completed").into()
    } else {
        tr(is_ru, "Операция завершена", "Operation finished").into()
    };
    let available = tr(is_ru, "Доступно ОЗУ", "Available RAM");
    format!("{outcome}\n{available}: {before} → {after}")
}

fn chrono_time_str() -> String {
    use std::time::SystemTime;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let secs = now % 60;
    let mins = (now / 60) % 60;
    let hours = (now / 3600) % 24;
    format!("{:02}:{:02}:{:02}", hours, mins, secs)
}

fn send_notification(summary: &str, body: &str) {
    {
        let _ = std::process::Command::new("notify-send")
            .arg("-a")
            .arg("Mem Reduct")
            .arg(summary)
            .arg(body)
            .arg("-i")
            .arg("utilities-system-monitor")
            .spawn();
    }
}
