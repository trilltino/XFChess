use crate::core::GameMode;
use crate::rendering::pieces::PieceColor;
use crate::ui::game::game_ui::resolve_player_names;
use crate::ui::styles::*;
use bevy_egui::egui;

const CHAT_CARD_HEIGHT: f32 = 280.0;
const CHAT_CARD_MIN_HEIGHT: f32 = 150.0;
const MOVE_LIST_HEIGHT: f32 = 260.0;
const MOVE_LIST_MIN_HEIGHT: f32 = 80.0;
/// Moves heading, spacing, card margins and the draw/resign buttons.
const MOVES_CHROME_HEIGHT: f32 = 150.0;

/// Split the height left under the match card between the move list and the chat
/// card. Both are bottom-anchored or fixed-size, so sizing them past the space
/// available draws the chat card over the draw/resign controls.
fn split_panel_height(available: f32, is_online: bool) -> (f32, f32) {
    let chat = if is_online {
        CHAT_CARD_HEIGHT.min((available * 0.4).max(CHAT_CARD_MIN_HEIGHT))
    } else {
        0.0
    };
    let moves =
        (available - chat - MOVES_CHROME_HEIGHT).clamp(MOVE_LIST_MIN_HEIGHT, MOVE_LIST_HEIGHT);
    (moves, chat)
}

/// The local player's colour and the opponent's.
fn seats(params: &crate::ui::system_params::game_ui::GameUIParams) -> (PieceColor, PieceColor) {
    let local_color = if *params.game_mode == GameMode::SinglePlayer {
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
    (local_color, opp_color)
}

pub fn render_game_left_panel(
    ui: &mut egui::Ui,
    params: &mut crate::ui::system_params::game_ui::GameUIParams,
) {
    let (local_color, opp_color) = seats(params);
    let is_spectating = *params.game_mode == GameMode::Spectator;
    let is_online = plays_online(params);

    // Match-info card and moves/controls are both pinned to the top of the
    // panel, just below the top HUD bar — not vertically centered.
    render_match_info_card(ui, params, local_color, opp_color, is_spectating);
    ui.add_space(10.0);
    let (move_list_height, chat_height) = split_panel_height(ui.available_height(), is_online);
    crate::ui::game::game_ui::render_moves_and_controls(ui, params, move_list_height);

    if is_online {
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            render_chat_card(ui, params, chat_height);
        });
    }
}

/// The phone's side column: both players stay in view, the rest scrolls under them.
pub fn render_compact_panel(
    ui: &mut egui::Ui,
    params: &mut crate::ui::system_params::game_ui::GameUIParams,
) {
    use crate::ui::game::player_bar::render_compact_player;

    const COMPACT_MOVES_HEIGHT: f32 = 84.0;
    ui.spacing_mut().item_spacing.y = 4.0;
    render_compact_player(ui, &params.player_bars_cache.top);
    render_compact_player(ui, &params.player_bars_cache.bottom);
    let (local_color, opp_color) = seats(params);
    let is_spectating = *params.game_mode == GameMode::Spectator;
    let is_online = plays_online(params);
    egui::ScrollArea::vertical()
        .id_salt("compact_game_panel")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            render_first_move_deadline(ui, params);
            crate::ui::game::game_ui::render_moves_and_controls(ui, params, COMPACT_MOVES_HEIGHT);
            if is_online {
                ui.add_space(6.0);
                render_chat_card(ui, params, CHAT_CARD_MIN_HEIGHT);
            }
            ui.add_space(6.0);
            render_match_info_card(ui, params, local_color, opp_color, is_spectating);
            #[cfg(feature = "solana")]
            if crate::ui::game::game_ui::has_solana_sidebar(params) {
                crate::ui::game::game_ui::render_solana_sidebar(ui, params);
            }
        });
}

fn render_first_move_deadline(
    ui: &mut egui::Ui,
    params: &crate::ui::system_params::game_ui::GameUIParams,
) {
    if params.first_move_deadline.active {
        ui.label(
            egui::RichText::new(format!(
                "{} seconds to play the first move",
                params.first_move_deadline.remaining.ceil().max(0.0) as u32
            ))
            .size(12.0)
            .color(UiColors::SUCCESS),
        );
    }
}

fn plays_online(params: &crate::ui::system_params::game_ui::GameUIParams) -> bool {
    matches!(
        *params.game_mode,
        GameMode::OnlineMultiplayer | GameMode::MultiplayerCompetitive
    )
}

fn render_chat_card(
    ui: &mut egui::Ui,
    params: &mut crate::ui::system_params::game_ui::GameUIParams,
    chat_height: f32,
) {
    StyledPanel::sidebar_card()
        .fill(UiColors::BG_MID)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_height(chat_height);
            let player_name = params
                .player_identity
                .as_ref()
                .map(|p| p.display_name().to_string())
                .unwrap_or_else(|| "me".to_string());
            let opponent_name = params
                .p2p_conn
                .as_ref()
                .and_then(|conn| conn.opponent_display_name.clone());
            // The card sits in a bottom-up layout; its contents read top to bottom.
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                crate::ui::game::chat_ui::render_chat_section(
                    ui,
                    &mut params.chat_state,
                    &mut params.chat_writer,
                    &player_name,
                    opponent_name.as_deref(),
                    (chat_height - 90.0).max(60.0),
                );
            });
        });
}

