use super::*;

pub fn menu_escape_system(
    keyboard: Res<ButtonInput<KeyCode>>,
    mut panel: ResMut<MenuPanel>,
    mut exit_confirm: ResMut<MenuExitConfirm>,
    mut focus_mode: ResMut<MenuFocusMode>,
    mut dialogs: ResMut<super::super::dialogs::MenuDialogs>,
    identity: Res<super::super::PlayerIdentity>,
) {
    if identity.username.is_none() {
        return;
    }
    if dialogs.is_open() {
        if keyboard.just_pressed(KeyCode::Escape) {
            dialogs.close_requested = true;
        }
        return;
    }
    if exit_confirm.visible {
        if keyboard.just_pressed(KeyCode::Escape) {
            exit_confirm.visible = false;
        }
        return;
    }
    if keyboard.just_pressed(KeyCode::KeyL) {
        focus_mode.active = !focus_mode.active;
        return;
    }
    if focus_mode.active {
        // Any other shortcut first drops out of focus mode rather than
        // acting underneath the hidden UI.
        if keyboard.just_pressed(KeyCode::KeyG) || keyboard.just_pressed(KeyCode::Escape) {
            focus_mode.active = false;
        }
        return;
    }
    if keyboard.just_pressed(KeyCode::KeyG) {
        *panel = MenuPanel::Settings;
        return;
    }
    if keyboard.just_pressed(KeyCode::Escape) {
        if *panel == MenuPanel::Main {
            exit_confirm.visible = true;
        } else if *panel == MenuPanel::Updates {
            *panel = MenuPanel::Extras;
        } else {
            *panel = MenuPanel::Main;
        }
    }
}

/// Outer size of the menu window, margins included; taller panels are clipped.
const MENU_WIDTH: f32 = 340.0;
const MENU_MAX_HEIGHT: f32 = 600.0;
const MENU_MARGIN: i8 = 28;
const MENU_LEFT: f32 = 36.0;
/// On a phone the menu column takes this much of the left side and the board gets the rest.
pub(super) const COMPACT_MENU_WIDTH: f32 = 330.0;
const COMPACT_MARGIN: egui::Margin = egui::Margin::symmetric(16, 6);

/// How far right of the screen's centre the board, title and caption sit, in points.
fn board_shift(ctx: &egui::Context) -> f32 {
    if crate::ui::responsive::is_compact(ctx) {
        COMPACT_MENU_WIDTH / 2.0
    } else {
        0.0
    }
}

