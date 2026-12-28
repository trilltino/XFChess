use crate::rendering::pieces::{PieceColor, PieceType};
use crate::ui::styles::*;
use bevy::prelude::*;
use bevy_egui::egui;

pub const PLAYER_BAR_HEIGHT: f32 = 64.0;
const CAPTURE_ROW_HEIGHT: f32 = 22.0;

#[derive(Resource)]
pub struct PlayerBarLayoutCache {
    pub top_h: f32,
    pub bottom_h: f32,
}

impl Default for PlayerBarLayoutCache {
    fn default() -> Self {
        Self {
            // Generous first-frame guess; corrected from frame two onward
            // with the actually rendered heights.
            top_h: PLAYER_BAR_HEIGHT + 12.0,
            bottom_h: PLAYER_BAR_HEIGHT + 12.0,
        }
    }
}

#[derive(Clone)]
pub struct PlayerBarData {
    pub name: String,
    pub elo: String,
    pub status_line: String,
    pub clock_secs: Option<f32>,
    pub clock_active: bool,
    pub clock_flagged: bool,
    pub pulse_alpha: u8,
    pub captures: Vec<PieceType>,
    pub is_dark_captures: bool,
    pub capture_delta: i32,
    pub online: Option<bool>,
    /// Show the cosmetic Seeker owner tag.
    pub seeker: bool,
}

impl PlayerBarData {
    fn empty() -> Self {
        Self {
            name: String::new(),
            elo: String::new(),
            status_line: String::new(),
            clock_secs: None,
            clock_active: false,
            clock_flagged: false,
            pulse_alpha: 0,
            captures: Vec::new(),
            is_dark_captures: false,
            capture_delta: 0,
            online: None,
            seeker: false,
        }
    }
}

#[derive(Resource)]
pub struct PlayerBarsCache {
    pub top: PlayerBarData,
    pub bottom: PlayerBarData,
}

impl Default for PlayerBarsCache {
    fn default() -> Self {
        Self {
            top: PlayerBarData::empty(),
            bottom: PlayerBarData::empty(),
        }
    }
}

pub fn build_player_bar_data(
    params: &crate::ui::system_params::game_ui::GameUIParams,
) -> (PlayerBarData, PlayerBarData) {
    let local_color = if *params.game_mode == crate::core::GameMode::SinglePlayer {
        match params.ai_params.ai_config.mode.ai_color() {
            PieceColor::White => PieceColor::Black,
            PieceColor::Black => PieceColor::White,
        }
    } else {
        params
            .p2p_conn
            .as_ref()
            .and_then(|c| c.player_color)
            .unwrap_or(PieceColor::White)
    };
    let opp_color = match local_color {
        PieceColor::White => PieceColor::Black,
        PieceColor::Black => PieceColor::White,
    };
    let is_spectating = *params.game_mode == crate::core::GameMode::Spectator;
    let is_online = matches!(
        *params.game_mode,
        crate::core::GameMode::OnlineMultiplayer | crate::core::GameMode::MultiplayerCompetitive
    );

    let (white_name, white_elo, black_name, black_elo) =
        crate::ui::game::game_ui::resolve_player_names(params, local_color, is_spectating);

    let (top_color, bot_color) = if is_spectating {
        (PieceColor::Black, PieceColor::White)
    } else {
        (opp_color, local_color)
    };
    let (top_name, top_elo) = if top_color == PieceColor::White {
        (white_name.clone(), white_elo.clone())
    } else {
        (black_name.clone(), black_elo.clone())
    };
    let (bot_name, bot_elo) = if bot_color == PieceColor::White {
        (white_name, white_elo)
    } else {
        (black_name, black_elo)
    };

    let white_active = params.current_turn.color == PieceColor::White;
    let top_is_active = (top_color == PieceColor::White) == white_active;
    let bot_is_active = !top_is_active;

    use crate::game::time_control::TimeControl;
    let show_timers = !matches!(params.active_time_control.control, TimeControl::Unlimited);
    let top_time = if top_color == PieceColor::White {
        params.game_timer.white_time_left
    } else {
        params.game_timer.black_time_left
    };
    let bot_time = if bot_color == PieceColor::White {
        params.game_timer.white_time_left
    } else {
        params.game_timer.black_time_left
    };
    let flagged_is = |color: PieceColor| -> bool {
        params.hourglass.flagged_player.as_deref()
            == Some(match color {
                PieceColor::White => "white",
                PieceColor::Black => "black",
            })
    };
    let pulse_alpha =
        ((params.hourglass.elapsed * std::f32::consts::TAU * 2.0).sin() * 87.0 + 168.0) as u8;

    let cap = &*params.game_state.captured;
    let (top_cap, top_is_dark) = if top_color == PieceColor::White {
        (cap.white_captured.clone(), false)
    } else {
        (cap.black_captured.clone(), true)
    };
    let (bot_cap, bot_is_dark) = if bot_color == PieceColor::White {
        (cap.white_captured.clone(), false)
    } else {
        (cap.black_captured.clone(), true)
    };
    let mat_adv = cap.material_advantage();
    let top_delta = if top_color == PieceColor::White {
        mat_adv.max(0)
    } else {
        (-mat_adv).max(0)
    };
    let bot_delta = if bot_color == PieceColor::White {
        mat_adv.max(0)
    } else {
        (-mat_adv).max(0)
    };

    let opponent_online: Option<bool> = if is_online {
        params.p2p_conn.as_ref().map(|c| {
            matches!(
                c.status,
                crate::multiplayer::network::p2p::P2PConnectionStatus::Connected
                    | crate::multiplayer::network::p2p::P2PConnectionStatus::InGame
            )
        })
    } else {
        None
    };

    let top_status = if params.move_history.is_empty() {
        "No moves yet".to_string()
    } else {
        let last_idx = params.move_history.moves.len() - 1;
        params
            .move_history
            .san_at(last_idx)
            .map(|s| format!("Last: {s}"))
            .unwrap_or_else(|| "No moves yet".to_string())
    };
    let bot_status = match bot_color {
        PieceColor::White => "White".to_string(),
        PieceColor::Black => "Black".to_string(),
    };

    let top = PlayerBarData {
        name: top_name,
        elo: top_elo,
        status_line: top_status,
        clock_secs: show_timers.then_some(top_time),
        clock_active: top_is_active,
        clock_flagged: flagged_is(top_color),
        pulse_alpha,
        captures: top_cap,
        is_dark_captures: top_is_dark,
        capture_delta: top_delta,
        online: opponent_online,
        seeker: false,
    };
    let bottom = PlayerBarData {
        name: bot_name,
        elo: bot_elo,
        status_line: bot_status,
        clock_secs: show_timers.then_some(bot_time),
        clock_active: bot_is_active,
        clock_flagged: flagged_is(bot_color),
        pulse_alpha,
        captures: bot_cap,
        is_dark_captures: bot_is_dark,
        capture_delta: bot_delta,
        online: None,
        // The bottom bar is the signed-in player, except in watched and shared-screen games.
        seeker: (is_online || *params.game_mode == crate::core::GameMode::SinglePlayer)
            && params
                .player_identity
                .as_ref()
                .is_some_and(|identity| identity.seeker_owner),
    };
    (top, bottom)
}

