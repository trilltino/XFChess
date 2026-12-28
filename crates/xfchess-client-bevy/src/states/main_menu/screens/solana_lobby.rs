use super::*;

#[cfg(feature = "solana")]
pub(in super::super) fn ui_solana_lobby(ui: &mut egui::Ui, ctx: &mut MainMenuUIContext) {
    let Some(mut lobby) = ctx.solana_lobby.take() else {
        ui.label("Solana lobby not available.");
        return;
    };

    lobby.cached_display_name = Some(ctx.player_identity.display_name().to_string());
    lobby.cached_node_id = ctx.network_state.as_ref().and_then(|ns| {
        ns.node_id
            .map(|id| bs58::encode(id.as_bytes()).into_string())
    });
    lobby.cached_secret_key_bytes = ctx
        .network_state
        .as_ref()
        .and_then(|ns| ns.secret_key_bytes);

    ui.vertical_centered(|ui| {
        Layout::section_space(ui);

        if ui.button("< Back").clicked() {
            close_solana_lobby(ctx, &mut lobby);
        }

        Layout::section_space(ui);

        ui.label(
            egui::RichText::new("SOLANA WAGER LOBBY")
                .size(24.0)
                .color(egui::Color32::from_rgb(255, 150, 100))
                .strong(),
        );

        // Resume only from verified chain state and move history, retaining board and nonce.
        if let Some(rejoin_id) = lobby.rejoin_game_id {
            use crate::multiplayer::resume::ResumeStatus;
            let wallet = ctx.solana_state.as_ref().and_then(|s| s.wallet_pubkey);
            let rpc_url = lobby.cached_rpc_url.clone();
            ui.separator();
            ui.horizontal(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 220, 50),
                    format!("Game {rejoin_id} is still in progress. Its clock keeps running."),
                );
                if let Some(resume) = ctx.resume.as_mut() {
                    if resume.is_checking() {
                        ui.spinner();
                        ui.label("Verifying game…");
                    } else if let Some(wallet) = wallet {
                        if ui.button("Resume game").clicked() {
                            resume.request(
                                rejoin_id,
                                wallet,
                                rpc_url.clone(),
                            );
                        }
                    }
                }
                if ui.small_button("Dismiss").clicked() {
                    lobby.rejoin_game_id = None;
                }
            });
            if let Some(ResumeStatus::Failed { game_id, message }) =
                ctx.resume.as_ref().map(|r| r.status.clone())
            {
                if game_id == rejoin_id {
                    ui.colored_label(egui::Color32::from_rgb(255, 160, 120), message);
                }
            }
            ui.separator();
        }
        if lobby.rejoin_lookup_error.is_some() {
            ui.colored_label(
                egui::Color32::from_rgb(255, 200, 100),
                "Could not check for an existing game. Try again when connected.",
            );
        }
        Layout::item_space(ui);

        // Report the actual chain denomination. A fiat conversion of devnet
        // test SOL must not appear to be a spendable dollar wallet balance.
        let balance = lobby.cached_balance;
        let wallet_ready = lobby.cached_keypair_bytes.is_some();
        if wallet_ready {
            let balance_text = format!("Wallet balance: {balance:.4} devnet SOL");
            ui.label(egui::RichText::new(balance_text).color(egui::Color32::GOLD));
        } else {
            ui.colored_label(egui::Color32::YELLOW, "Wallet not connected");
            if ui.button("Connect Wallet").clicked() {
                wallet_signer::open_wallet_connect();
            }
        }

        Layout::item_space(ui);

        // Hide forms for post-transaction Create states only while Create is active;
        // stale Create status must not hide Join or Browse.
        let in_post_state = lobby.mode == LobbyMode::Create
            && matches!(
                lobby.status,
                LobbyStatus::WaitingForOpponent { .. }
                    | LobbyStatus::OpponentJoined { .. }
                    | LobbyStatus::Success(_)
            );

        let usd_per_sol = ctx
            .sol_usd_wager_rate
            .as_ref()
            .and_then(|r| r.current.as_ref())
            .map(|s| s.usd_per_sol);
        let wager_prices = ctx.sol_usd_wager_rate.as_ref().and_then(|r| r.prices);

        if !in_post_state {
            // Entered via "Find Wagered Game" ⇒ join/browse only; never let the
            // hidden Create tab stay active.
            if !lobby.allow_create && lobby.mode == LobbyMode::Create {
                lobby.mode = LobbyMode::Browse;
            }

            // Tab switcher
            ui.horizontal(|ui| {
                if lobby.allow_create
                    && ui
                        .selectable_label(lobby.mode == LobbyMode::Create, "Create Game")
                        .clicked()
                {
                    lobby.mode = LobbyMode::Create;
                    lobby.status = LobbyStatus::Idle;
                }
                if ui
                    .selectable_label(lobby.mode == LobbyMode::Join, "Join by ID")
                    .clicked()
                {
                    lobby.mode = LobbyMode::Join;
                    lobby.status = LobbyStatus::Idle;
                }
                if ui
                    .selectable_label(lobby.mode == LobbyMode::Browse, "Browse Games")
                    .clicked()
                {
                    lobby.mode = LobbyMode::Browse;
                    lobby.status = LobbyStatus::Idle;
                    if let Some(vps) = ctx.p2p_vps_state.as_mut() {
                        vps.last_poll = None;
                    }
                }
                if crate::core::TOURNAMENTS_ENABLED
                    && ui
                        .selectable_label(lobby.mode == LobbyMode::Tournament, "Tournament")
                        .clicked()
                {
                    lobby.mode = LobbyMode::Tournament;
                    lobby.status = LobbyStatus::Idle;
                    lobby.tournament_last_fetch = None; // trigger immediate refresh
                }
            });

            ui.separator();
            Layout::item_space(ui);

            let node_id_b58 = ctx.network_state.as_ref().and_then(|ns| {
                ns.node_id
                    .map(|id| bs58::encode(id.as_bytes()).into_string())
            });
            let secret_key_bytes = ctx.network_state.as_ref().and_then(|ns| ns.secret_key_bytes);
            let global_session_setup_in_progress = ctx
                .solana_state
                .as_ref()
                .map(|s| s.global_session_setup_in_progress)
                .unwrap_or(false);
            let global_session_unavailable_reason = ctx
                .solana_state
                .as_ref()
                .and_then(|s| s.global_session_unavailable_reason.as_deref());
            match lobby.mode {
                LobbyMode::Create => render_create_tab(
                    ui,
                    &mut lobby,
                    &mut ctx.compliance,
                    node_id_b58.as_deref(),
                    usd_per_sol,
                    wager_prices,
                    global_session_setup_in_progress,
                    global_session_unavailable_reason,
                    ctx.solana_session.as_deref(),
                ),
                LobbyMode::Join => render_join_tab(
                    ui,
                    &mut lobby,
                    node_id_b58.as_deref(),
                    secret_key_bytes,
                    usd_per_sol,
                    global_session_setup_in_progress,
                    global_session_unavailable_reason,
                    ctx.solana_session.as_deref(),
                ),
                LobbyMode::Browse => render_solana_browse_tab(
                    ui,
                    &mut lobby,
                    ctx.p2p_vps_state.as_deref_mut(),
                    usd_per_sol,
                ),
                LobbyMode::Tournament => {
                    render_solana_tournament_tab(ui, &mut lobby, &mut ctx.spectate_events)
                }
            }
        }

        Layout::item_space(ui);

        // Auto-transition: Success + Create mode -> WaitingForOpponent + start poll.
        if let LobbyStatus::Success(game_id) = lobby.status {
            if lobby.mode == LobbyMode::Create && lobby.opponent_poll_rx.is_none() {
                let (tx, rx) = tokio::sync::oneshot::channel();
                spawn_poll_opponent_joined(lobby.cached_rpc_url.clone(), game_id, tx);
                lobby.opponent_poll_rx = Some(rx);
                lobby.status = LobbyStatus::WaitingForOpponent { game_id };
            } else if lobby.mode == LobbyMode::Join {
                // A confirmed join means this player is ready. Wait for the host GAME_START
                // before entering the match.
                let (tx, rx) = tokio::sync::oneshot::channel();
                spawn_poll_game_start(game_id, tx);
                lobby.game_start_poll_rx = Some(rx);
                lobby.status = LobbyStatus::WaitingForHostStart { game_id };
            }
        } else if let LobbyStatus::EnterGame { game_id } = lobby.status {
            // Host's GAME_START signal arrived — safe to actually enter now.
            let wager_lamports = lobby.wager_lamports();
            start_solana_braid_game(
                &mut ctx.online_session,
                &ctx.network_config,
                ctx.network_state.as_deref(),
                ctx.p2p_state.as_deref_mut(),
                game_id,
                false,
                wager_lamports,
            );
            ctx.ai_config.mode = AiMode::Multiplayer;
            *ctx.core_mode = GameMode::OnlineMultiplayer;
            if let Some(ref mut sync) = ctx.solana_sync {
                sync.game_id = Some(game_id);
                sync.wager_amount = wager_lamports;
                sync.requires_delegation = wager_lamports > 0;
            }
            if let Some(ref mut comp) = ctx.competitive {
                comp.game_id = Some(game_id);
                comp.wager_lamports = wager_lamports;
                comp.active = true;
            }
            ctx.game_started_events
                .write(crate::game::events::GameStartedEvent { game_id });
            ctx.next_state.set(crate::core::GameState::InGame);
            ctx.menu_state.set(crate::core::MenuState::Main);
            // Prevent re-firing on the next frame while the state
            // transition above is still taking effect.
            lobby.status = LobbyStatus::Idle;
        }

        // Post-action status UI (uses ctx for firing events).
        let status_snap = lobby.status.clone();
        let wager_lamports = lobby.wager_lamports();

        match status_snap {
            LobbyStatus::Idle => {}

            LobbyStatus::Pending => {
                ui.spinner();
                ui.label(
                    egui::RichText::new("Submitting transaction...")
                        .color(egui::Color32::from_rgb(200, 200, 50)),
                );
            }

            LobbyStatus::WaitingForOpponent { game_id } => {
                // Refresh announcements every 25s, below the relay's 90s stale-lobby TTL.
                let should_heartbeat = lobby
                    .last_lobby_heartbeat
                    .map(|t| t.elapsed().as_secs() >= 25)
                    .unwrap_or(false); // announce just happened, first heartbeat at 25s
                if should_heartbeat {
                    if let Some(node_id) = lobby.cached_node_id.clone() {
                        lobby.last_lobby_heartbeat = Some(std::time::Instant::now());
                        crate::core::net_task::spawn_detached("screens", move || {
                            if let Err(e) = crate::multiplayer::vps_client::p2p_heartbeat(
                                game_id.to_string(),
                                &node_id,
                            ) {
                                warn!("[SOLANA_LOBBY] Heartbeat failed for game {}: {}", game_id, e);
                            }
                        });
                    }
                }

                ui.spinner();
                ui.label(
                    egui::RichText::new("Waiting for opponent to join...")
                        .color(egui::Color32::from_rgb(255, 200, 80)),
                );
                Layout::small_space(ui);

                // Game ID with copy button
                if game_id > 0 {
                    // Keep the on-chain game_id as a raw u64 PDA seed; formatting is display-only.
                    let base_minutes = lobby.time_control_base / 60;
                    let (_, category) = time_control_category(base_minutes);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "Game ID: {} · {} {}+{}",
                                game_id, category, base_minutes, lobby.time_control_inc
                            ))
                            .strong(),
                        );
                        if ui
                            .small_button("Copy")
                            .on_hover_text("Copy game ID to clipboard")
                            .clicked()
                        {
                            ui.output_mut(|o| {
                                o.commands
                                    .push(egui::OutputCommand::CopyText(game_id.to_string()))
                            });
                        }
                    });
                }

                if let Some(ref warning) = lobby.announce_warning {
                    ui.label(
                        egui::RichText::new(format!("⚠ {}", warning))
                            .color(egui::Color32::from_rgb(230, 180, 60))
                            .size(crate::ui::responsive::small(11.0)),
                    );
                }

                // Pot preview
                let wager = lobby.wager_sol;
                if wager > 0.0 {
                    let pot_line = match usd_per_sol.filter(|r| *r > 0.0) {
                        Some(rate) => format!(
                            "Your escrow: ${:.2}  |  Total pot: ${:.2}",
                            wager as f64 * rate,
                            wager as f64 * 2.0 * rate
                        ),
                        None => format!(
                            "Your escrow: {:.4} SOL  |  Total pot: {:.4} SOL",
                            wager,
                            wager * 2.0
                        ),
                    };
                    ui.label(
                        egui::RichText::new(pot_line)
                            .color(egui::Color32::GOLD)
                            .size(12.0),
                    );
                }

                Layout::small_space(ui);
                ui.label(
                    egui::RichText::new(
                        "Share your Game ID with a friend or wait for someone from the lobby list.",
                    )
                    .size(12.0)
                    .color(egui::Color32::LIGHT_GRAY),
                );

                Layout::small_space(ui);
                if ui.small_button("Cancel").clicked() {
                    begin_solana_lobby_cancel(ctx, &mut lobby, game_id);
                }
            }

            LobbyStatus::OpponentJoined { game_id } => {
                // Until profile lookup completes, identify the opponent as Solana rather
                // than displaying an unverified name.
                ui.label(
                    egui::RichText::new("Opponent joined (Solana)!")
                        .color(egui::Color32::from_rgb(100, 255, 100))
                        .strong(),
                );
                if let Some(opponent) = lobby.joined_opponent {
                    let opponent =
                        crate::multiplayer::network::vps::wallet_label(&opponent.to_string());
                    ui.label(egui::RichText::new(format!("Opponent: {opponent}")).size(12.0));
                }
                Layout::small_space(ui);
                ui.label(
                    egui::RichText::new("Click 'Host Game' to start the match.")
                        .size(12.0)
                        .color(egui::Color32::LIGHT_GRAY),
                );
                Layout::small_space(ui);
                if ui.button("Host Game").clicked() {
                    // Persist InProgress on the relay so joiners can poll it without missing a one-shot message.
                    if let Some(our_node_id) = lobby.cached_node_id.clone() {
                        let gid = game_id.to_string();
                        crate::core::net_task::spawn_detached("screens", move || {
                            let mut delivered = false;
                            for attempt in 1..=5u32 {
                                match crate::multiplayer::vps_client::p2p_accept_join(
                                    gid.clone(),
                                    &our_node_id,
                                ) {
                                    Ok(()) => {
                                        info!(
                                            "[SOLANA_LOBBY] Marked game {} in-progress (attempt {})",
                                            gid, attempt
                                        );
                                        delivered = true;
                                        break;
                                    }
                                    Err(e) => {
                                        warn!(
                                            "[SOLANA_LOBBY] p2p_accept_join failed (attempt {}/5) for {}: {}",
                                            attempt, gid, e
                                        );
                                        std::thread::sleep(std::time::Duration::from_millis(
                                            500 * attempt as u64,
                                        ));
                                    }
                                }
                            }
                            if !delivered {
                                error!(
                                    "[SOLANA_LOBBY] Could not mark {} in-progress after 5 attempts — joiner is likely stuck waiting",
                                    gid
                                );
                            }
                        });
                    } else {
                        warn!("[SOLANA_LOBBY] No node id available — can't mark game in-progress for joiner");
                    }

                    start_solana_braid_game(
                        &mut ctx.online_session,
                        &ctx.network_config,
                        ctx.network_state.as_deref(),
                        ctx.p2p_state.as_deref_mut(),
                        game_id,
                        true,
                        wager_lamports,
                    );
                    ctx.ai_config.mode = AiMode::Multiplayer;
                    *ctx.core_mode = GameMode::OnlineMultiplayer;
                    if let Some(ref mut sync) = ctx.solana_sync {
                        sync.game_id = Some(game_id);
                        sync.wager_amount = wager_lamports;
                        sync.requires_delegation = wager_lamports > 0;
                    }
                    if let Some(ref mut comp) = ctx.competitive {
                        comp.game_id = Some(game_id);
                        comp.wager_lamports = wager_lamports;
                        comp.active = true;
                    }
                    ctx.game_started_events
                        .write(crate::game::events::GameStartedEvent { game_id });
                    ctx.next_state.set(crate::core::GameState::InGame);
                    ctx.menu_state.set(crate::core::MenuState::Main);
                }
            }

            LobbyStatus::WaitingForHostStart { game_id } => {
                ui.spinner();
                ui.label(
                    egui::RichText::new("Joined! Waiting for the host to start the match...")
                        .color(egui::Color32::from_rgb(200, 200, 50)),
                );
                Layout::small_space(ui);
                ui.label(
                    egui::RichText::new("The host will begin the game when ready.")
                        .size(12.0)
                        .color(egui::Color32::LIGHT_GRAY),
                );
                Layout::small_space(ui);
                if ui.small_button("Leave").clicked() {
                    begin_solana_lobby_cancel(ctx, &mut lobby, game_id);
                }
            }

            LobbyStatus::Cancelling { .. } => {
                ui.spinner();
                ui.label("Cancelling game and removing it from the lobby...");
                ui.colored_label(egui::Color32::GOLD, "Please wait for the refund result.");
            }

            LobbyStatus::Cancelled {
                refunded,
                ref message,
                ..
            } => {
                let color = if refunded {
                    egui::Color32::from_rgb(100, 255, 100)
                } else {
                    egui::Color32::LIGHT_GRAY
                };
                ui.colored_label(color, if refunded { "Game cancelled and wager refunded." } else { "Game removed from lobby." });
                ui.label(message);
                if ui.button("Back to lobby").clicked() {
                    lobby.status = LobbyStatus::Idle;
                    ctx.menu_state.set(crate::core::MenuState::ModeSelect);
                }
            }

            LobbyStatus::CancelFailed { game_id, ref error } => {
                ui.colored_label(egui::Color32::RED, "Cancellation did not complete.");
                ui.label(error);
                ui.label("Your game may still hold escrow. Retry cancellation before leaving.");
                if ui.button("Retry cancellation").clicked() {
                    begin_solana_lobby_cancel(ctx, &mut lobby, game_id);
                }
            }

            LobbyStatus::Fetched { .. } => {}

            // Auto-transition resolves this state before rendering; retained for exhaustiveness.
            LobbyStatus::Success(_) => {}

            // Resolved (back to Idle) in the auto-transition above before this
            // match ever renders it — kept only so the match stays exhaustive.
            LobbyStatus::EnterGame { .. } => {}

            LobbyStatus::Error(msg) => {
                ui.colored_label(egui::Color32::RED, format!(" {}", msg));
                if ui.small_button("Try Again").clicked() {
                    lobby.status = LobbyStatus::Idle;
                }
            }
        }
        render_stake_recovery(ui, ctx, &mut lobby);
    });

    ctx.solana_lobby = Some(lobby);
}

