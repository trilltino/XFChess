use super::*;

#[cfg(feature = "solana")]
pub(super) fn resolve_online_player_name(
    player_identity: Option<&crate::states::main_menu::PlayerIdentity>,
    fallback_name: Option<&str>,
) -> String {
    player_identity
        .and_then(|id| id.username.as_ref())
        .filter(|name| !name.trim().is_empty())
        .cloned()
        .or_else(|| fallback_name.map(str::to_string))
        .unwrap_or_default()
}

#[cfg(feature = "solana")]
pub(super) fn resolve_opponent_display_name(
    p2p_display_name: Option<&str>,
    vps_username: &str,
) -> String {
    p2p_display_name
        .filter(|n| !n.is_empty())
        .unwrap_or(vps_username)
        .to_string()
}

/// An opponent without a name of their own is shown by wallet.
#[cfg(feature = "solana")]
fn name_or_wallet(name: String, wallet: Option<&str>) -> String {
    match wallet {
        Some(wallet) if name.trim().is_empty() || name == "Anonymous" => {
            crate::multiplayer::network::vps::wallet_label(wallet)
        }
        _ => name,
    }
}

/// The players' names in a watched game, or the colours when the link named nobody.
fn spectated_names(
    details: Option<&crate::multiplayer::spectator::SpectatorMatchDetails>,
) -> (String, String) {
    let name = |known: Option<&String>, colour: &str| {
        known
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| colour.to_string())
    };
    (
        name(details.and_then(|d| d.white.as_ref()), "White"),
        name(details.and_then(|d| d.black.as_ref()), "Black"),
    )
}

pub(crate) fn resolve_player_names(
    params: &crate::ui::system_params::game_ui::GameUIParams,
    #[cfg_attr(not(feature = "solana"), allow(unused_variables))] local_color: PieceColor,
    is_spectating: bool,
) -> (String, String, String, String) {
    let white_name: String;
    let white_elo: String;
    let black_name: String;
    let black_elo: String;

    if is_spectating {
        (white_name, black_name) =
            spectated_names(params.spectator_match.as_ref().map(|info| &info.0));
        // Spectator links carry names but no ratings.
        white_elo = String::new();
        black_elo = String::new();
    } else if *params.game_mode == crate::core::GameMode::SinglePlayer {
        let ai_color = params.ai_params.ai_config.mode.ai_color();
        let human_color = match ai_color {
            PieceColor::White => PieceColor::Black,
            PieceColor::Black => PieceColor::White,
        };
        let ai_name = "Computer".to_string();
        let ai_elo = params
            .ai_params
            .ai_config
            .difficulty
            .elo_label()
            .to_string();
        let human_name = params
            .player_identity
            .as_ref()
            .filter(|id| id.username.is_some())
            .map(|id| id.display_name().to_string())
            .unwrap_or_else(|| match human_color {
                PieceColor::White => "White".to_string(),
                PieceColor::Black => "Black".to_string(),
            });
        let human_elo = params
            .player_identity
            .as_ref()
            .map(|id| id.hud_elo_label())
            .unwrap_or_default();
        match ai_color {
            PieceColor::White => {
                white_name = ai_name;
                white_elo = ai_elo;
                black_name = human_name;
                black_elo = human_elo;
            }
            PieceColor::Black => {
                white_name = human_name;
                white_elo = human_elo;
                black_name = ai_name;
                black_elo = ai_elo;
            }
        }
    } else {
        #[cfg(feature = "solana")]
        {
            if let (Some(profile), Some(comp)) = (
                params.solana_profile.as_ref(),
                params.competitive_match.as_ref(),
            ) {
                // Prefer the signed-in local identity while the async profile name is pending.
                let local_name = resolve_online_player_name(
                    params.player_identity.as_ref().map(|id| id.as_ref()),
                    Some(profile.username.as_str()),
                );
                // Use the handshake display name while the opponent's async profile lookup is pending.
                let opponent_name = resolve_opponent_display_name(
                    params
                        .p2p_conn
                        .as_ref()
                        .and_then(|c| c.opponent_display_name.as_deref()),
                    comp.opponent_username.as_str(),
                );
                let opponent_name = name_or_wallet(
                    opponent_name,
                    params
                        .causal_chain
                        .as_ref()
                        .zip(params.solana_sync.as_ref().and_then(|sync| sync.game_id))
                        .and_then(|(causal, game_id)| causal.opponent_wallet(game_id, local_color)),
                );
                let is_white_local = local_color == PieceColor::White;
                if is_white_local {
                    white_name = local_name;
                    white_elo = format!("{}", profile.elo);
                    black_name = opponent_name;
                    black_elo = format!("{}", comp.opponent_elo);
                } else {
                    black_name = local_name;
                    black_elo = format!("{}", profile.elo);
                    white_name = opponent_name;
                    white_elo = format!("{}", comp.opponent_elo);
                }
            } else {
                white_name = params.players.player_1.name.clone();
                white_elo = String::new();
                black_name = params.players.player_2.name.clone();
                black_elo = String::new();
            }
        }
        #[cfg(not(feature = "solana"))]
        {
            white_name = params.players.player_1.name.clone();
            white_elo = String::new();
            black_name = params.players.player_2.name.clone();
            black_elo = String::new();
        }
    }

    (white_name, white_elo, black_name, black_elo)
}

