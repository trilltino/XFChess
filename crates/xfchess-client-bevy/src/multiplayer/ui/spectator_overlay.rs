use crate::core::state::MenuState;
use crate::core::state::{GameMode, GameState};
use crate::multiplayer::network::online_game_session::OnlineChatMessage;
use crate::multiplayer::spectator::{
    SpectateViaLinkEvent, SpectatorClockState, SpectatorMatchDetails, SpectatorMatchInfo,
    SpectatorPlaylistEntry, SpectatorSession,
};
use crate::multiplayer::traits::{MessageReader, MessageWriter};
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};

const CHAT_MAX: usize = 8;

#[derive(Resource, Default)]
pub struct SpectatorChatLog {
    pub messages: Vec<(String, String)>, // (player, text)
}

pub struct SpectatorOverlayPlugin;

impl Plugin for SpectatorOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SpectatorChatLog>()
            .add_systems(
                Update,
                drain_braid_chat_to_spectator_log
                    .in_set(crate::core::schedule::ReceiveSet::Feeds)
                    .run_if(resource_equals(GameMode::Spectator)),
            )
            .add_systems(
                bevy_egui::EguiPrimaryContextPass,
                spectator_hud_system.run_if(resource_equals(GameMode::Spectator)),
            );
    }
}

fn drain_braid_chat_to_spectator_log(
    mut chat_events: MessageReader<OnlineChatMessage>,
    mut log: ResMut<SpectatorChatLog>,
) {
    for msg in chat_events.read() {
        if log.messages.len() >= CHAT_MAX {
            log.messages.remove(0);
        }
        log.messages.push((msg.player.clone(), msg.text.clone()));
    }
}