/// Keep recovery below the primary lobby flow, with one compact row per game.
#[cfg(feature = "solana")]
pub(super) fn render_stake_recovery(
    ui: &mut egui::Ui,
    ctx: &mut MainMenuUIContext,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
) {
    use crate::multiplayer::solana::wager_recovery::RecoveryAction;

    let busy = lobby.recovery_action_rx.is_some()
        || matches!(
            lobby.status,
            LobbyStatus::Pending
                | LobbyStatus::Cancelling { .. }
                | LobbyStatus::WaitingForOpponent { .. }
                | LobbyStatus::OpponentJoined { .. }
                | LobbyStatus::WaitingForHostStart { .. }
        );
    if lobby.recovery_rx.is_some() && lobby.recovery_scan.is_none() {
        ui.label(
            egui::RichText::new("Checking the chain for stakes you can recover...")
                .size(12.0)
                .color(egui::Color32::LIGHT_GRAY),
        );
        return;
    }
    let Some(scan) = lobby.recovery_scan.clone() else {
        return;
    };
    if scan.reclaimable.is_empty()
        && scan.in_play.is_empty()
        && scan.complete
        && lobby.recovery_message.is_none()
    {
        return;
    }

    ui.separator();
    let mut reclaim: Option<(u64, u64)> = None;
    let mut settle = None;
    let mut resume_game = None;
    let count = scan.reclaimable.len() + scan.in_play.len();
    egui::CollapsingHeader::new(format!("Unfinished games ({count})"))
        .id_salt("stake_recovery")
        .show(ui, |ui| {
            ui.small("Stakes stay in escrow until a refund or settlement is confirmed.");
            egui::ScrollArea::vertical()
                .max_height(230.0)
                .show(ui, |ui| {
                    for wager in scan.reclaimable.iter().chain(&scan.in_play) {
                        ui.push_id(wager.game_id, |ui| {
                            let id = wager.game_id.to_string();
                            let short = &id[id.len().saturating_sub(8)..];
                            let sol = wager.wager_lamports as f64 / 1_000_000_000.0;
                            let (state, action) = match wager.action {
                                RecoveryAction::CancelUnjoined => ("No opponent joined", "Reclaim"),
                                RecoveryAction::CancelBeforeFirstMove => {
                                    ("No moves played", "Reclaim")
                                }
                                RecoveryAction::CancelAbandoned
                                    if wager.cancellable_in_secs.is_some() =>
                                {
                                    ("Game still active", "Still active")
                                }
                                RecoveryAction::CancelAbandoned => ("Abandoned game", "Reclaim"),
                                RecoveryAction::CompleteCancellation => {
                                    ("Refund pending", "Reclaim")
                                }
                                RecoveryAction::CompleteSettlement => ("Payout pending", "Settle"),
                                RecoveryAction::UndelegationRequired => {
                                    ("Live game or settlement pending", "Check / settle")
                                }
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!("#{short}")).on_hover_text(&id);
                                ui.label(format!("Your stake: {sol:.5} SOL"));
                                if (wager.action == RecoveryAction::UndelegationRequired
                                    || wager.cancellable_in_secs.is_some())
                                    && ui
                                        .add_enabled(!busy, egui::Button::new("Resume").small())
                                        .clicked()
                                {
                                    resume_game = Some(wager.game_id);
                                }
                                if ui
                                    .add_enabled(
                                        !busy && wager.cancellable_in_secs.is_none(),
                                        egui::Button::new(action).small(),
                                    )
                                    .clicked()
                                {
                                    if matches!(
                                        wager.action,
                                        RecoveryAction::UndelegationRequired
                                            | RecoveryAction::CompleteSettlement
                                    ) {
                                        settle = Some(wager.game_id);
                                    } else {
                                        reclaim = Some((wager.game_id, wager.wager_lamports));
                                    }
                                }
                            });
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(wager.updated_at);
                            let hours = now.saturating_sub(wager.updated_at).max(0) / 3600;
                            let age = if hours >= 24 {
                                format!("{}d ago", hours / 24)
                            } else {
                                format!("{hours}h ago")
                            };
                            let activity = if wager.action == RecoveryAction::UndelegationRequired {
                                "Last commit"
                            } else {
                                "Last activity"
                            };
                            ui.small(format!("{state} · {activity}: {age}"));
                            ui.separator();
                        });
                    }
                });
            if !scan.complete {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 200, 100),
                    "Chain check incomplete. Some games may be missing.",
                );
            }
            if ui
                .add_enabled(
                    lobby.recovery_rx.is_none(),
                    egui::Button::new("Refresh").small(),
                )
                .clicked()
            {
                lobby.rescan_recovery();
            }
        });
    if lobby.recovery_action_rx.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.small("Checking the live game and requesting settlement…");
        });
    }
    if let Some(result) = &lobby.recovery_message {
        match result {
            Ok(message) => {
                ui.small(message);
            }
            Err(message) => {
                ui.colored_label(egui::Color32::from_rgb(255, 160, 120), message);
            }
        }
    }

    if let Some((game_id, wager_lamports)) = reclaim {
        begin_solana_lobby_cancel_for(ctx, lobby, game_id, wager_lamports);
    }
    if let Some(game_id) = settle {
        let (tx, rx) = tokio::sync::oneshot::channel();
        crate::core::net_task::spawn_detached("recover_game", move || {
            let _ = tx.send(crate::multiplayer::network::vps::game::recover_game(
                game_id,
            ));
        });
        lobby.recovery_message = None;
        lobby.recovery_action_rx = Some(rx);
    }
    if let Some(game_id) = resume_game {
        if let (Some(resume), Some(wallet)) = (
            ctx.resume.as_mut(),
            ctx.solana_state
                .as_ref()
                .and_then(|state| state.wallet_pubkey),
        ) {
            // Resume verifies the live chain and replays history before entering.
            lobby.rejoin_game_id = Some(game_id);
            resume.request(game_id, wallet, lobby.cached_rpc_url.clone());
        }
    }
}

