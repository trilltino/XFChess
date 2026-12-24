//! Shared, content-sized modal shell. Egui centres the complete measured card
//! and blocks input to every layer behind it.

use bevy_egui::egui;

/// Space kept between a dialog and the screen edges on touch screens.
const TOUCH_MARGIN: f32 = 8.0;

/// The largest content a dialog in `frame` can hold without leaving the screen.
fn room(ctx: &egui::Context, frame: &egui::Frame) -> egui::Vec2 {
    let margins = frame.total_margin().sum() + egui::Vec2::splat(2.0 * TOUCH_MARGIN);
    (ctx.content_rect().size() - margins).max(egui::Vec2::splat(100.0))
}

/// `height`, reduced to what a phone screen can show inside `frame`.
pub fn fitted_height(ctx: &egui::Context, height: f32, frame: &egui::Frame) -> f32 {
    if crate::ui::responsive::is_compact(ctx) {
        height.min(room(ctx, frame).y)
    } else {
        height
    }
}

/// On a touch screen the dialog is held inside the screen and scrolls when its contents
/// are taller.
pub fn show<R>(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    frame: egui::Frame,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::ModalResponse<R> {
    if crate::ui::responsive::touch_ui() {
        show_scrolling(ctx, id, width, frame, contents)
    } else {
        show_sized(ctx, id, width, frame, contents)
    }
}

fn show_scrolling<R>(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    frame: egui::Frame,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::ModalResponse<R> {
    let room = room(ctx, &frame);
    show_sized(ctx, id, width.min(room.x), frame, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("modal_scroll")
            .max_height(room.y)
            .min_scrolled_height(room.y)
            .auto_shrink([false, true])
            .show(ui, contents)
            .inner
    })
}

fn show_sized<R>(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    frame: egui::Frame,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::ModalResponse<R> {
    egui::Modal::new(egui::Id::new(id))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(150))
        .show(ctx, |ui| {
            ui.set_width(width);
            contents(ui)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        }
    }

    #[test]
    fn dialog_stays_centered_when_its_contents_grow() {
        let ctx = egui::Context::default();
        for height in [100.0, 330.0] {
            let mut rect = egui::Rect::NOTHING;
            for _ in 0..3 {
                let mut output = ctx.run_ui(input(vec![]), |root| {
                    let ctx = root.ctx();
                    rect = show(
                        ctx,
                        "centered",
                        300.0,
                        egui::Frame::NONE.inner_margin(20),
                        |ui| {
                            ui.set_min_height(height);
                            ui.label("Waiting for opponent");
                        },
                    )
                    .response
                    .rect;
                });
                output.textures_delta.clear();
            }
            assert!(
                (rect.center() - egui::pos2(400.0, 300.0)).length() < 1.0,
                "{rect:?}"
            );
            assert!(rect.width() <= 341.0, "{rect:?}");
        }
    }

    #[test]
    fn a_tall_dialog_scrolls_inside_a_phone_screen() {
        let ctx = egui::Context::default();
        let phone = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(780.0, 360.0));
        let cutout = egui::epaint::MarginF32 {
            left: 30.0,
            ..Default::default()
        };
        for (height, fills) in [(900.0, true), (100.0, false)] {
            let mut rect = egui::Rect::NOTHING;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(phone),
                    safe_area_insets: Some(egui::SafeAreaInsets(cutout)),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |root| {
                    rect = show_scrolling(
                        root.ctx(),
                        if fills { "tall" } else { "short" },
                        900.0,
                        egui::Frame::NONE.inner_margin(20),
                        |ui| ui.allocate_space(egui::vec2(200.0, height)),
                    )
                    .response
                    .rect;
                });
                output.textures_delta.clear();
            }
            assert!((phone - cutout).contains_rect(rect), "{rect:?}");
            assert_eq!(rect.height() > 300.0, fills, "{rect:?}");
        }
    }

    #[test]
    fn background_buttons_are_blocked_until_the_dialog_closes() {
        let ctx = egui::Context::default();
        let mut clicks = 0;
        let mut button = egui::Rect::NOTHING;
        let mut frame = |open: bool, events| {
            let mut output = ctx.run_ui(input(events), |root| {
                let ctx = root.ctx();
                egui::Area::new(egui::Id::new("background"))
                    .fixed_pos(egui::pos2(40.0, 100.0))
                    .show(ctx, |ui| {
                        let response = ui.button("Host a game");
                        button = response.rect;
                        clicks += usize::from(response.clicked());
                    });
                if open {
                    show(ctx, "blocking", 300.0, egui::Frame::NONE, |ui| {
                        ui.label("Local login");
                    });
                }
            });
            output.textures_delta.clear();
            button.center()
        };
        for _ in 0..3 {
            frame(true, vec![]);
        }
        let position = frame(true, vec![]);
        let click = |pressed| {
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(true, click(true));
        frame(true, click(false));
        assert_eq!(clicks, 0);

        // Egui clears the previous modal layer on the following pass.
        for _ in 0..3 {
            let mut output = ctx.run_ui(input(vec![]), |root| {
                let ctx = root.ctx();
                egui::Area::new(egui::Id::new("background"))
                    .fixed_pos(egui::pos2(40.0, 100.0))
                    .show(ctx, |ui| {
                        let _ = ui.button("Host a game");
                    });
            });
            output.textures_delta.clear();
        }
        for pressed in [true, false] {
            let mut output = ctx.run_ui(input(click(pressed)), |root| {
                let ctx = root.ctx();
                egui::Area::new(egui::Id::new("background"))
                    .fixed_pos(egui::pos2(40.0, 100.0))
                    .show(ctx, |ui| {
                        clicks += usize::from(ui.button("Host a game").clicked());
                    });
            });
            output.textures_delta.clear();
        }
        assert_eq!(clicks, 1);
    }
}