pub fn render_menu(ctx: &egui::Context, cx: &mut MainMenuUIContext) {
    render_title_logo(ctx, cx);
    // The hints are keyboard shortcuts; a touch screen gets a Settings entry instead.
    if !crate::ui::responsive::touch_ui() {
        render_hint_bar(ctx);
    }
    render_board_caption(ctx, cx);

    // Panel navigation is rendered immediately. Fading the entire new panel
    // from opacity 0 made every click look like a dropped or delayed frame.
    // A newly found release opens its panel once, but never pulls the player out
    // of another panel.
    if !cx.dialogs.is_open()
        && *cx.menu_panel == MenuPanel::Main
        && cx.update_check.take_raise_request()
    {
        *cx.menu_panel = MenuPanel::Updates;
    }
    let current = *cx.menu_panel;

    if cx.dialogs.active == Some(super::super::dialogs::MenuDialog::Exit) {
        crate::ui::modal::show(
            ctx,
            "exit_confirm",
            300.0,
            crate::ui::styles::StyledPanel::popup(),
            |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new("Are you sure you want to exit?")
                            .size(15.0)
                            .color(egui::Color32::WHITE)
                            .strong(),
                    );
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        if ui
                            .add_sized(
                                [110.0, 34.0],
                                egui::Button::new(
                                    egui::RichText::new("Exit")
                                        .size(13.0)
                                        .color(egui::Color32::WHITE)
                                        .strong(),
                                )
                                .fill(egui::Color32::from_rgb(160, 50, 50))
                                .corner_radius(4.0),
                            )
                            .clicked()
                        {
                            // Use AppExit so normal shutdown can clean up relay lobbies.
                            cx.app_exit.write(AppExit::Success);
                        }
                        ui.add_space(12.0);
                        if ui
                            .add_sized(
                                [110.0, 34.0],
                                egui::Button::new(egui::RichText::new("Cancel").size(13.0))
                                    .fill(egui::Color32::from_rgba_unmultiplied(70, 70, 70, 220))
                                    .corner_radius(4.0),
                            )
                            .clicked()
                        {
                            cx.exit_confirm.visible = false;
                        }
                    });
                });
            },
        );
        return;
    }

    // The current panel's content is centred vertically on the left, but never
    // under the wallet HUD in the top-left corner (short windows push a centred
    // menu up into it). Its transparent margin may sit under the HUD; its content
    // may not.
    let height_id = egui::Id::new("xfc_menu_height");
    let height = ctx
        .data(|d| d.get_temp::<f32>(height_id))
        .unwrap_or(MENU_MAX_HEIGHT);
    let screen = ctx.content_rect();
    let compact = crate::ui::responsive::is_compact(ctx);
    let (width, left, margins) = if compact {
        (COMPACT_MENU_WIDTH, 0.0, COMPACT_MARGIN)
    } else {
        (MENU_WIDTH, MENU_LEFT, egui::Margin::same(MENU_MARGIN))
    };
    let margin = f32::from(margins.top);
    let hud_bottom = wallet_hud_bottom(ctx).map(|bottom| bottom - screen.top());
    let max_height = if compact {
        compact_menu_height(screen.height(), hud_bottom)
    } else {
        MENU_MAX_HEIGHT
    };
    let height = height.min(max_height);
    let top = menu_top(screen.height(), height, margin, hud_bottom);

    egui::Window::new("##xfc_new_menu")
        .enabled(!cx.dialogs.is_open())
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .fixed_size(egui::vec2(width, height))
        .anchor(egui::Align2::LEFT_TOP, egui::vec2(left, top))
        .frame(egui::Frame {
            fill: egui::Color32::TRANSPARENT,
            inner_margin: margins,
            ..egui::Frame::NONE
        })
        .show(ctx, |ui| {
            let mut contents = |ui: &mut egui::Ui| match current {
                MenuPanel::Main => render_main_panel(ui, cx),
                MenuPanel::PlayOnline => render_play_online_panel(ui, cx),
                MenuPanel::Extras => render_extras_panel(ui, cx),
                MenuPanel::Multiplayer => render_multiplayer_panel(ui, cx),
                MenuPanel::Puzzles => render_puzzles_panel(ui, cx),
                MenuPanel::Tournaments => render_tournaments_panel(ui, cx),
                MenuPanel::SolanaConnect => render_solana_connect_panel(ui, cx),
                MenuPanel::DirectConnection => render_direct_connection_panel(ui, cx),
                MenuPanel::Settings => render_settings_panel(ui, cx),
                MenuPanel::Profile => render_profile_panel(ui, cx),
                MenuPanel::Updates => render_updates_panel(ui, cx),
                MenuPanel::FairPlay => render_fair_play_panel(ui, cx),
            };
            let panel = if compact {
                // Panels taller than the phone scroll.
                egui::ScrollArea::vertical()
                    .id_salt(("menu_scroll", current as u8))
                    .max_height(max_height - 2.0 * margin)
                    .min_scrolled_height(max_height - 2.0 * margin)
                    .show(ui, |ui| ui.scope(&mut contents))
                    .inner
            } else {
                ui.scope(&mut contents)
            };
            let measured = (panel.response.rect.height() + 2.0 * margin)
                .ceil()
                .min(max_height);
            if measured != height {
                ui.ctx().data_mut(|d| d.insert_temp(height_id, measured));
                // Lay out again at the new height rather than showing one frame
                // at the old position.
                ui.ctx().request_discard("menu panel height changed");
            }
        });
}

/// Top edge of a menu window `height` tall (margins included): centred on a
/// screen `screen_height` tall, but with its content below the wallet HUD's
/// bottom edge when there is one.
fn menu_top(screen_height: f32, height: f32, margin: f32, hud_bottom: Option<f32>) -> f32 {
    let centred = (screen_height - height) / 2.0;
    let below_hud = hud_bottom.map_or(0.0, |bottom| bottom + 8.0 - margin);
    centred.max(below_hud).max(0.0)
}

