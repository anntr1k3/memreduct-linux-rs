use egui::{Color32, CornerRadius, Response, Stroke, Ui};
use memreduct_core::cleaner::CleanTarget;
use memreduct_core::config::{AppConfig, tr};
use memreduct_core::metrics::{MemoryMetrics, format_bytes};

use super::memory_view::{DEFAULT_CLEAN_TARGET, advanced_targets};

pub fn configure_egui_style(ctx: &egui::Context) {
    let preference = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
        .ok()
        .filter(|output| output.status.success());
    ctx.options_mut(|options| {
        options.fallback_theme = match preference.as_ref().map(|output| output.stdout.trim_ascii())
        {
            Some(b"'default'" | b"'prefer-light'") => egui::Theme::Light,
            _ => egui::Theme::Dark,
        };
    });

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.window_margin = egui::Margin::symmetric(16, 12);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.interact_size = egui::vec2(40.0, 30.0);
        style
            .text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::proportional(22.0));

        let visuals = &mut style.visuals;
        let (window, surface, control, hover, border, accent, selection) = if visuals.dark_mode {
            (
                [31, 31, 35],
                [42, 42, 47],
                [55, 55, 61],
                [67, 67, 75],
                [74, 74, 81],
                [138, 187, 255],
                [39, 67, 106],
            )
        } else {
            (
                [247, 247, 249],
                [255, 255, 255],
                [237, 237, 241],
                [225, 228, 234],
                [218, 219, 224],
                [26, 95, 180],
                [219, 234, 255],
            )
        };
        let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
        visuals.panel_fill = rgb(window);
        visuals.window_fill = rgb(window);
        visuals.extreme_bg_color = rgb(control);
        visuals.hyperlink_color = rgb(accent);
        visuals.selection.bg_fill = rgb(selection);
        visuals.selection.stroke = Stroke::new(1.0_f32, rgb(accent));
        visuals.widgets.noninteractive.bg_fill = rgb(surface);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, rgb(border));
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(
            1.0_f32,
            if visuals.dark_mode {
                Color32::from_gray(235)
            } else {
                Color32::from_gray(32)
            },
        );
        for (widget, fill) in [
            (&mut visuals.widgets.inactive, control),
            (&mut visuals.widgets.hovered, hover),
            (&mut visuals.widgets.active, selection),
            (&mut visuals.widgets.open, hover),
        ] {
            widget.bg_fill = rgb(fill);
            widget.weak_bg_fill = rgb(fill);
            widget.bg_stroke = Stroke::NONE;
            widget.corner_radius = CornerRadius::same(8);
            widget.expansion = 0.0;
        }
    });
}

pub fn secondary_text_color(ui: &Ui) -> Color32 {
    Color32::from_gray(if ui.visuals().dark_mode { 180 } else { 96 })
}

fn secondary_text(ui: &mut Ui, text: impl Into<egui::WidgetText>) {
    ui.label(text.into().color(secondary_text_color(ui)));
}

pub fn render_tab_button(ui: &mut Ui, label: &str, active: bool, width: f32) -> Response {
    ui.add_sized(
        [width, 32.0],
        egui::Button::new(label)
            .selected(active)
            .corner_radius(CornerRadius::same(16)),
    )
}

fn surface<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let visuals = ui.visuals().widgets.noninteractive;
    egui::Frame::new()
        .fill(visuals.bg_fill)
        .stroke(visuals.bg_stroke)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        })
        .inner
}