pub fn spectator_hud_system(
    mut contexts: EguiContexts,
    mut game_mode: ResMut<GameMode>,
    mut session: ResMut<SpectatorSession>,
    match_info: Res<SpectatorMatchInfo>,
    clock: Res<SpectatorClockState>,
    mut chat_log: ResMut<SpectatorChatLog>,
    mut next_state: ResMut<NextState<GameState>>,
    mut next_menu: ResMut<NextState<MenuState>>,
    mut spectate_events: MessageWriter<SpectateViaLinkEvent>,
) {
    let Some(game_id) = session.game_id.clone() else {
        return;
    };
    let Ok(ctx) = contexts.ctx_mut() else { return };

    let info = &match_info.0;
    let mut leave_clicked = false;
    let mut back_to_tournament = false;
    let mut switch_to: Option<SpectatorPlaylistEntry> = None;

    egui::Panel::bottom("spectator_hud")
        .frame(egui::Frame {
            fill: egui::Color32::from_rgba_unmultiplied(20, 20, 20, 210),
            inner_margin: egui::Margin::symmetric(12, 6),
            ..egui::Frame::NONE
        })
        .show(
            &mut crate::ui::egui_ext::viewport_ui(ctx, "spectator_hud"),
            |ui| {
                ui.horizontal(|ui| {
                    // Left: matchup (player names when known) + tournament context.
                    let title = match (&info.white, &info.black) {
                        (Some(w), Some(b)) => format!("{} vs {}", w, b),
                        (Some(w), None) => format!("Watching {}", w),
                        _ => format!("Spectating game {}", game_id),
                    };
                    ui.label(
                        egui::RichText::new(title)
                            .size(13.0)
                            .color(egui::Color32::WHITE)
                            .strong(),
                    );
                    if let Some(ref tname) = info.tournament_name {
                        let round_str = info
                            .round
                            .map(|r| format!(" · Round {}", r + 1))
                            .unwrap_or_default();
                        ui.label(
                            egui::RichText::new(format!("{}{}", tname, round_str))
                                .size(crate::ui::responsive::small(11.0))
                                .color(egui::Color32::from_rgb(255, 200, 100))
                                .italics(),
                        );
                    }

                    // Feed badge: delayed (anti-ghosting HTTP feed) vs live gossip.
                    let (badge, badge_color) = if !session.delay_checked {
                        ("· CONNECTING", egui::Color32::GRAY)
                    } else if session.delayed {
                        ("· DELAYED FEED", egui::Color32::from_rgb(220, 180, 60))
                    } else {
                        ("· LIVE", egui::Color32::from_rgb(120, 220, 120))
                    };
                    ui.label(
                        egui::RichText::new(badge)
                            .size(crate::ui::responsive::small(11.0))
                            .color(badge_color)
                            .strong(),
                    );

                    ui.separator();

                    // Centre: clocks, labelled with names when known.
                    let fmt_clock = |ms: u64| -> String {
                        let s = ms / 1000;
                        format!("{:02}:{:02}", s / 60, s % 60)
                    };
                    let white_color = if clock.white_to_move {
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::GRAY
                    };
                    let black_color = if !clock.white_to_move {
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::GRAY
                    };
                    let white_tag = info.white.as_deref().unwrap_or("White");
                    let black_tag = info.black.as_deref().unwrap_or("Black");
                    ui.label(
                        egui::RichText::new(format!(
                            "⬜ {} {}",
                            white_tag,
                            fmt_clock(clock.white_ms)
                        ))
                        .size(13.0)
                        .color(white_color)
                        .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "⬛ {} {}",
                            black_tag,
                            fmt_clock(clock.black_ms)
                        ))
                        .size(13.0)
                        .color(black_color)
                        .strong(),
                    );

                    // Right: leave, return to the tournament, and hop between its
                    // other live games without going back to a menu.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Leave")
                                        .size(12.0)
                                        .color(egui::Color32::WHITE)
                                        .strong(),
                                )
                                .fill(egui::Color32::from_rgb(120, 50, 50))
                                .corner_radius(4.0)
                                .min_size(egui::vec2(60.0, 24.0)),
                            )
                            .clicked()
                        {
                            leave_clicked = true;
                        }

                        if crate::core::TOURNAMENTS_ENABLED
                            && session.tournament_id.is_some()
                            && ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("← Tournament")
                                            .size(12.0)
                                            .color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(60, 70, 100))
                                    .corner_radius(4.0)
                                    .min_size(egui::vec2(100.0, 24.0)),
                                )
                                .clicked()
                        {
                            back_to_tournament = true;
                        }

                        // Next/previous are offered only when the playlist this
                        // session was opened with holds more than one game.
                        if let Some(next) = session.sibling(1) {
                            let tip = format!("{} vs {}", next.white, next.black);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("Next ▶")
                                            .size(12.0)
                                            .color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(60, 100, 160))
                                    .corner_radius(4.0)
                                    .min_size(egui::vec2(70.0, 24.0)),
                                )
                                .on_hover_text(tip)
                                .clicked()
                            {
                                switch_to = Some(next.clone());
                            }
                        }
                        if let Some(prev) = session.sibling(-1) {
                            let tip = format!("{} vs {}", prev.white, prev.black);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("◀ Prev")
                                            .size(12.0)
                                            .color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(60, 100, 160))
                                    .corner_radius(4.0)
                                    .min_size(egui::vec2(70.0, 24.0)),
                                )
                                .on_hover_text(tip)
                                .clicked()
                            {
                                switch_to = Some(prev.clone());
                            }
                        }
                    });
                });

                if !chat_log.messages.is_empty() {
                    ui.add_space(2.0);
                    for (player, text) in &chat_log.messages {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{}:", player))
                                    .size(crate::ui::responsive::small(11.0))
                                    .color(egui::Color32::from_rgb(120, 180, 255))
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(text)
                                    .size(crate::ui::responsive::small(11.0))
                                    .color(egui::Color32::LIGHT_GRAY),
                            );
                        });
                    }
                }
            },
        );

    // Switching games reuses the whole spectate entry path — `begin_session`
    // tears the previous feed down, so no board state carries over.
    if let Some(entry) = switch_to {
        chat_log.messages.clear();
        spectate_events.write(SpectateViaLinkEvent {
            game_id: entry.game_id.clone(),
            details: Some(SpectatorMatchDetails {
                tournament_name: match_info.0.tournament_name.clone(),
                round: Some(entry.round),
                white: Some(entry.white.clone()),
                black: Some(entry.black),
            }),
            tournament_id: session.tournament_id,
            playlist: session.playlist.clone(),
        });
        return;
    }

    // Back to the tournament: leave the game but land on the tournament
    // screen, not the top-level menu, so the viewer can pick another game.
    if back_to_tournament {
        session.leave();
        chat_log.messages.clear();
        *game_mode = GameMode::SinglePlayer;
        next_menu.set(MenuState::Tournaments);
        next_state.set(GameState::MainMenu);
        return;
    }

    // Leave: tear down the spectator session and return to the main menu.
    if leave_clicked {
        session.leave();
        chat_log.messages.clear();
        *game_mode = GameMode::SinglePlayer;
        next_state.set(GameState::MainMenu);
    }
}