#[cfg(feature = "solana")]
pub(super) fn begin_solana_lobby_cancel(
    ctx: &mut MainMenuUIContext,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
    game_id: u64,
) {
    let wager_lamports = lobby.wager_lamports();
    begin_solana_lobby_cancel_for(ctx, lobby, game_id, wager_lamports);
}

#[cfg(feature = "solana")]
pub(super) fn begin_solana_lobby_cancel_for(
    ctx: &mut MainMenuUIContext,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
    game_id: u64,
    wager_lamports: u64,
) {
    if matches!(lobby.status, LobbyStatus::Cancelling { .. }) {
        return;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    spawn_cancel_lobby(
        lobby.cached_rpc_url.clone(),
        crate::solana::instructions::PROGRAM_ID
            .parse()
            .unwrap_or_default(),
        ctx.solana_state
            .as_ref()
            .and_then(|state| state.wallet_pubkey),
        game_id,
        wager_lamports,
        lobby.cached_node_id.clone(),
        tx,
    );
    lobby.cancel_rx = Some(rx);
    lobby.opponent_poll_rx = None;
    lobby.game_start_poll_rx = None;
    lobby.money_flow =
        crate::multiplayer::solana::money_flow::MoneyFlowState::signing("cancel_game");
    crate::multiplayer::network::vps::emit_client_event(
        crate::multiplayer::network::vps::ClientEvent::new("money_action_started")
            .game_id(game_id)
            .action("cancel_game")
            .status("signing"),
    );
    lobby.status = LobbyStatus::Cancelling { game_id };
}

#[cfg(feature = "solana")]
pub(super) fn render_session_health_hint(
    ui: &mut egui::Ui,
    wallet_connected: bool,
    has_global_session: bool,
    global_session_setup_in_progress: bool,
    global_session_unavailable_reason: Option<&str>,
    imported_session: Option<&crate::solana::session::SessionState>,
) {
    if let Some(session) = imported_session {
        match session.health {
            crate::solana::session::SessionHealth::Expired
            | crate::solana::session::SessionHealth::Invalid
            | crate::solana::session::SessionHealth::LoadFailed => {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 200, 50),
                    session
                        .recovery_message
                        .as_deref()
                        .unwrap_or("Reconnect your wallet from the launcher/web app."),
                );
                return;
            }
            crate::solana::session::SessionHealth::Connected => {
                ui.colored_label(
                    egui::Color32::from_rgb(80, 220, 120),
                    "Imported Solana session active",
                );
                return;
            }
            crate::solana::session::SessionHealth::Standalone => {}
        }
    }

    if !wallet_connected {
        ui.colored_label(
            egui::Color32::from_rgb(160, 130, 80),
            "Connect wallet to create or join on-chain games.",
        );
    } else if has_global_session {
        ui.colored_label(
            egui::Color32::from_rgb(80, 220, 120),
            "Quick-sign session active.",
        );
    } else if global_session_setup_in_progress {
        ui.colored_label(
            egui::Color32::from_rgb(200, 180, 120),
            "Verifying quick-sign session support...",
        );
    } else if let Some(reason) = global_session_unavailable_reason {
        ui.colored_label(
            egui::Color32::from_rgb(160, 160, 160),
            format!("Per-game signing fallback: {reason}"),
        );
    }
}