pub fn render_memory_view(
    ui: &mut Ui,
    metrics: Option<&MemoryMetrics>,
    is_cleaning: bool,
    last_msg: Option<&str>,
    is_ru: bool,
    _direct_access: bool,
    hotkey_enabled: bool,
) -> Option<CleanTarget> {
    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.heading(tr(is_ru, "Память системы", "System memory"));
            surface(ui, |ui| {
                let Some(metrics) = metrics else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr(
                            is_ru,
                            "Получение данных о памяти…",
                            "Loading memory metrics…",
                        ));
                    });
                    return;
                };
                memory_meter(
                    ui,
                    tr(is_ru, "Оперативная память", "RAM"),
                    metrics.used_percent(),
                );
                let used = format_bytes(metrics.used_bytes);
                let total = format_bytes(metrics.total_bytes);
                let available = format_bytes(metrics.available_bytes);
                secondary_text(
                    ui,
                    if is_ru {
                        format!("{used} из {total} занято · {available} доступно")
                    } else {
                        format!("{used} of {total} used · {available} available")
                    },
                );
                if let Some(psi) = &metrics.psi {
                    secondary_text(
                        ui,
                        format!(
                            "{}: {:.1}% / {:.1}%",
                            tr(
                                is_ru,
                                "Давление памяти (10/60 с)",
                                "Memory pressure (10/60 s)"
                            ),
                            psi.some.avg10,
                            psi.some.avg60,
                        ),
                    );
                }

                ui.separator();
                if !metrics.swap_metrics_available {
                    ui.label(egui::RichText::new(tr(is_ru, "Подкачка", "Swap")).strong());
                    secondary_text(ui, tr(is_ru, "Данные недоступны", "Metrics unavailable"));
                } else if metrics.swap_total_bytes == 0 {
                    ui.label(egui::RichText::new(tr(is_ru, "Подкачка", "Swap")).strong());
                    secondary_text(
                        ui,
                        tr(
                            is_ru,
                            "Не настроена или отключена",
                            "Not configured or disabled",
                        ),
                    );
                } else {
                    memory_meter(
                        ui,
                        tr(is_ru, "Подкачка", "Swap"),
                        metrics.swap_used_percent(),
                    );
                    secondary_text(
                        ui,
                        format!(
                            "{} / {}",
                            format_bytes(metrics.swap_used_bytes),
                            format_bytes(metrics.swap_total_bytes)
                        ),
                    );
                }
            });

            ui.add_space(4.0);
            let button_label = if is_cleaning {
                tr(is_ru, "Выполняется очистка…", "Cleaning…")
            } else {
                tr(is_ru, "Сбросить файловые кэши", "Drop file caches")
            };
            let response = ui
                .scope(|ui| {
                    let visuals = &mut ui.visuals_mut().widgets;
                    for (widget, color) in [
                        (&mut visuals.inactive, Color32::from_rgb(26, 95, 180)),
                        (&mut visuals.hovered, Color32::from_rgb(32, 107, 196)),
                        (&mut visuals.active, Color32::from_rgb(21, 76, 148)),
                    ] {
                        widget.weak_bg_fill = color;
                        widget.bg_fill = color;
                        widget.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        let button = egui::Button::new(egui::RichText::new(button_label).strong())
                            .min_size(egui::vec2(ui.available_width(), 40.0));
                        ui.add_enabled(!is_cleaning, button)
                    })
                    .inner
                })
                .inner;
            let response = if hotkey_enabled {
                response.on_hover_text("Ctrl+F1")
            } else {
                response
            };
            if response.clicked() {
                action = Some(DEFAULT_CLEAN_TARGET);
            }
            if let Some(message) = last_msg {
                ui.label(message);
            }
            secondary_text(
                ui,
                tr(
                    is_ru,
                    "Для диагностики. После сброса кэшей файлы могут читаться медленнее.",
                    "For troubleshooting. File reads may slow down after a cache reset.",
                ),
            );

            ui.add_space(4.0);
            surface(ui, |ui| {
                egui::CollapsingHeader::new(tr(
                    is_ru,
                    "Дополнительные способы очистки",
                    "Advanced cleanup",
                ))
                .show(ui, |ui| {
                    for (target, title, description) in advanced_targets(is_ru) {
                        if target == CleanTarget::Swap
                            && !metrics
                                .is_some_and(|m| m.swap_metrics_available && m.swap_used_bytes > 0)
                        {
                            continue;
                        }
                        if ui
                            .add_enabled(!is_cleaning, egui::Button::new(title))
                            .clicked()
                        {
                            action = Some(target);
                        }
                        secondary_text(ui, description);
                    }
                });

                if let Some(metrics) = metrics {
                    ui.separator();
                    egui::CollapsingHeader::new(tr(
                        is_ru,
                        "Сведения о памяти и кэшах",
                        "Memory & cache details",
                    ))
                    .show(ui, |ui| render_memory_details(ui, metrics, is_ru));
                }
            });
        });

    let swap_dialog = egui::Id::new("confirm_swap_reset");
    let requested = action == Some(CleanTarget::Swap);
    if requested {
        action = None;
    }
    if requested
        || ui
            .ctx()
            .data(|data| data.get_temp(swap_dialog).unwrap_or(false))
    {
        let dialog = egui::Modal::new(swap_dialog).show(ui.ctx(), |ui| {
            ui.set_max_width(320.0);
            ui.heading(tr(is_ru, "Сбросить подкачку?", "Reset swap?"));
            ui.label(tr(
                is_ru,
                concat!(
                    "Данные из подкачки вернутся в ОЗУ. Система может замедлиться. ",
                    "При недостаточном запасе памяти сброс не начнётся."
                ),
                concat!(
                    "Swap data will return to RAM and may slow the system. ",
                    "The reset will not start if there is insufficient headroom."
                ),
            ));
            ui.horizontal(|ui| {
                let cancel = ui.button(tr(is_ru, "Отмена", "Cancel")).clicked();
                let confirm = ui
                    .add_enabled(
                        !is_cleaning,
                        egui::Button::new(tr(is_ru, "Сбросить", "Reset")),
                    )
                    .clicked();
                (cancel, confirm)
            })
            .inner
        });
        let (cancel, confirm) = dialog.inner;
        if confirm {
            action = Some(CleanTarget::Swap);
        }
        let open = !(cancel || confirm || dialog.should_close());
        ui.ctx()
            .data_mut(|data| data.insert_temp(swap_dialog, open));
    }
    action
}