pub(crate) fn render_compact_user_row(
    ui: &mut egui::Ui,
    name: &str,
    _elo: &str,
    online: Option<bool>,
    seeker: bool,
) {
    let display_name = if name.is_empty() { "Player" } else { name };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        // Online indicator dot via unicode — no allocate/painter needed
        if let Some(is_online) = online {
            let (dot, col) = if is_online {
                ("●", egui::Color32::from_rgb(80, 200, 80))
            } else {
                ("●", egui::Color32::from_gray(70))
            };
            ui.label(
                egui::RichText::new(dot)
                    .size(crate::ui::responsive::small(9.0))
                    .color(col),
            );
        }
        // Identicon badge via Frame — avoids allocate+painter cursor bug
        let ic_color = identicon_color(display_name);
        let initial = display_name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .next()
            .unwrap_or('?');
        egui::Frame::NONE
            .fill(ic_color)
            .corner_radius(12.0)
            .inner_margin(egui::Margin::symmetric(5, 2))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(initial.to_string())
                        .size(crate::ui::responsive::small(11.0))
                        .color(egui::Color32::WHITE)
                        .strong(),
                );
            });
        // Name
        ui.label(
            egui::RichText::new(display_name)
                .size(13.0)
                .color(UiColors::TEXT_PRIMARY)
                .strong(),
        );
        if seeker {
            seeker_badge(ui);
        }
    });
}

/// Small "Seeker" tag for a verified Seeker Genesis Token owner. Cosmetic only.
pub(crate) fn seeker_badge(ui: &mut egui::Ui) {
    egui::Frame::NONE
        .fill(egui::Color32::from_rgb(30, 90, 100))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new("Seeker")
                    .size(crate::ui::responsive::small(10.0))
                    .color(egui::Color32::WHITE)
                    .strong(),
            );
        });
}

pub fn identicon_color(name: &str) -> egui::Color32 {
    let mut hash: u32 = 2166136261;
    for b in name.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    // Map to 8 hue buckets (HSL-like, pre-defined colors)
    let colors = [
        egui::Color32::from_rgb(70, 130, 200),  // blue
        egui::Color32::from_rgb(60, 160, 100),  // green
        egui::Color32::from_rgb(200, 90, 60),   // red-orange
        egui::Color32::from_rgb(140, 80, 200),  // purple
        egui::Color32::from_rgb(200, 150, 40),  // amber
        egui::Color32::from_rgb(40, 170, 170),  // teal
        egui::Color32::from_rgb(200, 70, 140),  // pink
        egui::Color32::from_rgb(100, 100, 120), // slate
    ];
    colors[(hash as usize) % colors.len()]
}

