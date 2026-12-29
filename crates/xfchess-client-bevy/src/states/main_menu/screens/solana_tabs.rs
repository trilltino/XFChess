use super::*;
#[cfg(feature = "solana")]
use xfchess_platform_api::money::{usdc, usdc_on, UNITS_PER_USDC};

#[cfg(feature = "solana")]
pub(super) fn render_create_tab(
    ui: &mut egui::Ui,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
    compliance: &mut crate::ui::compliance_modal::ComplianceState,
    // Free games now go through spawn_create_game too, which reads
    // lobby.cached_node_id directly — this param is no longer needed here.
    _node_id: Option<&str>,
    prices: Option<crate::multiplayer::vps_client::WagerPrices>,
    imported_session: Option<&crate::solana::session::SessionState>,
) {
    use crate::multiplayer::solana::lobby::EloMatchPref;

    ui.heading(
        egui::RichText::new("Create Game")
            .size(22.0)
            .color(egui::Color32::from_rgb(100, 200, 255))
            .strong(),
    );
    ui.add_space(12.0);

    let wallet_connected = lobby.cached_keypair_bytes.is_some();

    ui.label(
        egui::RichText::new("XFChess | Competitive Chess Server")
            .color(egui::Color32::LIGHT_GRAY)
            .size(12.0)
            .italics(),
    );
    Layout::small_space(ui);

    // Without a wallet only a free game is possible.
    if !wallet_connected {
        lobby.stake_units = 0;
        lobby.custom_stake_input.clear();
    }

    let mut typed_stake_error = None;
    if wallet_connected {
        ui.label(egui::RichText::new("Stake per player").size(14.0));
        typed_stake_error = render_stake_choice(ui, lobby);
        if crate::core::IS_DEVNET {
            ui.label(
                egui::RichText::new("Test USDC · no cash value")
                    .size(crate::ui::responsive::small(10.0))
                    .color(egui::Color32::from_rgb(200, 200, 210))
                    .italics(),
            );
        }
    } else {
        ui.label(
            egui::RichText::new("(Connect wallet to add a stake)")
                .size(crate::ui::responsive::small(11.0))
                .color(egui::Color32::from_rgb(200, 200, 210))
                .italics(),
        );
    }

    // The program moves ratings only for stakes of at least MIN_RATED_WAGER.
    let min_rated = xfchess_game::constants::MIN_RATED_WAGER;
    if lobby.stake_units < min_rated {
        ui.label(
            egui::RichText::new(format!(
                "Unrated below {}: the result is recorded, ratings do not change.",
                usdc(min_rated)
            ))
            .size(crate::ui::responsive::small(11.0))
            .color(egui::Color32::from_rgb(200, 200, 210))
            .italics(),
        );
    }

    Layout::small_space(ui);

    ui.label(egui::RichText::new("Time Control").size(13.0));
    ui.horizontal_wrapped(|ui| {
        for (label, base, inc) in [
            ("Bullet 1+0", 60u32, 0u32),
            ("Blitz 3+2", 180, 2),
            ("Blitz 5+0", 300, 0),
            ("Rapid 10+0", 600, 0),
            ("Rapid 15+10", 900, 10),
            ("30 min", 1800, 0),
        ] {
            let selected = lobby.time_control_base == base && lobby.time_control_inc == inc;
            let response = crate::ui::styles::StyledButton::chip(
                ui,
                label,
                selected,
                egui::Vec2::new(0.0, 28.0),
            );
            if response.clicked() {
                lobby.time_control_base = base;
                lobby.time_control_inc = inc;
            }
            ui.add_space(3.0);
        }
    });

    Layout::small_space(ui);

    // ELO matching preference (only relevant for rated or staked games)
    if lobby.match_type >= 1 || lobby.stake_units > 0 {
        ui.label(egui::RichText::new("ELO Matching").size(13.0));
        ui.horizontal(|ui| {
            for pref in [
                EloMatchPref::Strict,
                EloMatchPref::Expanded,
                EloMatchPref::Any,
            ] {
                let selected = lobby.elo_pref == pref;
                let response = crate::ui::styles::StyledButton::chip(
                    ui,
                    pref.label(),
                    selected,
                    egui::Vec2::new(0.0, 28.0),
                );
                if response.clicked() {
                    lobby.elo_pref = pref;
                }
                ui.add_space(3.0);
            }
        });
        Layout::small_space(ui);
    }

    Layout::small_space(ui);

    // The contract refuses other stakes; until the server answers, it has the last word.
    let stake_allowed = typed_stake_error.is_none()
        && (lobby.stake_units == 0
            || prices.is_none_or(|p| {
                (p.min_wager_units..=p.max_wager_units).contains(&lobby.stake_units)
            }));
    if let Some(error) = typed_stake_error {
        ui.colored_label(STAKE_PROBLEM, error.to_string());
        Layout::small_space(ui);
    } else if let Some(prices) = prices {
        render_wager_costs(ui, lobby.stake_units, &prices, stake_allowed);
    }

    let is_free_casual = lobby.stake_units == 0 && lobby.match_type == 0;
    let is_free_rated = lobby.stake_units == 0 && lobby.match_type == 1;
    let affordable = !wallet_connected || render_usdc_shortfall(ui, lobby, lobby.stake_units);
    let can_create = !matches!(lobby.status, LobbyStatus::Pending)
        && wallet_connected
        && stake_allowed
        && affordable;

    if wallet_connected {
        ui.colored_label(
            egui::Color32::from_rgb(160, 160, 160),
            "You'll approve this game in your wallet. XFChess pays the network cost.",
        );
        Layout::small_space(ui);
    }
    render_session_health_hint(ui, wallet_connected, imported_session);
    Layout::small_space(ui);

    let create_btn_text = if is_free_casual {
        "Host Free Game"
    } else if is_free_rated {
        "Host Free Rated Game"
    } else if crate::core::IS_DEVNET {
        "Create Test USDC Game"
    } else {
        "Create USDC Game"
    };

    let create_clicked = ui
        .add_sized(
            [ui.available_width(), 40.0],
            egui::Button::new(egui::RichText::new(create_btn_text).size(16.0).strong()).fill(
                if can_create {
                    egui::Color32::from_rgb(40, 100, 40)
                } else {
                    egui::Color32::from_rgb(40, 40, 40)
                },
            ),
        )
        .clicked();
    if create_clicked && !can_create {
        let reason = if !wallet_connected {
            "wallet not connected"
        } else if !stake_allowed {
            "stake outside the limits"
        } else if !affordable {
            "insufficient balance"
        } else {
            "create unavailable"
        };
        crate::multiplayer::network::vps::emit_client_event(
            crate::multiplayer::network::vps::ClientEvent::new("solana_create_game_blocked")
                .session_kind("per_game")
                .reason(reason),
        );
    }
    if create_clicked && can_create {
        // Require CARF compliance only for mainnet wagers; free games use wager_amount=0.
        let needs_compliance = !is_free_casual
            && !crate::core::IS_DEVNET
            && compliance.status != crate::ui::compliance_modal::SubmissionStatus::Success;
        if needs_compliance {
            compliance.show = true;
            if let Some(wallet_pubkey) = wallet_pubkey_from_cached(&lobby.cached_keypair_bytes) {
                compliance.pubkey = Some(wallet_pubkey.to_string());
            }
        } else if let Some(wallet_pubkey) = wallet_pubkey_from_cached(&lobby.cached_keypair_bytes) {
            let (tx, rx) = tokio::sync::oneshot::channel();
            spawn_create_game(
                lobby.cached_rpc_url.clone(),
                wallet_pubkey,
                lobby.stake_units,
                lobby.match_type,
                lobby.time_control_base,
                lobby.time_control_inc,
                tx,
            );
            lobby.tx_rx = Some(rx);
            lobby.status = LobbyStatus::Pending;
            lobby.announce_warning = None;
            info!(
                "[SOLANA_LOBBY] Creating game ({} each)",
                usdc(lobby.stake_units)
            );
        }
    }
}