pub fn render_player_bar(ui: &mut egui::Ui, data: &PlayerBarData) {
    StyledPanel::sidebar_card()
        .inner_margin(egui::Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    crate::ui::game::game_ui::render_compact_user_row(
                        ui,
                        &data.name,
                        &data.elo,
                        data.online,
                        data.seeker,
                    );
                    ui.label(
                        egui::RichText::new(&data.status_line)
                            .size(crate::ui::responsive::small(11.5))
                            .color(UiColors::TEXT_SECONDARY),
                    );
                    // Reserve capture-row height from the start so the board does not shrink after a capture.
                    ui.allocate_ui(
                        egui::Vec2::new(ui.available_width(), CAPTURE_ROW_HEIGHT),
                        |ui| {
                            if !data.captures.is_empty() {
                                ui.horizontal(|ui| {
                                    crate::ui::game::game_ui::render_captured_pieces_tray(
                                        ui,
                                        &data.captures,
                                        data.is_dark_captures,
                                    );
                                    if data.capture_delta > 0 {
                                        ui.label(
                                            egui::RichText::new(format!("+{}", data.capture_delta))
                                                .size(crate::ui::responsive::small(11.0))
                                                .color(UiColors::TEXT_TERTIARY),
                                        );
                                    }
                                });
                            }
                        },
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(secs) = data.clock_secs {
                        ui.allocate_ui(egui::Vec2::new(104.0, PLAYER_BAR_HEIGHT - 16.0), |ui| {
                            crate::ui::game::game_ui::render_clock_bar(
                                ui,
                                secs,
                                data.clock_active,
                                data.clock_flagged,
                                data.pulse_alpha,
                            );
                        });
                    }
                });
            });
        });
}

/// One player in the phone's side column: name and clock on one row, captures under it.
pub fn render_compact_player(ui: &mut egui::Ui, data: &PlayerBarData) {
    use crate::ui::game::game_ui::{
        format_time, render_captured_pieces_tray, render_compact_user_row,
    };
    StyledPanel::sidebar_card()
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 24.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(secs) = data.clock_secs {
                    let color = if data.clock_flagged {
                        egui::Color32::from_rgb(255, 130, 0)
                    } else if data.clock_active && secs < 10.0 {
                        egui::Color32::from_rgb(255, 90, 90)
                    } else if data.clock_active {
                        egui::Color32::from_gray(240)
                    } else {
                        egui::Color32::from_gray(120)
                    };
                    ui.label(
                        egui::RichText::new(format_time(secs))
                            .size(20.0)
                            .strong()
                            .color(color),
                    );
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // A long name is cut off at the clock.
                    ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                    render_compact_user_row(ui, &data.name, &data.elo, data.online, data.seeker);
                });
            });
            // The row is always there, so a capture does not move the buttons below.
            ui.allocate_ui(egui::vec2(ui.available_width(), 18.0), |ui| {
                ui.set_min_height(18.0);
                ui.horizontal(|ui| {
                    render_captured_pieces_tray(ui, &data.captures, data.is_dark_captures);
                    if data.capture_delta > 0 {
                        ui.label(
                            egui::RichText::new(format!("+{}", data.capture_delta))
                                .size(12.0)
                                .color(UiColors::TEXT_TERTIARY),
                        );
                    }
                });
            });
        });
}

pub fn render_center_player_bars_3d(
    ctx: &egui::Context,
    top: &PlayerBarData,
    bottom: &PlayerBarData,
    top_bar_height: f32,
) {
    let bar_width = 440.0;
    egui::Area::new("center_player_bar_top".into())
        .order(egui::Order::Foreground)
        .interactable(false)
        .anchor(
            egui::Align2::CENTER_TOP,
            egui::vec2(0.0, top_bar_height + 12.0),
        )
        .show(ctx, |ui| {
            ui.set_width(bar_width);
            render_player_bar(ui, top);
        });
    egui::Area::new("center_player_bar_bottom".into())
        .order(egui::Order::Foreground)
        .interactable(false)
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -12.0))
        .show(ctx, |ui| {
            ui.set_width(bar_width);
            render_player_bar(ui, bottom);
        });
}
