use ksni::menu::{MenuItem, StandardItem, SubMenu};
use ksni::{Icon, ToolTip, Tray, TrayMethods};
use memreduct_core::autoclean::Autoclean;
use memreduct_core::cleaner::{CleanResult, CleanTarget};
use memreduct_core::elevate::clean_with_fallback;
use memreduct_core::metrics::{MemoryMetrics, format_bytes};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::time::sleep;
use tracing::info;

use crate::config::{TrayConfig, tr};
use crate::icon::generate_icon_pixels;

struct CleanOutcome {
    is_auto: bool,
    result: Result<CleanResult, String>,
}

pub struct MemReductTray {
    metrics: Option<MemoryMetrics>,
    socket_path: PathBuf,
    config: Arc<Mutex<TrayConfig>>,
    last_cleaned_msg: Option<String>,
    autoclean: Autoclean,
    last_config_reload: Instant,
    clean_in_flight: Arc<AtomicBool>,
    clean_result: Arc<Mutex<Option<CleanOutcome>>>,
}

impl MemReductTray {
    pub fn new(socket_path: PathBuf) -> Self {
        let metrics = MemoryMetrics::fetch().ok();
        let config = Arc::new(Mutex::new(TrayConfig::load()));
        Self {
            metrics,
            socket_path,
            config,
            last_cleaned_msg: None,
            autoclean: Autoclean::new(Instant::now()),
            last_config_reload: Instant::now(),
            clean_in_flight: Arc::new(AtomicBool::new(false)),
            clean_result: Arc::new(Mutex::new(None)),
        }
    }

    pub fn update_metrics(&mut self) {
        self.poll_clean_result();

        if self.last_config_reload.elapsed() >= Duration::from_secs(2) {
            self.last_config_reload = Instant::now();
            let new_cfg = TrayConfig::load();
            *self.config.lock().unwrap() = new_cfg;
        }

        if let Ok(m) = MemoryMetrics::fetch() {
            let cfg = { self.config.lock().unwrap().clone() };

            if self
                .autoclean
                .should_clean(Instant::now(), m.used_percent(), &cfg)
            {
                self.trigger_clean(CleanTarget::AllCaches, true);
            }

            self.metrics = Some(m);
        }
    }

    /// Cleanup runs on a worker thread so a slow daemon or a pkexec prompt
    /// cannot freeze the tray's D-Bus event loop. A second request is ignored
    /// until the current one finishes.
    fn trigger_clean(&mut self, target: CleanTarget, is_auto: bool) {
        if self.clean_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        self.autoclean.record_attempt(Instant::now());

        let socket = self.socket_path.clone();
        let result_slot = Arc::clone(&self.clean_result);
        let in_flight = Arc::clone(&self.clean_in_flight);
        std::thread::spawn(move || {
            let result = clean_with_fallback(target, &socket, !is_auto).map_err(|e| e.to_string());
            *result_slot.lock().unwrap() = Some(CleanOutcome { is_auto, result });
            in_flight.store(false, Ordering::SeqCst);
        });
    }

    fn poll_clean_result(&mut self) {
        let Some(outcome) = self.clean_result.lock().unwrap().take() else {
            return;
        };

        if let Ok(ref clean_res) = outcome.result {
            let freed_str = format_bytes(clean_res.freed_bytes.max(0) as u64);
            self.last_cleaned_msg = Some(format!("Freed {}", freed_str));

            let cfg = { self.config.lock().unwrap().clone() };
            if cfg.notify_on_clean {
                let is_ru = cfg.is_russian();
                let prefix = if outcome.is_auto {
                    tr(is_ru, "Автоочистка памяти", "Autoclean Memory")
                } else {
                    tr(is_ru, "Очистка памяти", "Memory Clean")
                };
                let body = if is_ru {
                    format!(
                        "Освобождено: {}\nЗанято: {:.1}% ({})",
                        freed_str,
                        clean_res.after.used_percent(),
                        format_bytes(clean_res.after.used_bytes)
                    )
                } else {
                    format!(
                        "Freed: {}\nUsed: {:.1}% ({})",
                        freed_str,
                        clean_res.after.used_percent(),
                        format_bytes(clean_res.after.used_bytes)
                    )
                };
                send_desktop_notification(prefix, &body);
            }
        } else if let Err(err) = &outcome.result
            && !outcome.is_auto
        {
            let cfg = self.config.lock().unwrap();
            let title = tr(
                cfg.is_russian(),
                "Ошибка очистки памяти",
                "Memory cleaning failed",
            );
            self.last_cleaned_msg = Some(format!("{title}: {err}"));
            if cfg.notify_on_clean {
                send_desktop_notification(title, err);
            }
        }
    }