#[cfg(feature = "solana")]
const STAKE_PROBLEM: egui::Color32 = egui::Color32::from_rgb(230, 110, 90);

/// Stakes offered with one press, in USDC units.
#[cfg(feature = "solana")]
const STAKE_CHOICES: [u64; 3] = [2 * UNITS_PER_USDC, 5 * UNITS_PER_USDC, 10 * UNITS_PER_USDC];

/// Free, the offered stakes, and a field for any other. Returns what is wrong with a
/// typed amount.
#[cfg(feature = "solana")]
fn render_stake_choice(
    ui: &mut egui::Ui,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
) -> Option<xfchess_platform_api::money::AmountError> {
    ui.horizontal_wrapped(|ui| {
        for units in std::iter::once(0).chain(STAKE_CHOICES) {
            let label = if units == 0 {
                "Free".to_string()
            } else {
                usdc(units)
            };
            let selected = lobby.custom_stake_input.is_empty() && lobby.stake_units == units;
            let size = egui::Vec2::new(0.0, 28.0);
            if crate::ui::styles::StyledButton::chip(ui, &label, selected, size).clicked() {
                lobby.stake_units = units;
                lobby.custom_stake_input.clear();
            }
            ui.add_space(3.0);
        }
        let typed = ui.add(
            egui::TextEdit::singleline(&mut lobby.custom_stake_input)
                .id(egui::Id::new("custom_stake_usdc"))
                .hint_text("Other")
                .desired_width(70.0),
        );
        if typed.changed() && lobby.custom_stake_input.trim().is_empty() {
            lobby.custom_stake_input.clear();
            lobby.stake_units = 0;
        }
    });
    if lobby.custom_stake_input.is_empty() {
        return None;
    }
    match xfchess_platform_api::money::parse(&lobby.custom_stake_input) {
        Ok(units) => {
            lobby.stake_units = units;
            None
        }
        Err(error) => {
            lobby.stake_units = 0;
            Some(error)
        }
    }
}