/// Tallest menu window on a phone: everything under the wallet HUD.
fn compact_menu_height(screen_height: f32, hud_bottom: Option<f32>) -> f32 {
    (screen_height - hud_bottom.map_or(0.0, |bottom| bottom + 2.0)).max(120.0)
}

pub(super) fn render_title_logo(ctx: &egui::Context, cx: &mut MainMenuUIContext) {
    super::super::ensure_brand_logo_texture(ctx, &mut cx.brand_logo);

    let Some((id, display_w, display_h)) = cx.brand_logo.texture.as_ref().map(|handle| {
        let [w, h] = handle.size();
        let display_h = if crate::ui::responsive::is_compact(ctx) {
            52.0_f32
        } else {
            150.0
        };
        (handle.id(), (w as f32 / h as f32) * display_h, display_h)
    }) else {
        return;
    };

    let clicked_id = egui::Id::new("title_logo_clicked");
    let fade_id = egui::Id::new("title_logo_fade");

    // Once clicked, animate opacity 1 → 0 over ~0.6s, then stop drawing.
    let clicked = ctx.data(|d| d.get_temp::<bool>(clicked_id).unwrap_or(false));
    let mut alpha = ctx.data(|d| d.get_temp::<f32>(fade_id).unwrap_or(1.0));
    if clicked && alpha > 0.0 {
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        alpha = (alpha - dt / 0.6).max(0.0);
        ctx.request_repaint(); // keep animating without further input
    }
    ctx.data_mut(|d| d.insert_temp(fade_id, alpha));
    if alpha <= 0.001 {
        return;
    }

    // Pinned top-center; anchoring keeps it centred across window resizes.
    egui::Area::new("title_logo".into())
        .enabled(!cx.dialogs.is_open())
        .anchor(
            egui::Align2::CENTER_TOP,
            if crate::ui::responsive::is_compact(ctx) {
                egui::vec2(board_shift(ctx), 8.0)
            } else {
                egui::vec2(0.0, 20.0)
            },
        )
        .show(ctx, |ui| {
            ui.set_opacity(alpha);
            let resp = ui
                .add(egui::Image::new(egui::load::SizedTexture::new(
                    id,
                    [display_w, display_h],
                )))
                .interact(egui::Sense::click());

            // A click starts the fade-out.
            if resp.clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(clicked_id, true));
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        });
}

pub(super) fn caption_nav_arrow(ui: &mut egui::Ui, glyph: &str) -> egui::Response {
    let resp = ui.add(
        egui::Label::new(
            egui::RichText::new(glyph)
                .size(crate::ui::responsive::small(11.0))
                .color(egui::Color32::from_rgba_unmultiplied(216, 202, 168, 140)),
        )
        .sense(egui::Sense::click()),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

const CAPTION_SIZE: f32 = 12.0;
/// A caption that would have to be smaller than this wraps onto a second line instead.
const CAPTION_MIN_SIZE: f32 = 10.0;
/// Space the two arrows, their gaps and the screen edges take beside the caption.
const CAPTION_CHROME: f32 = 56.0;

/// How wide the caption may be: the screen, less the menu column on a phone.
fn caption_room(ctx: &egui::Context) -> f32 {
    let menu = if crate::ui::responsive::is_compact(ctx) {
        COMPACT_MENU_WIDTH
    } else {
        0.0
    };
    (ctx.content_rect().width() - menu - CAPTION_CHROME).max(80.0)
}

/// The caption laid out no wider than `room`: at its normal size if that fits, else
/// smaller, else on several centred lines.
fn caption_galley(ctx: &egui::Context, caption: &str, room: f32) -> std::sync::Arc<egui::Galley> {
    let layout = |size: f32, wrap: f32| {
        let mut job = egui::text::LayoutJob::single_section(
            caption.to_owned(),
            egui::TextFormat {
                font_id: egui::FontId::proportional(size),
                color: egui::Color32::from_rgba_unmultiplied(226, 214, 184, 225),
                italics: true,
                ..Default::default()
            },
        );
        job.wrap.max_width = wrap;
        job.halign = egui::Align::Center;
        ctx.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let natural = layout(CAPTION_SIZE, f32::INFINITY);
    if natural.size().x <= room {
        return natural;
    }
    // Half a point below the exact fit, because glyph widths round.
    let size = CAPTION_SIZE * room / natural.size().x - 0.5;
    layout(size.max(CAPTION_MIN_SIZE), room)
}

pub(in super::super) fn render_board_caption(ctx: &egui::Context, cx: &mut MainMenuUIContext) {
    let caption = super::super::famous_games::FAMOUS_GAMES[cx.board_animator.game_index].caption;
    let (anchor, offset) = if crate::ui::responsive::is_compact(ctx) {
        (
            egui::Align2::CENTER_BOTTOM,
            egui::vec2(board_shift(ctx), -6.0),
        )
    } else {
        (egui::Align2::CENTER_CENTER, egui::vec2(0.0, 262.0))
    };
    egui::Area::new("board_caption".into())
        .enabled(!cx.dialogs.is_open())
        .anchor(anchor, offset)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if caption_nav_arrow(ui, "‹").clicked() {
                    super::super::board_animation::request_game_nav(&mut cx.board_animator, -1);
                }
                let room = caption_room(ctx);
                ui.label(caption_galley(ctx, caption, room));
                if caption_nav_arrow(ui, "›").clicked() {
                    super::super::board_animation::request_game_nav(&mut cx.board_animator, 1);
                }
            });
        });
}