fn memory_meter(ui: &mut Ui, label: &str, percent: f64) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format!("{percent:.0}%"))
                    .size(23.0)
                    .strong(),
            );
        });
    });
    let (track, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(track, CornerRadius::same(4), ui.visuals().extreme_bg_color);
    let filled = track.width() * (percent / 100.0).clamp(0.0, 1.0) as f32;
    if filled > 0.0 {
        let bar = egui::Rect::from_min_size(track.min, egui::vec2(filled, track.height()));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(4), ui.visuals().hyperlink_color);
    }
}

fn render_memory_details(ui: &mut Ui, metrics: &MemoryMetrics, is_ru: bool) {
    for (name, value) in [
        (tr(is_ru, "Кэш страниц", "Page cache"), metrics.cached_bytes),
        (
            tr(is_ru, "Освобождаемый Slab", "Reclaimable slab"),
            metrics.sreclaimable_bytes,
        ),
        (
            tr(is_ru, "Буферы ядра", "Kernel buffers"),
            metrics.buffers_bytes,
        ),
        (
            tr(is_ru, "Изменённые страницы", "Dirty pages"),
            metrics.dirty_bytes,
        ),
    ] {
        ui.label(format!("{name}: {}", format_bytes(value)));
    }
}

pub fn render_settings_view(ui: &mut Ui, config: &mut AppConfig, is_ru: bool) -> bool {
    let mut changed = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.heading(tr(is_ru, "Настройки", "Settings"));
            egui::CollapsingHeader::new(tr(
                is_ru,
                "Автоочистка для диагностики",
                "Automatic cleanup for troubleshooting",
            ))
            .show(ui, |ui| {
                secondary_text(
                    ui,
                    tr(
                        is_ru,
                        "Для обычной работы оставьте выключенной. Работает, пока запущен трей.",
                        "Leave off for everyday use. Runs while the tray is open.",
                    ),
                );
                surface(ui, |ui| {
                    changed |= setting_switch(
                        ui,
                        &mut config.threshold_enabled,
                        tr(is_ru, "По загрузке оперативной памяти", "By RAM usage"),
                    );
                    ui.add_enabled_ui(config.threshold_enabled, |ui| {
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut config.threshold_pct, 50.0..=95.0)
                                    .clamping(egui::SliderClamping::Edits)
                                    .step_by(5.0)
                                    .suffix("%"),
                            )
                            .changed();
                    });
                    ui.separator();
                    changed |= setting_switch(
                        ui,
                        &mut config.timer_enabled,
                        tr(is_ru, "По расписанию", "On a schedule"),
                    );
                    ui.add_enabled_ui(config.timer_enabled, |ui| {
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut config.timer_minutes, 5..=120)
                                    .clamping(egui::SliderClamping::Edits)
                                    .step_by(5.0)
                                    .suffix(tr(is_ru, " мин", " min")),
                            )
                            .changed();
                    });
                });
            });
            ui.add_space(4.0);
            ui.label(egui::RichText::new(tr(is_ru, "Окно и трей", "Window and tray")).strong());
            surface(ui, |ui| {
                for (value, label) in [
                    (
                        &mut config.autostart,
                        tr(is_ru, "Запускать трей при входе", "Start tray at login"),
                    ),
                    (
                        &mut config.always_on_top,
                        tr(is_ru, "Поверх других окон", "Always on top"),
                    ),
                    (
                        &mut config.notify_on_clean,
                        tr(is_ru, "Уведомлять об очистке", "Show cleanup notifications"),
                    ),
                    (
                        &mut config.hotkey_enabled,
                        tr(
                            is_ru,
                            "Ctrl+F1 в окне приложения",
                            "Ctrl+F1 in the app window",
                        ),
                    ),
                ] {
                    changed |= setting_switch(ui, value, label);
                }
            });
            ui.add_space(4.0);
            ui.label(egui::RichText::new(tr(is_ru, "Язык", "Language")).strong());
            surface(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (value, label) in [
                        ("auto", tr(is_ru, "Как в системе", "System default")),
                        ("ru", "Русский"),
                        ("en", "English"),
                    ] {
                        if ui
                            .selectable_label(config.language == value, label)
                            .clicked()
                            && config.language != value
                        {
                            config.language = value.into();
                            changed = true;
                        }
                    }
                });
            });
        });
    changed
}