/// The accepted stakes, the fee taken from the pot and what the winner gets.
#[cfg(feature = "solana")]
fn render_wager_costs(
    ui: &mut egui::Ui,
    stake_units: u64,
    prices: &crate::multiplayer::vps_client::WagerPrices,
    stake_allowed: bool,
) {
    let grey = egui::Color32::from_rgb(160, 160, 160);
    if stake_units == 0 || !stake_allowed {
        ui.colored_label(
            if stake_allowed { grey } else { STAKE_PROBLEM },
            format!(
                "Stakes are from {} to {} each.",
                usdc(prices.min_wager_units),
                usdc(prices.max_wager_units)
            ),
        );
    } else {
        ui.colored_label(
            grey,
            format!(
                "Taken from the pot: {} platform fee.",
                usdc(prices.platform_fee_units)
            ),
        );
        ui.colored_label(
            egui::Color32::GOLD,
            format!(
                "Winner receives {}",
                usdc_on(prices.winner_receives(stake_units), crate::core::IS_DEVNET)
            ),
        );
    }
    Layout::small_space(ui);
}

/// Whether the wallet can pay `needed`; otherwise says how much is missing and where to
/// get it.
#[cfg(feature = "solana")]
fn render_usdc_shortfall(
    ui: &mut egui::Ui,
    lobby: &crate::multiplayer::solana::lobby::SolanaLobbyState,
    needed: u64,
) -> bool {
    use xfchess_platform_api::money::shortfall;
    let Some(missing) = shortfall(lobby.cached_spendable_units, needed) else {
        return true;
    };
    ui.colored_label(
        STAKE_PROBLEM,
        format!("You need {} more for this stake.", usdc(missing)),
    );
    if shortfall(lobby.cached_usdc_units, needed).is_none() {
        ui.small(
            "Part of your USDC is in a second account of this wallet. Send it to your own \
             wallet address to use it here.",
        );
    } else if crate::core::IS_DEVNET {
        ui.hyperlink_to(
            "Get free test USDC (choose Solana Devnet)",
            super::super::menu::FAUCET_URL,
        );
    }
    Layout::small_space(ui);
    false
}

