use crate::game::view_mode::ViewMode;
use crate::ui::styles::*;
use bevy_egui::egui;

pub const TOP_BAR_HEIGHT: f32 = 44.0;

/// The phone's version of the top bar: a column of finger-sized buttons right of the board.
fn render_compact_buttons(
    ctx: &egui::Context,
    params: &mut crate::ui::system_params::game_ui::GameUIParams,
) {
    egui::Area::new("game_compact_buttons".into())
        .anchor(egui::Align2::RIGHT_TOP, [-6.0, 8.0])
        .show(ctx, |ui| {
            let width = super::board_area::COMPACT_BUTTONS_WIDTH - 12.0;
            let button = |ui: &mut egui::Ui, label: &str| {
                ui.add_sized(
                    [width, 44.0],
                    egui::Button::new(egui::RichText::new(label).size(13.0))
                        .fill(egui::Color32::from_rgba_unmultiplied(40, 40, 46, 220))
                        .corner_radius(6.0),
                )
                .clicked()
            };
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.spacing_mut().button_padding.x = 2.0;
            ui.vertical(|ui| {
                if button(ui, "Exit") {
                    params.exit_confirmation.visible = true;
                }
                let other_view = if *params.view_mode == ViewMode::Standard2D {
                    "3D view"
                } else {
                    "2D view"
                };
                if button(ui, other_view) {
                    params.view_mode.toggle();
                }
                let count = params.friends.badge();
                let friends = if count > 0 {
                    format!("Friends\n({count})")
                } else {
                    "Friends".into()
                };
                if button(ui, &friends) {
                    params.friends_ui.open = !params.friends_ui.open;
                }
            });
        });
}

pub fn render_game_top_bar(
    ctx: &egui::Context,
    params: &mut crate::ui::system_params::game_ui::GameUIParams,
) {
    if crate::ui::responsive::is_compact(ctx) {
        render_compact_buttons(ctx, params);
        return;
    }
    egui::Panel::top("game_top_bar")
        .exact_size(TOP_BAR_HEIGHT)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 0)))
        .show(
            &mut crate::ui::egui_ext::viewport_ui(ctx, "game_top_bar"),
            |ui| {
                ui.horizontal_centered(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let is_3d = *params.view_mode != ViewMode::Standard2D;
                        if segmented_toggle(ui, "2D VIEW", "3D VIEW", is_3d).is_some() {
                            params.view_mode.toggle();
                        }

                        ui.add_space(10.0);
                        let count = params.friends.badge();
                        let label = if count > 0 {
                            format!("Friends ({count})")
                        } else {
                            "Friends".into()
                        };
                        if ui.button(label).clicked() {
                            params.friends_ui.open = !params.friends_ui.open;
                        }
                        // The free camera is steered with the keyboard and scroll wheel.
                        if crate::ui::responsive::touch_ui() {
                            return;
                        }
                        ui.add_space(10.0);

                        // Padlock: toggles the board camera between Locked (fixed,
                        // default) and Free (WASDQE pan/rotate + scroll zoom).
                        let locked = params.camera_lock.locked;
                        let icon = if locked { "🔒" } else { "🔓" };
                        let btn = egui::Button::new(egui::RichText::new(icon).size(16.0))
                            .fill(egui::Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                            .corner_radius(6.0);
                        if ui
                            .add_sized([32.0, 28.0], btn)
                            .on_hover_text(if locked {
                                "Camera locked — click to free look"
                            } else {
                                "Camera free — click to lock"
                            })
                            .clicked()
                        {
                            params.camera_lock.toggle();
                        }
                    });
                });
            },
        );

    if !params.camera_lock.locked {
        egui::Area::new(egui::Id::new("free_camera_hint"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -12.0])
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Free camera unlocked — WASD move, Q/E rotate, scroll to zoom, R to reset",
                    )
                    .size(12.0)
                    .color(egui::Color32::from_rgba_unmultiplied(220, 220, 220, 200)),
                );
            });
    }
}