#[cfg(feature = "solana")]
pub(super) fn start_solana_braid_game(
    online_session: &mut crate::multiplayer::network::online_game_session::OnlineGameSession,
    network_config: &crate::multiplayer::types::NetworkConfig,
    network_state: Option<&crate::multiplayer::types::OnlineNetworkState>,
    p2p_state: Option<&mut crate::multiplayer::network::p2p::P2PConnectionState>,
    game_id: u64,
    is_host: bool,
    wager_lamports: u64,
) {
    if let Some(network_state) = network_state {
        crate::multiplayer::network::online_game_session::start_session(
            online_session,
            network_config.vps_base_url.clone(),
            game_id.to_string(),
            wager_lamports as f64 / 1_000_000_000.0,
            network_state,
        );
    }

    if let Some(p2p) = p2p_state {
        p2p.is_host = is_host;
        p2p.player_color = Some(if is_host {
            crate::rendering::pieces::PieceColor::White
        } else {
            crate::rendering::pieces::PieceColor::Black
        });
        p2p.status = P2PConnectionStatus::InGame;
    }
}

#[cfg(feature = "solana")]
pub(super) fn wallet_pubkey_from_cached(
    bytes: &Option<Vec<u8>>,
) -> Option<solana_sdk::pubkey::Pubkey> {
    let arr: [u8; 32] = bytes.as_deref()?.try_into().ok()?;
    Some(solana_sdk::pubkey::Pubkey::from(arr))
}

fn close_solana_lobby(
    ctx: &mut MainMenuUIContext,
    lobby: &mut crate::multiplayer::solana::lobby::SolanaLobbyState,
) {
    let active_game = match lobby.status {
        LobbyStatus::WaitingForOpponent { game_id }
        | LobbyStatus::OpponentJoined { game_id }
        | LobbyStatus::WaitingForHostStart { game_id }
        | LobbyStatus::CancelFailed { game_id, .. } => Some(game_id),
        _ => None,
    };
    if let Some(game_id) = active_game {
        begin_solana_lobby_cancel(ctx, lobby, game_id);
    } else if !matches!(
        lobby.status,
        LobbyStatus::Pending | LobbyStatus::Cancelling { .. }
    ) {
        lobby.status = LobbyStatus::Idle;
        super::super::dialogs::close_to_main(ctx);
    }
}

pub(in super::super) fn dismiss_solana_lobby(ctx: &mut MainMenuUIContext) {
    if let Some(mut lobby) = ctx.solana_lobby.take() {
        close_solana_lobby(ctx, &mut lobby);
        ctx.solana_lobby = Some(lobby);
    }
}