#[cfg(feature = "solana")]
pub(super) fn render_join_tab(
    ui: &mut egui::Ui,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
    node_id: Option<&str>,
    secret_key_bytes: Option<[u8; 32]>,
    imported_session: Option<&crate::solana::session::SessionState>,
) {
    ui.label(egui::RichText::new("Enter Game ID:").size(14.0));
    ui.text_edit_singleline(&mut lobby.game_id_input);

    Layout::small_space(ui);

    let game_id_valid = lobby.game_id_input.trim().parse::<u64>().is_ok();
    let looking_up = matches!(lobby.status, LobbyStatus::Pending);
    let is_idle = matches!(lobby.status, LobbyStatus::Idle);

    // Auto-lookup only from Idle; rerunning after join success would overwrite
    // the transaction result with a lookup of an already-active game.
    if game_id_valid && is_idle && !lobby.game_id_input.is_empty() {
        if let Ok(game_id) = lobby.game_id_input.trim().parse::<u64>() {
            let (tx, rx) = tokio::sync::oneshot::channel();
            spawn_lookup_game(lobby.cached_rpc_url.clone(), game_id, tx);
            lobby.lookup_rx = Some(rx);
            lobby.status = LobbyStatus::Pending;
            info!("[SOLANA_LOBBY] Automatic lookup for game {}", game_id);
        }
    }

    if ui
        .add_sized(
            [ui.available_width(), 30.0],
            egui::Button::new("Manual Look Up"),
        )
        .clicked()
        && game_id_valid
        && !looking_up
    {
        if let Ok(game_id) = lobby.game_id_input.trim().parse::<u64>() {
            let (tx, rx) = tokio::sync::oneshot::channel();
            spawn_lookup_game(lobby.cached_rpc_url.clone(), game_id, tx);
            lobby.lookup_rx = Some(rx);
            lobby.status = LobbyStatus::Pending;
            info!("[SOLANA_LOBBY] Manual lookup for game {}", game_id);
        }
    }

    // Show fetched wager info + confirm join button
    if let LobbyStatus::Fetched {
        stake_units,
        game_id,
    } = lobby.status
    {
        ui.separator();
        Layout::small_space(ui);
        let stake_line = if stake_units == 0 {
            format!("Game #{game_id} is free")
        } else {
            format!(
                "Game #{game_id}: {} per player",
                usdc_on(stake_units, crate::core::IS_DEVNET)
            )
        };
        ui.label(egui::RichText::new(stake_line).color(egui::Color32::GOLD));
        let balance_line = format!("Your balance: {}", usdc(lobby.cached_usdc_units));
        ui.label(egui::RichText::new(balance_line).size(12.0));
        if let Some(host) = lobby.fetched_host {
            let host = crate::multiplayer::network::vps::wallet_label(&host.to_string());
            ui.label(egui::RichText::new(format!("Host: {host}")).size(12.0));
        }

        let sufficient = render_usdc_shortfall(ui, lobby, stake_units);
        let can_join = !matches!(lobby.status, LobbyStatus::Pending)
            && lobby.cached_keypair_bytes.is_some()
            && sufficient;

        ui.colored_label(
            egui::Color32::from_rgb(160, 160, 160),
            "You'll approve joining in your wallet. XFChess pays the network cost.",
        );
        render_session_health_hint(ui, lobby.cached_keypair_bytes.is_some(), imported_session);

        let join_clicked = ui
            .add_enabled(can_join, egui::Button::new("Confirm Join"))
            .clicked();
        if join_clicked && !can_join {
            let reason = if lobby.cached_keypair_bytes.is_none() {
                "wallet not connected"
            } else if !sufficient {
                "insufficient balance"
            } else {
                "join unavailable"
            };
            crate::multiplayer::network::vps::emit_client_event(
                crate::multiplayer::network::vps::ClientEvent::new("solana_join_game_blocked")
                    .game_id(game_id)
                    .session_kind("per_game")
                    .reason(reason),
            );
        }
        if join_clicked && can_join {
            if let Some(wallet_pubkey) = wallet_pubkey_from_cached(&lobby.cached_keypair_bytes) {
                if let Some(node_id) = node_id {
                    match crate::multiplayer::vps_client::p2p_join_game(
                        game_id.to_string(),
                        node_id,
                    ) {
                        Ok(Some(host_id)) => {
                            info!(
                                "[SOLANA_LOBBY] Relay join accepted for game {} (host {})",
                                game_id, host_id
                            );
                            // Send JOIN_ACK with the node ID so the host can establish move transport.
                            let display = lobby
                                .cached_display_name
                                .clone()
                                .unwrap_or_else(|| "Anonymous".to_string());
                            let elo = lobby.cached_elo;
                            let ack = format!("JOIN_ACK:{}|{}|{}", node_id, display, elo);
                            let ack_result = match secret_key_bytes {
                                Some(sk) => crate::multiplayer::vps_client::p2p_send_message(
                                    game_id.to_string(),
                                    node_id,
                                    &ack,
                                    &sk,
                                ),
                                None => Err("no signing key available yet".to_string()),
                            };
                            if let Err(e) = ack_result {
                                warn!("[SOLANA_LOBBY] JOIN_ACK send failed for {}: {}", game_id, e);
                            }
                        }
                        Ok(None) => warn!(
                            "[SOLANA_LOBBY] Relay join accepted without host node for game {}",
                            game_id
                        ),
                        Err(e) => warn!("[SOLANA_LOBBY] Relay join failed for {}: {}", game_id, e),
                    }
                }
                let (tx, rx) = tokio::sync::oneshot::channel();
                spawn_join_game(lobby.cached_rpc_url.clone(), wallet_pubkey, game_id, tx);
                // Copy fetched wager into create flow so poll_lobby_tasks can persist it
                lobby.stake_units = stake_units;
                lobby.tx_rx = Some(rx);
                lobby.status = LobbyStatus::Pending;
                info!(
                    "[SOLANA_LOBBY] Joining game {game_id} ({} each)",
                    usdc(stake_units)
                );
            }
        }
    }
}