fn setting_switch(ui: &mut Ui, value: &mut bool, label: &str) -> bool {
    let width = ui.available_width();
    let switch_size = egui::vec2(38.0, 22.0);
    let text = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        (width - switch_size.x - 12.0).max(0.0),
        egui::TextStyle::Body,
    );
    let (row, mut response) = ui.allocate_exact_size(
        egui::vec2(width, text.size().y.max(30.0)),
        egui::Sense::click(),
    );
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, label)
    });

    let switch = egui::Rect::from_center_size(
        egui::pos2(row.right() - switch_size.x / 2.0, row.center().y),
        switch_size,
    );
    let visuals = ui.style().interact(&response);
    let (background, knob, offset) = if *value {
        (Color32::from_rgb(26, 95, 180), Color32::WHITE, 8.0)
    } else {
        (visuals.bg_fill, visuals.fg_stroke.color, -8.0)
    };
    ui.painter()
        .rect_filled(switch, CornerRadius::same(11), background);
    ui.painter()
        .circle_filled(switch.center() + egui::vec2(offset, 0.0), 7.0, knob);
    ui.painter().galley(
        egui::pos2(row.left(), row.center().y - text.size().y / 2.0),
        text,
        ui.visuals().text_color(),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            switch.expand(2.0),
            CornerRadius::same(13),
            Stroke::new(1.0_f32, ui.visuals().hyperlink_color),
            egui::StrokeKind::Outside,
        );
    }
    response.changed()
}

pub fn render_about_view(ui: &mut Ui, is_ru: bool) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            surface(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    let icon = about_icon(ui.ctx());
                    ui.image((icon.id(), egui::vec2(64.0, 64.0)));
                    ui.label(egui::RichText::new("Mem Reduct").size(30.0).strong());
                    secondary_text(ui, tr(
                        is_ru,
                        concat!("Версия ", env!("CARGO_PKG_VERSION"), " · Linux"),
                        concat!("Version ", env!("CARGO_PKG_VERSION"), " · Linux"),
                    ));
                    ui.add_space(4.0);
                    ui.label(tr(
                        is_ru,
                        "Монитор оперативной памяти и подкачки с очисткой кэшей по запросу.",
                        "Monitors RAM and swap and clears caches on demand.",
                    ));
                    ui.add_space(8.0);
                });
            });
            ui.add_space(4.0);
            surface(ui, |ui| {
                ui.label(egui::RichText::new(tr(is_ru, "О проекте", "Project")).strong());
                secondary_text(ui, tr(
                    is_ru,
                    "Самостоятельная версия на Rust, вдохновлённая приложением Henry++ для Windows.",
                    "An independent Rust project inspired by the Windows app from Henry++.",
                ));
                ui.separator();
                ui.hyperlink_to(
                    tr(is_ru, "Исходный код", "Source code"),
                    "https://github.com/anntr1k3/memreduct-linux-rs",
                );
                ui.hyperlink_to(
                    tr(is_ru, "Оригинальный Mem Reduct", "Original Mem Reduct"),
                    "https://github.com/henrypp/memreduct",
                );
                ui.hyperlink_to(
                    tr(is_ru, "Лицензия GPL-3.0 или новее", "GPL-3.0-or-later license"),
                    "https://github.com/anntr1k3/memreduct-linux-rs/blob/main/LICENSE",
                );
            });
        });
}

fn about_icon(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::new("memreduct-about-icon");
    if let Some(texture) = ctx.data(|data| data.get_temp(id)) {
        return texture;
    }

    let icon = crate::icon::generate_app_icon();
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    let texture = ctx.load_texture("Mem Reduct icon", image, egui::TextureOptions::NEAREST);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_buttons_fill_their_columns() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 600.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
                    for label in ["Память", "Настройки", "О программе"] {
                        let response = render_tab_button(ui, label, false, width);
                        assert!((response.rect.width() - width).abs() <= 1.0);
                    }
                });
            });
        });
    }
}
