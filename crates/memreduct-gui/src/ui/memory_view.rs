use memreduct_core::cleaner::CleanTarget;
use memreduct_core::config::tr;

pub const DEFAULT_CLEAN_TARGET: CleanTarget = CleanTarget::AllCaches;

pub(super) fn advanced_targets(
    is_ru: bool,
) -> impl IntoIterator<Item = (CleanTarget, &'static str, &'static str)> {
    [
        (
            CleanTarget::CompactMemory,
            tr(is_ru, "Уплотнить память", "Compact memory"),
            tr(
                is_ru,
                "Собирает свободную память в более крупные блоки. Не увеличивает объём доступной ОЗУ.",
                "Groups free memory into larger blocks without increasing available RAM.",
            ),
        ),
        (
            CleanTarget::Swap,
            tr(is_ru, "Сбросить подкачку…", "Reset swap…"),
            tr(
                is_ru,
                "Возвращает данные из подкачки в ОЗУ и может замедлить систему.",
                "Moves swapped data back into RAM and may slow the system.",
            ),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ui::linux::render_memory_view;

    #[test]
    fn default_view_cleans_caches_and_hides_advanced_actions() {
        let context = egui::Context::default();
        let render = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 530.0),
                )),
                events,
                ..Default::default()
            };
            let mut action = None;
            let output = context.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    action = render_memory_view(ui, None, false, None, false, false, false);
                });
            });
            (output, action)
        };
        let (output, initial_action) = render(vec![]);
        assert_eq!(initial_action, None);
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => {
                    Some((text.galley.text(), text.pos + text.galley.size() / 2.0))
                }
                _ => None,
            })
            .collect();
        let (_, button_pos) = text
            .iter()
            .find(|(label, _)| *label == "Drop file caches")
            .unwrap();

        {
            let (_, metrics_pos) = text
                .iter()
                .find(|(label, _)| label.starts_with("Loading memory metrics"))
                .unwrap();
            assert!(metrics_pos.y < button_pos.y);
        }
        assert!(text.iter().any(|(label, _)| *label == "Advanced cleanup"));
        for (_, title, _) in advanced_targets(false) {
            assert!(!text.iter().any(|(label, _)| *label == title));
        }

        let pointer = |pressed| egui::Event::PointerButton {
            pos: *button_pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render(vec![egui::Event::PointerMoved(*button_pos), pointer(true)]);
        let (_, clicked_action) = render(vec![pointer(false)]);
        assert_eq!(clicked_action, Some(CleanTarget::AllCaches));
    }

    #[test]
    fn advanced_cleanup_offers_two_distinct_operations() {
        let targets: Vec<_> = advanced_targets(false)
            .into_iter()
            .map(|(target, _, _)| target)
            .collect();
        assert_eq!(targets, [CleanTarget::CompactMemory, CleanTarget::Swap]);
    }
}