#[cfg(feature = "solana")]
pub(super) fn render_solana_browse_tab(
    ui: &mut egui::Ui,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
    mut vps_state: Option<&mut crate::multiplayer::network::p2p_vps::P2PVpsState>,
) {
    use crate::multiplayer::solana::lobby::{spawn_join_game, LobbyStatus};

    let is_loading = vps_state
        .as_ref()
        .is_some_and(|vps| vps.is_game_list_loading());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Open Games")
                .size(14.0)
                .strong()
                .color(egui::Color32::GOLD),
        );
        if is_loading {
            ui.spinner();
        } else if ui.small_button("Refresh").clicked() {
            if let Some(vps) = vps_state.as_mut() {
                vps.last_poll = None;
            }
        }
    });
    ui.add_space(6.0);

    if is_loading && lobby.browse_games.is_empty() {
        ui.label(
            egui::RichText::new("Loading…")
                .size(12.0)
                .color(egui::Color32::GRAY)
                .italics(),
        );
        return;
    }

    // Include free and staked on-chain games in Solana browse results.
    let games = lobby.browse_games.clone();
    if games.is_empty() {
        ui.label(
            egui::RichText::new("No open games right now.")
                .size(12.0)
                .color(egui::Color32::GRAY),
        );
        return;
    }

    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
        for game in &games {
            let name = game.username.as_deref().unwrap_or(game.display_name.as_str());
            let mins = game.base_time_seconds / 60;
            let inc  = game.increment_seconds;
            let time_str = if inc > 0 { format!("{}+{}", mins, inc) } else { format!("{} min", mins) };
            let stake_str = if game.stake_units > 0 {
                usdc(game.stake_units)
            } else {
                "Free".to_string()
            };
            let stake_color = if game.stake_units > 0 {
                egui::Color32::GOLD
            } else {
                egui::Color32::from_rgb(120, 200, 120)
            };

            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(40, 35, 20, 220))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(100, 80, 20)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(name).size(13.0).color(egui::Color32::WHITE).strong());
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&time_str).size(crate::ui::responsive::small(11.0)).color(egui::Color32::from_rgb(160, 190, 255)));
                                ui.label(egui::RichText::new("·").size(crate::ui::responsive::small(11.0)).color(egui::Color32::GRAY));
                                ui.label(egui::RichText::new(&stake_str).size(crate::ui::responsive::small(11.0)).color(stake_color));
                                if let Some(elo) = game.elo {
                                    ui.label(egui::RichText::new("·").size(crate::ui::responsive::small(11.0)).color(egui::Color32::GRAY));
                                    ui.label(egui::RichText::new(format!("{} ELO", elo)).size(crate::ui::responsive::small(11.0)).color(egui::Color32::from_rgb(200, 160, 255)));
                                }
                            });
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let joinable = game.status == "Open";
                            let full = !joinable || game.players_joined >= game.capacity;
                            let can_join = !matches!(lobby.status, LobbyStatus::Pending)
                                && lobby.cached_keypair_bytes.is_some()
                                && lobby.cached_spendable_units >= game.stake_units
                                && joinable
                                && game.players_joined < game.capacity;
                            if ui.add_enabled(can_join, egui::Button::new(
                                egui::RichText::new(if full { "Full" } else { "Join" }).size(12.0).strong()
                            ).fill(if can_join { egui::Color32::from_rgb(140, 80, 0) } else { egui::Color32::from_rgb(60, 60, 60) }).corner_radius(4.0).min_size(egui::vec2(60.0, 28.0))).clicked() {
                                if let Some(pk) = wallet_pubkey_from_cached(&lobby.cached_keypair_bytes) {
                                    // Parse on-chain game IDs strictly as u64 PDA seeds; never use a hash fallback.
                                    if let Ok(game_id) = game.game_id.parse::<u64>() {
                                        if let Some(node_id) = lobby.cached_node_id.clone() {
                                            match crate::multiplayer::vps_client::p2p_join_game(game.game_id.clone(), &node_id) {
                                                Ok(Some(host_id)) => {
                                                    info!("[SOLANA_BROWSE] Relay join accepted for game {} (host {})", game.game_id, host_id);
                                                    // See render_join_tab's Confirm Join handler for why
                                                    // this JOIN_ACK is required for the game to connect.
                                                    let display = lobby
                                                        .cached_display_name
                                                        .clone()
                                                        .unwrap_or_else(|| "Anonymous".to_string());
                                                    let elo = lobby.cached_elo;
                                                    let ack = format!("JOIN_ACK:{}|{}|{}", node_id, display, elo);
                                                    let ack_result = match lobby.cached_secret_key_bytes {
                                                        Some(sk) => crate::multiplayer::vps_client::p2p_send_message(game.game_id.clone(), &node_id, &ack, &sk),
                                                        None => Err("no signing key available yet".to_string()),
                                                    };
                                                    if let Err(e) = ack_result {
                                                        warn!("[SOLANA_BROWSE] JOIN_ACK send failed for {}: {}", game.game_id, e);
                                                    }
                                                }
                                                Ok(None) => warn!("[SOLANA_BROWSE] Relay join accepted without host node for game {}", game.game_id),
                                                Err(e) => warn!("[SOLANA_BROWSE] Relay join failed for {}: {}", game.game_id, e),
                                            }
                                        }
                                        let (tx, rx) = tokio::sync::oneshot::channel();
                                        spawn_join_game(
                                            lobby.cached_rpc_url.clone(),
                                            pk,
                                            game_id,
                                            tx,
                                        );
                                        lobby.stake_units = game.stake_units;
                                        lobby.tx_rx = Some(rx);
                                        lobby.status = LobbyStatus::Pending;
                                        lobby.game_id_input = game_id.to_string();
                                        lobby.mode = crate::multiplayer::solana::lobby::LobbyMode::Join;
                                    }
                                }
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
    });
}