    fn generate_icon(&self) -> Icon {
        let pct = self
            .metrics
            .as_ref()
            .map(|m| m.used_percent().round() as u32)
            .unwrap_or(0);

        let pixels = generate_icon_pixels(pct);
        Icon {
            width: 24,
            height: 24,
            data: pixels,
        }
    }
}

fn spawn_gui() {
    if let Some(gui_path) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("memreduct-gui")))
        .filter(|p| p.exists())
    {
        let _ = Command::new(gui_path).spawn();
        return;
    }
    let _ = Command::new("memreduct-gui").spawn();
}

fn send_desktop_notification(summary: &str, body: &str) {
    let _ = Command::new("notify-send")
        .arg("-a")
        .arg("Mem Reduct")
        .arg(summary)
        .arg(body)
        .arg("-i")
        .arg("utilities-system-monitor")
        .spawn();
}

impl Tray for MemReductTray {
    fn id(&self) -> String {
        "memreduct-tray".into()
    }

    fn title(&self) -> String {
        "Mem Reduct".into()
    }

    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![self.generate_icon()]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        spawn_gui();
    }

    fn tool_tip(&self) -> ToolTip {
        let cfg = { self.config.lock().unwrap().clone() };
        let is_ru = cfg.is_russian();

        if let Some(m) = &self.metrics {
            let desc = if is_ru {
                format!(
                    "Занято ОЗУ: {:.1}%\nДоступно: {}\nВсего: {}\nКэши: {}",
                    m.used_percent(),
                    format_bytes(m.available_bytes),
                    format_bytes(m.total_bytes),
                    format_bytes(m.reclaimable_cache_bytes)
                )
            } else {
                format!(
                    "RAM Used: {:.1}%\nAvailable: {}\nTotal: {}\nCaches: {}",
                    m.used_percent(),
                    format_bytes(m.available_bytes),
                    format_bytes(m.total_bytes),
                    format_bytes(m.reclaimable_cache_bytes)
                )
            };

            ToolTip {
                title: "Mem Reduct".into(),
                description: desc,
                icon_name: String::new(),
                icon_pixmap: vec![self.generate_icon()],
            }
        } else {
            ToolTip {
                title: "Mem Reduct".into(),
                description: tr(
                    is_ru,
                    "Мониторинг оперативной памяти...",
                    "Monitoring system memory...",
                )
                .into(),
                icon_name: String::new(),
                icon_pixmap: vec![self.generate_icon()],
            }
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();
        let cfg = { self.config.lock().unwrap().clone() };
        let is_ru = cfg.is_russian();

        items.push(
            StandardItem {
                label: tr(is_ru, "Открыть Mem Reduct", "Open Mem Reduct").into(),
                activate: Box::new(|_| {
                    spawn_gui();
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);

        if let Some(m) = &self.metrics {
            let header = format!(
                "{}: {:.1}% ({} / {})",
                tr(is_ru, "ОЗУ", "RAM"),
                m.used_percent(),
                format_bytes(m.used_bytes),
                format_bytes(m.total_bytes)
            );
            items.push(
                StandardItem {
                    label: header,
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );

            items.push(
                StandardItem {
                    label: format!(
                        "{}: {}",
                        tr(is_ru, "Доступно", "Available"),
                        format_bytes(m.available_bytes)
                    ),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );

            items.push(
                StandardItem {
                    label: format!(
                        "{}: {}",
                        tr(is_ru, "Кэши", "Caches"),
                        format_bytes(m.reclaimable_cache_bytes)
                    ),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );

            if m.swap_total_bytes > 0 {
                items.push(
                    StandardItem {
                        label: format!(
                            "{}: {} / {}",
                            tr(is_ru, "Swap", "Swap"),
                            format_bytes(m.swap_used_bytes),
                            format_bytes(m.swap_total_bytes)
                        ),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        if let Some(msg) = &self.last_cleaned_msg {
            items.push(MenuItem::Separator);
            items.push(
                StandardItem {
                    label: format!("{}: {}", tr(is_ru, "Очистка", "Clean"), msg),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(MenuItem::Separator);

        // Actions
        items.push(
            StandardItem {
                label: tr(is_ru, "Очистить кэши", "Clean Caches").into(),
                activate: Box::new(|this: &mut Self| {
                    this.trigger_clean(CleanTarget::AllCaches, false);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: tr(
                    is_ru,
                    "Полная очистка (Кэши + дефрагментация)",
                    "Full Clean (Caches + Compact)",
                )
                .into(),
                activate: Box::new(|this: &mut Self| {
                    this.trigger_clean(CleanTarget::All, false);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: tr(
                    is_ru,
                    "Дефрагментация памяти (HugePages)",
                    "Compact Memory (HugePages)",
                )
                .into(),
                activate: Box::new(|this: &mut Self| {
                    this.trigger_clean(CleanTarget::CompactMemory, false);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: tr(is_ru, "Безопасный сброс Swap", "Safe Swap Reset").into(),
                activate: Box::new(|this: &mut Self| {
                    this.trigger_clean(CleanTarget::Swap, false);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(MenuItem::Separator);

        // Autoclean Submenu
        // 3. Settings Submenu Components
        // 3a. Threshold Submenu
        let mut threshold_items: Vec<MenuItem<Self>> = Vec::new();
        let is_thresh_off = !cfg.threshold_enabled;
        let cfg_th_off = self.config.clone();
        threshold_items.push(
            StandardItem {
                label: format!(
                    "{} {}",
                    if is_thresh_off { "✔" } else { " " },
                    tr(is_ru, "Отключено", "Disabled")
                ),
                activate: Box::new(move |_| {
                    let mut c = cfg_th_off.lock().unwrap();
                    c.set_threshold(None);
                }),
                ..Default::default()
            }
            .into(),
        );
        for &pct in &[60.0, 70.0, 75.0, 80.0, 85.0, 90.0] {
            let is_cur = cfg.threshold_enabled && (cfg.threshold_pct - pct).abs() < 0.1;
            let cfg_clone = self.config.clone();
            threshold_items.push(
                StandardItem {
                    label: format!("{} {}%", if is_cur { "✔" } else { " " }, pct as u32),
                    activate: Box::new(move |_| {
                        let mut c = cfg_clone.lock().unwrap();
                        c.set_threshold(Some(pct));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        let threshold_submenu = SubMenu {
            label: if cfg.threshold_enabled {
                format!(
                    "{}: {}%",
                    tr(is_ru, "Порог автоочистки ОЗУ", "RAM Threshold Autoclean"),
                    cfg.threshold_pct as u32
                )
            } else {
                tr(
                    is_ru,
                    "Порог автоочистки ОЗУ (Выкл)",
                    "RAM Threshold Autoclean (Off)",
                )
                .to_string()
            },
            submenu: threshold_items,
            ..Default::default()
        };

        // 3b. Timer Submenu
        let mut timer_items: Vec<MenuItem<Self>> = Vec::new();
        let is_timer_off = !cfg.timer_enabled;
        let cfg_tim_off = self.config.clone();
        timer_items.push(
            StandardItem {
                label: format!(
                    "{} {}",
                    if is_timer_off { "✔" } else { " " },
                    tr(is_ru, "Отключено", "Disabled")
                ),
                activate: Box::new(move |_| {
                    let mut c = cfg_tim_off.lock().unwrap();
                    c.set_timer(None);
                }),
                ..Default::default()
            }
            .into(),
        );
        for &mins in &[5, 10, 15, 30, 60] {
            let is_cur = cfg.timer_enabled && cfg.timer_minutes == mins;
            let cfg_clone = self.config.clone();
            let item_label = format!(
                "{} {} {}",
                if is_cur { "✔" } else { " " },
                mins,
                tr(is_ru, "минут", "minutes")
            );
            timer_items.push(
                StandardItem {
                    label: item_label,
                    activate: Box::new(move |_| {
                        let mut c = cfg_clone.lock().unwrap();
                        c.set_timer(Some(mins));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        let timer_submenu = SubMenu {
            label: if cfg.timer_enabled {
                format!(
                    "{}: {} {}",
                    tr(is_ru, "Очистка по таймеру", "Timer Autoclean"),
                    cfg.timer_minutes,
                    tr(is_ru, "мин", "min")
                )
            } else {
                tr(is_ru, "Очистка по таймеру (Выкл)", "Timer Autoclean (Off)").to_string()
            },
            submenu: timer_items,
            ..Default::default()
        };

        // 3c. Autostart
        let cfg_autostart = self.config.clone();
        let autostart_item = StandardItem {
            label: format!(
                "{} {}",
                if cfg.autostart { "✔" } else { " " },
                tr(
                    is_ru,
                    "🚀 Автозапуск при входе в систему",
                    "🚀 Start on login"
                )
            ),
            activate: Box::new(move |_| {
                let mut c = cfg_autostart.lock().unwrap();
                c.edit(|cfg| cfg.autostart = !cfg.autostart);
            }),
            ..Default::default()
        };

        // 3d. Notifications
        let cfg_notify = self.config.clone();
        let notify_item = StandardItem {
            label: format!(
                "{} {}",
                if cfg.notify_on_clean { "✔" } else { " " },
                tr(
                    is_ru,
                    "🔔 Всплывающие уведомления",
                    "🔔 Desktop Notifications"
                )
            ),
            activate: Box::new(move |_| {
                let mut c = cfg_notify.lock().unwrap();
                c.edit(|cfg| cfg.notify_on_clean = !cfg.notify_on_clean);
            }),
            ..Default::default()
        };

        // 3e. Hotkey Guide for Linux
        let hotkey_item = StandardItem {
            label: tr(
                is_ru,
                "⌨ Горячая клавиша: Ctrl+F1",
                "⌨ Global Hotkey: Ctrl+F1",
            )
            .into(),
            activate: Box::new(move |_| {
                send_desktop_notification(
                    "Mem Reduct Hotkey",
                    "GNOME/KDE: Settings -> Keyboard -> Custom Shortcut: 'memreduct clean --all --notify' (Ctrl+F1)",
                );
            }),
            ..Default::default()
        };

        let cfg_lang_ru = self.config.clone();
        let cfg_lang_en = self.config.clone();
        let cfg_lang_auto = self.config.clone();

        let cur_lang = cfg.language.to_lowercase();
        let is_lang_ru = cur_lang == "ru";
        let is_lang_en = cur_lang == "en";
        let is_lang_auto = cur_lang == "auto" || (!is_lang_ru && !is_lang_en);

        let lang_menu = SubMenu {
            label: tr(is_ru, "Язык интерфейса", "Language").into(),
            submenu: vec![
                StandardItem {
                    label: format!("{} Русский", if is_lang_ru { "✔" } else { " " }),
                    activate: Box::new(move |_| {
                        let mut c = cfg_lang_ru.lock().unwrap();
                        if c.edit(|cfg| cfg.language = "ru".into()) {
                            send_desktop_notification(
                                "Mem Reduct",
                                "Язык интерфейса изменен на Русский",
                            );
                        }
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: format!("{} English", if is_lang_en { "✔" } else { " " }),
                    activate: Box::new(move |_| {
                        let mut c = cfg_lang_en.lock().unwrap();
                        if c.edit(|cfg| cfg.language = "en".into()) {
                            send_desktop_notification(
                                "Mem Reduct",
                                "Interface language changed to English",
                            );
                        }
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: format!(
                        "{} {}",
                        if is_lang_auto { "✔" } else { " " },
                        tr(is_ru, "Авто (как в системе)", "Auto (System)")
                    ),
                    activate: Box::new(move |_| {
                        let mut c = cfg_lang_auto.lock().unwrap();
                        if !c.edit(|cfg| cfg.language = "auto".into()) {
                            return;
                        }
                        let ru_now = c.is_russian();
                        send_desktop_notification(
                            "Mem Reduct",
                            tr(
                                ru_now,
                                "Язык интерфейса: Авто (как в системе)",
                                "Interface language: Auto (System)",
                            ),
                        );
                    }),
                    ..Default::default()
                }
                .into(),
            ],
            ..Default::default()
        };

        items.push(
            SubMenu {
                label: tr(is_ru, "Настройки", "Settings").into(),
                submenu: vec![
                    threshold_submenu.into(),
                    timer_submenu.into(),
                    MenuItem::Separator,
                    autostart_item.into(),
                    notify_item.into(),
                    hotkey_item.into(),
                    MenuItem::Separator,
                    lang_menu.into(),
                ],
                ..Default::default()
            }
            .into(),
        );

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: tr(is_ru, "Выход", "Quit").into(),
                activate: Box::new(|_| {
                    info!("Quit requested from tray menu. Exiting.");
                    std::process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

pub async fn run_tray(
    socket_path: PathBuf,
    interval_secs: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let tray = MemReductTray::new(socket_path);
    let handle = tray.assume_sni_available(true).spawn().await?;

    let dur = Duration::from_secs_f64(interval_secs.max(0.5));

    loop {
        sleep(dur).await;
        handle
            .update(|t| {
                t.update_metrics();
            })
            .await;
    }
}