pub(super) fn render_hint_bar(ctx: &egui::Context) {
    egui::Area::new("hint_bar".into())
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.horizontal(|ui| {
                let hint_color = egui::Color32::WHITE;
                let size = 10.5;
                let sep_color = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 120);

                ui.label(
                    egui::RichText::new("L - Learn")
                        .size(size)
                        .color(hint_color),
                );
                ui.label(egui::RichText::new("|").size(size).color(sep_color));
                ui.label(
                    egui::RichText::new("G - In Game Settings")
                        .size(size)
                        .color(hint_color),
                );
                ui.label(egui::RichText::new("|").size(size).color(sep_color));
                ui.label(
                    egui::RichText::new("ESC - Exit Game")
                        .size(size)
                        .color(hint_color),
                );
            });
        });
}

#[cfg(test)]
mod tests {
    use super::{caption_galley, compact_menu_height, menu_top, CAPTION_SIZE};

    #[test]
    fn the_menu_is_centred_on_its_content() {
        // A 400px panel on a 1000px screen sits 300px down.
        assert_eq!(menu_top(1000.0, 400.0, 28.0, None), 300.0);
    }

    #[test]
    fn the_menu_stays_below_the_wallet_hud_and_on_screen() {
        // Centring would put the content at 150 + 28; the HUD ends at 200.
        assert_eq!(menu_top(700.0, 400.0, 28.0, Some(200.0)), 180.0);
        // A HUD above the centred position doesn't move it.
        assert_eq!(menu_top(1000.0, 400.0, 28.0, Some(60.0)), 300.0);
        // A panel taller than the screen starts at the top.
        assert_eq!(menu_top(500.0, 600.0, 28.0, None), 0.0);
    }

    #[test]
    fn every_game_name_fits_beside_the_menu_on_a_phone() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for game in crate::states::main_menu::famous_games::FAMOUS_GAMES {
                let natural = caption_galley(ui.ctx(), game.caption, f32::INFINITY);
                // From a small phone's space to a tight one that needs a second line.
                for room in [330.0, 280.0, 180.0] {
                    let fitted = caption_galley(ui.ctx(), game.caption, room);
                    assert!(fitted.size().x <= room, "{} in {room}", game.caption);
                    assert!(!fitted.elided, "{}", game.caption);
                    if natural.size().x <= room {
                        assert_eq!(fitted.size(), natural.size(), "{CAPTION_SIZE} kept");
                    }
                }
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_phone_menu_fits_between_the_wallet_hud_and_the_bottom_edge() {
        for screen in [340.0, 360.0, 412.0] {
            for hud in [None, Some(54.0)] {
                let height = compact_menu_height(screen, hud);
                let top = menu_top(screen, height, 6.0, hud);
                assert!(top + height <= screen + 0.5, "{screen} {hud:?}");
                assert!(height >= 280.0, "{screen} {hud:?}");
            }
        }
    }
}