#[cfg(feature = "solana")]
pub(super) fn render_solana_tournament_tab(
    ui: &mut egui::Ui,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
    spectate_writer: &mut Option<
        crate::multiplayer::traits::MessageWriter<
            crate::multiplayer::spectator::SpectateViaLinkEvent,
        >,
    >,
) {
    let is_loading = lobby.tournament_rx.is_some();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Tournament Games")
                .size(14.0)
                .strong()
                .color(egui::Color32::GOLD),
        );
        if is_loading {
            ui.spinner();
        } else if ui.small_button("Refresh").clicked() {
            lobby.tournament_last_fetch = None;
        }
    });
    ui.add_space(6.0);

    if is_loading && lobby.tournament_games.is_empty() {
        ui.label(
            egui::RichText::new("Loading…")
                .size(12.0)
                .color(egui::Color32::GRAY)
                .italics(),
        );
        return;
    }

    if lobby.tournament_games.is_empty() {
        ui.label(
            egui::RichText::new("No on-chain tournament games right now.")
                .size(12.0)
                .color(egui::Color32::GRAY),
        );
        return;
    }

    let games = lobby.tournament_games.clone();
    egui::ScrollArea::vertical()
        .max_height(280.0)
        .show(ui, |ui| {
            for game in &games {
                let status_color = match game.status.as_str() {
                    "Active" => egui::Color32::from_rgb(120, 220, 120),
                    "Completed" => egui::Color32::GRAY,
                    _ => egui::Color32::from_rgb(220, 200, 120),
                };
                egui::Frame::new()
                    .fill(egui::Color32::from_rgba_unmultiplied(25, 30, 45, 220))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(60, 80, 130)))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(&game.tournament_name)
                                        .size(13.0)
                                        .color(egui::Color32::WHITE)
                                        .strong(),
                                );
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("Round {}", game.round + 1))
                                            .size(crate::ui::responsive::small(11.0))
                                            .color(egui::Color32::from_rgb(160, 190, 255)),
                                    );
                                    ui.label(
                                        egui::RichText::new("·")
                                            .size(crate::ui::responsive::small(11.0))
                                            .color(egui::Color32::GRAY),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} vs {}",
                                            game.white_label(),
                                            game.black_label()
                                        ))
                                        .size(crate::ui::responsive::small(11.0))
                                        .color(egui::Color32::LIGHT_GRAY),
                                    );
                                    ui.label(
                                        egui::RichText::new("·")
                                            .size(crate::ui::responsive::small(11.0))
                                            .color(egui::Color32::GRAY),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("Game {}", game.game_id))
                                            .size(crate::ui::responsive::small(11.0))
                                            .color(egui::Color32::from_rgb(200, 160, 255)),
                                    );
                                });
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let is_active = game.status == "Active";
                            if ui
                                .add_enabled(
                                    is_active,
                                    egui::Button::new(
                                        egui::RichText::new("Watch")
                                            .size(12.0)
                                            .color(egui::Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(if is_active {
                                        egui::Color32::from_rgb(60, 100, 160)
                                    } else {
                                        egui::Color32::from_rgb(60, 60, 60)
                                    })
                                    .corner_radius(4.0)
                                    .min_size(egui::vec2(60.0, 28.0)),
                                )
                                .clicked()
                            {
                                if let Some(ref mut w) = spectate_writer {
                                    w.write(crate::multiplayer::spectator::SpectateViaLinkEvent {
                                        game_id: game.game_id.to_string(),
                                        details: Some(
                                            crate::multiplayer::spectator::SpectatorMatchDetails {
                                                tournament_name: Some(game.tournament_name.clone()),
                                                round: Some(game.round),
                                                white: Some(game.white_label()),
                                                black: Some(game.black_label()),
                                            },
                                        ),
                                        tournament_id: Some(game.tournament_id),

                                        playlist: Vec::new(),
                                    });
                                }
                            }
                            ui.label(
                                egui::RichText::new(&game.status)
                                    .size(crate::ui::responsive::small(11.0))
                                    .color(status_color)
                                    .strong(),
                            );
                        });
                        });
                    });
                ui.add_space(4.0);
            }
        });
}