/// The program moves ratings only for games staked at `MIN_RATED_WAGER_LAMPORTS` or more;
/// smaller stakes and tournament games (created with no stake) only update the record.
#[cfg(feature = "solana")]
fn competitive_game_moves_rating(params: &crate::ui::system_params::game_ui::GameUIParams) -> bool {
    params
        .competitive_match
        .as_ref()
        .is_some_and(|m| m.wager_lamports >= xfchess_game::constants::MIN_RATED_WAGER_LAMPORTS)
}

/// Without the Solana feature there is no on-chain rating to move.
#[cfg(not(feature = "solana"))]
fn competitive_game_moves_rating(_: &crate::ui::system_params::game_ui::GameUIParams) -> bool {
    false
}

fn render_match_info_card(
    ui: &mut egui::Ui,
    params: &mut crate::ui::system_params::game_ui::GameUIParams,
    local_color: PieceColor,
    opp_color: PieceColor,
    is_spectating: bool,
) {
    let game_mode = *params.game_mode;
    let tc = params.active_time_control.control;

    // Every non-online mode is inherently unrated. Online games (on-chain lobbies
    // run as OnlineMultiplayer too) are Rated only when the stake moves ratings.
    let headline = match game_mode {
        GameMode::OnlineMultiplayer | GameMode::MultiplayerCompetitive
            if competitive_game_moves_rating(params) =>
        {
            "Rated"
        }
        GameMode::MultiplayerCompetitive => "Unrated",
        GameMode::Spectator => "Spectating",
        GameMode::PgnReplay => "Replay",
        GameMode::Puzzle => "Puzzle",
        _ => "Casual",
    };

    StyledPanel::sidebar_card()
        .fill(UiColors::BG_MID)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(headline.to_uppercase())
                    .size(TextSize::MD)
                    .family(egui::FontFamily::Name("CinzelBold".into()))
                    .color(UiColors::TEXT_PRIMARY),
            );
            ui.add_space(10.0);
            let sep_w = ui.available_width();
            let (sep_rect, _) =
                ui.allocate_exact_size(egui::Vec2::new(sep_w, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(sep_rect, 0.0, UiColors::BORDER);
            ui.add_space(12.0);

            let (white_elo, black_elo) = {
                let (_, white_elo, _, black_elo) =
                    resolve_player_names(params, local_color, is_spectating);
                (white_elo, black_elo)
            };
            let (top_color, bot_color) = if is_spectating {
                (PieceColor::Black, PieceColor::White)
            } else {
                (opp_color, local_color)
            };
            let top_elo = if top_color == PieceColor::White {
                &white_elo
            } else {
                &black_elo
            };
            let bot_elo = if bot_color == PieceColor::White {
                &white_elo
            } else {
                &black_elo
            };

            let opp_label = if is_spectating {
                "Black Rating"
            } else if game_mode == GameMode::SinglePlayer {
                "Computer Rating"
            } else {
                "Opponent Rating"
            };
            let local_label = if is_spectating {
                "White Rating"
            } else {
                "Your Rating"
            };

            stat_row(ui, &tc.short_label(), "Time Control");
            ui.add_space(10.0);
            stat_row(
                ui,
                if top_elo.is_empty() { "—" } else { top_elo },
                opp_label,
            );
            ui.add_space(10.0);
            stat_row(
                ui,
                if bot_elo.is_empty() { "—" } else { bot_elo },
                local_label,
            );

            // A phone shows it above the move list instead.
            if params.first_move_deadline.active && !crate::ui::responsive::is_compact(ui.ctx()) {
                ui.add_space(10.0);
                render_first_move_deadline(ui, params);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_list_and_chat_never_exceed_the_space_available() {
        for available in [420.0, 520.0, 600.0, 700.0, 900.0] {
            let (moves, chat) = split_panel_height(available, true);
            assert!(
                moves + chat + MOVES_CHROME_HEIGHT <= available + 0.5,
                "{available}px overflowed: moves {moves}, chat {chat}"
            );
            assert!(chat >= CHAT_CARD_MIN_HEIGHT && moves >= MOVE_LIST_MIN_HEIGHT);
        }
    }

    #[test]
    fn a_tall_panel_keeps_the_full_size_cards() {
        assert_eq!(
            split_panel_height(900.0, true),
            (MOVE_LIST_HEIGHT, CHAT_CARD_HEIGHT)
        );
        assert_eq!(split_panel_height(900.0, false), (MOVE_LIST_HEIGHT, 0.0));
    }
}