pub(crate) fn render_captured_pieces_tray(
    ui: &mut egui::Ui,
    pieces: &[crate::rendering::pieces::PieceType],
    is_dark: bool,
) {
    use crate::rendering::pieces::PieceType;
    if pieces.is_empty() {
        return;
    }

    let (sym_color, _bg) = if is_dark {
        (
            egui::Color32::from_gray(30),
            egui::Color32::from_rgba_unmultiplied(230, 220, 195, 60),
        )
    } else {
        (
            egui::Color32::from_gray(225),
            egui::Color32::from_rgba_unmultiplied(50, 50, 60, 60),
        )
    };

    let mut sorted = pieces.to_vec();
    let order = |p: &PieceType| match p {
        PieceType::Queen => 0,
        PieceType::Rook => 1,
        PieceType::Bishop => 2,
        PieceType::Knight => 3,
        PieceType::Pawn => 4,
        PieceType::King => 5,
    };
    sorted.sort_by_key(order);

    // Keep captures on one stable row so adding a captured piece cannot grow
    // the player bar and resize the 2D board underneath it.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for pt in &sorted {
            let sym = if is_dark {
                match pt {
                    PieceType::Queen => "♛",
                    PieceType::Rook => "♜",
                    PieceType::Bishop => "♝",
                    PieceType::Knight => "♞",
                    PieceType::Pawn => "♟",
                    PieceType::King => "♚",
                }
            } else {
                match pt {
                    PieceType::Queen => "♕",
                    PieceType::Rook => "♖",
                    PieceType::Bishop => "♗",
                    PieceType::Knight => "♘",
                    PieceType::Pawn => "♙",
                    PieceType::King => "♔",
                }
            };
            ui.label(egui::RichText::new(sym).size(17.0).color(sym_color));
        }
    });
}

#[cfg(all(test, feature = "solana"))]
mod tests {
    use super::*;
    use crate::states::main_menu::PlayerIdentity;

    #[test]
    fn a_watched_game_shows_its_players_or_the_colours() {
        let details = crate::multiplayer::spectator::SpectatorMatchDetails {
            white: Some("Ada".to_string()),
            ..Default::default()
        };
        assert_eq!(
            spectated_names(Some(&details)),
            ("Ada".to_string(), "Black".to_string())
        );
        assert_eq!(
            spectated_names(None),
            ("White".to_string(), "Black".to_string())
        );
    }

    #[test]
    fn only_a_nameless_opponent_is_shown_by_wallet() {
        // Too short to look up, so no request is made.
        assert_eq!(name_or_wallet(String::new(), Some("abc")), "abc");
        assert_eq!(name_or_wallet("Anonymous".into(), Some("abc")), "abc");
        assert_eq!(name_or_wallet("Ada".into(), Some("abc")), "Ada");
        assert_eq!(name_or_wallet(String::new(), None), "");
    }

    #[test]
    fn prefers_signed_in_username_for_local_hud_name() {
        let identity = PlayerIdentity {
            username: Some("Alice".to_string()),
            ..Default::default()
        };

        assert_eq!(
            resolve_online_player_name(Some(&identity), Some("Bob")),
            "Alice"
        );
    }

    #[test]
    fn falls_back_to_profile_name_when_identity_has_no_username() {
        let identity = PlayerIdentity::default();

        assert_eq!(
            resolve_online_player_name(Some(&identity), Some("Bob")),
            "Bob"
        );
    }

    #[test]
    fn prefers_p2p_handshake_name_when_vps_fetch_hasnt_resolved_yet() {
        assert_eq!(resolve_opponent_display_name(Some("Tinog"), ""), "Tinog");
    }

    #[test]
    fn falls_back_to_vps_username_when_p2p_name_unavailable() {
        assert_eq!(resolve_opponent_display_name(None, "Tinog"), "Tinog");
    }

    #[test]
    fn falls_back_to_vps_username_when_p2p_name_is_empty_string() {
        assert_eq!(resolve_opponent_display_name(Some(""), "Tinog"), "Tinog");
    }

    #[test]
    fn prefers_p2p_name_over_a_populated_vps_username_too() {
        // Not just an empty-vs-nonempty tiebreak — P2P is the more current,
        // same-frame source, so it wins even when the VPS value is also set.
        assert_eq!(
            resolve_opponent_display_name(Some("Tinog"), "StaleName"),
            "Tinog"
        );
    }
}
