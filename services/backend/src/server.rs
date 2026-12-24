use crate::infrastructure::{initialize_pools, run_migrations, spawn_background_tasks};
use crate::signing::storage::tournament::TournamentStore;
use crate::signing::{AppState, SigningConfig};
use std::sync::Arc;
use tracing::info;
use tracing_subscriber::EnvFilter;
use xfchess_braid_server::resource::protocol::BraidUpdate;

/// How long open requests, and then the background workers, get to finish. Twice this
/// stays under the 45 s after which systemd kills the process.
const STOP_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

const PID_FILE: &str = ".backend.pid";

fn write_pid_file() {
    let pid = std::process::id();
    if let Err(e) = std::fs::write(PID_FILE, pid.to_string()) {
        tracing::warn!("[signing-server] Could not write PID file: {}", e);
    }
}

fn remove_pid_file() {
    let _ = std::fs::remove_file(PID_FILE);
}

#[tokio::main]
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Install a rustls crypto provider before any TLS connection: dependencies
    // enable both backends, so automatic selection is ambiguous.
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| anyhow::anyhow!("failed to install TLS crypto provider"))?;

    dotenv::dotenv().ok();
    let json_logs = std::env::var("LOG_FORMAT").is_ok_and(|v| v.eq_ignore_ascii_case("json"));
    if json_logs {
        tracing_subscriber::fmt()
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_env_filter(EnvFilter::from_default_env())
            .with_writer(crate::telemetry::logging::RedactingStdout)
            .try_init()
            .map_err(|error| anyhow::anyhow!("Logging initialization failed: {error}"))?;
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::from_default_env())
            .with_writer(crate::telemetry::logging::RedactingStdout)
            .try_init()
            .map_err(|error| anyhow::anyhow!("Logging initialization failed: {error}"))?;
    }

    let config = SigningConfig::from_env().map_err(anyhow::Error::msg)?;

    // ── Fail fast on bad/placeholder config (hard error under APP_ENV=production) ──
    if let Err(problems) = config.validate() {
        eprintln!("[signing-server] FATAL: invalid production configuration:\n{problems}");
        std::process::exit(1);
    }
    if let Err(problem) = crate::tasks::anticheat_worker::require_detector(
        config.is_production(),
        xfchess_detector::PRESENT,
    ) {
        eprintln!("[signing-server] FATAL: {problem}");
        std::process::exit(1);
    }

    let port = config.port;

    // ── Write PID so the launcher can kill exactly this process on restart ──
    let manage_pid_file = !config.is_production();
    if manage_pid_file {
        write_pid_file();
    }

    // Use configured DB paths; hardened production writes only to its data directory.
    let session_db = std::env::var("SESSION_DB_URL")
        .unwrap_or_else(|_| "sqlite://data/db/sessions.db?mode=rwc".into());
    let vault_db = std::env::var("VAULT_DB_URL")
        .unwrap_or_else(|_| "sqlite://data/db/vault.db?mode=rwc".into());
    let pools = initialize_pools(&session_db, &vault_db).await?;
    info!("[signing-server] Database pools initialized");

    run_migrations(&pools).await?;
    info!("[signing-server] Database migrations completed");

    let tournament_store = TournamentStore::new(pools.session_pool.clone()).await?;
    info!("[signing-server] Tournament store initialized");

    let mut state = AppState::new(
        config.clone(),
        pools.session_pool.clone(),
        pools.vault_pool.clone(),
        Arc::new(tournament_store.clone()),
    )?;
    state.money_actions.init().await?;
    info!("[signing-server] Money action store initialized");

    // Restore lobby rooms / JOIN_ACK mailboxes that were live when the
    // previous process stopped; expired rooms are dropped.
    match state.p2p_relay_store.hydrate(&state.p2p_relay).await {
        Ok(n) => info!("[signing-server] Restored {n} P2P relay room(s)"),
        Err(e) => tracing::warn!("[signing-server] P2P relay hydrate failed: {e}"),
    }

    let orchestrator_tx = crate::signing::orchestrator::spawn_orchestrator(
        tournament_store.clone(),
        state.swiss_service.clone(),
        Some(crate::signing::orchestrator::ChainConfig {
            program_id: config.program_id.clone(),
            rpc_url: config.solana_rpc_url.clone(),
            authority: state.vps_authority.clone(),
        }),
        &state.shutdown,
    );
    state.orchestrator_tx = Some(orchestrator_tx);

    // Publish each fact once to the hub; fan out the same versioned update
    // over HTTP 209 and gossip.
    {
        let gossip = state.tournament_gossip.clone();
        state
            .braid_hub
            .set_gossip_sink(Arc::new(move |path: &str, update: &BraidUpdate| {
                let Some(tournament_id) =
                    braid_chess::TournamentResource::parse(path).map(|r| r.tournament_id())
                else {
                    return;
                };
                // The sink is called synchronously from whatever task performed
                // the hub write, so the actual send has to move off it.
                let gossip = gossip.clone();
                let path = path.to_string();
                let update = update.clone();
                tokio::spawn(async move {
                    gossip.broadcast_update(tournament_id, &path, &update).await;
                });
            }));
        info!("[signing-server] Braid hub → tournament gossip fan-out wired");
    }

    // ── Spawn Braid-Iroh P2P node (ephemeral UDP port, no conflict with HTTP) ─
    info!("[signing-server] Spawning Braid-Iroh Node (ephemeral port)");
    let _braid_state =
        braid_iroh::spawn_node("xfchess-vps", None, None, braid_iroh::DiscoveryConfig::Real)
            .await
            .map_err(|e| anyhow::anyhow!("failed to spawn braid-iroh node: {}", e))?;

    let (tournament_trigger, ac_queue) = spawn_background_tasks(state.clone(), config)?;
    state.tournament_trigger = Some(tournament_trigger);
    state.anticheat_queue = Some(ac_queue);
    info!("[signing-server] Background tasks spawned");

    let app = crate::infrastructure::build_app_router(state.clone());
    info!("[signing-server] Application router built");

    // Populate anticheat_queue before cloning state for workers; the snapshot
    // is fixed at construction and reingestion skips a missing queue.
    let settlement_state = Arc::new(state.clone());
    crate::tasks::settlement_worker::spawn_settlement_worker(settlement_state.clone());
    crate::tasks::er_watch::spawn_er_watch(settlement_state.clone());
    crate::tasks::tournament_forfeit::spawn_tournament_forfeit_watcher(settlement_state.clone());
    crate::tasks::tournament_games::spawn_tournament_game_provisioner(settlement_state.clone());
    crate::tasks::session_reclaim::spawn_session_reclaim(settlement_state.clone());
    crate::signing::linkage::spawn_funder_lookups(
        settlement_state.store.pool(),
        settlement_state.config.solana_rpc_url.clone(),
    );
    crate::signing::anticheat_enqueue::spawn_reingest_sweep(settlement_state);
    // Sweep expired nonces and idle ER locks to bound memory from unauthenticated requests.
    AppState::spawn_state_sweeps(state.clone());
    // Pin the uptime clock to process start so `/stats` reports real uptime
    // rather than the elapsed time since whichever request first touched it.
    crate::signing::routes::main::init_uptime_clock();
    info!("[signing-server] Settlement worker + anti-cheat re-ingest sweep + ER watch + tournament auto-forfeit watcher + session key reclaim + state sweeps spawned");

    let bind_address = std::env::var("SIGNING_BIND_ADDRESS")
        .unwrap_or_else(|_| "0.0.0.0".into())
        .parse::<std::net::IpAddr>()?;
    let listener = tokio::net::TcpListener::bind(std::net::SocketAddr::new(bind_address, port))
        .await
        .map_err(|e| anyhow::anyhow!("Failed to bind TCP listener on port {}: {}", port, e))?;
    info!(
        "[signing-server] Listening for HTTP traffic on port {}",
        port
    );

    // Use the socket peer address for RPC rate limiting; caller-supplied headers
    // cannot establish client identity.
    let shutdown = state.shutdown.clone();
    let signal = {
        let shutdown = shutdown.clone();
        async move {
            shutdown_signal().await;
            shutdown.begin();
        }
    };
    let serve = axum::serve(
        listener,
        app.with_state(state.clone())
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(signal);
    let requests_overdue = async {
        shutdown.wait_for_request().await;
        tokio::time::sleep(STOP_LIMIT).await;
    };
    tokio::select! {
        served = serve => served.map_err(|e| anyhow::anyhow!("HTTP server error: {}", e))?,
        () = requests_overdue => {
            tracing::warn!("[signing-server] Some requests did not finish in time");
        }
    }
    if shutdown.finish(STOP_LIMIT).await {
        info!("[signing-server] Graceful shutdown complete");
    } else {
        tracing::warn!("[signing-server] A background worker did not finish in time");
    }
    if manage_pid_file {
        remove_pid_file();
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(e) => tracing::warn!("[signing-server] failed to install SIGTERM handler: {}", e),
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => info!("[signing-server] SIGINT received — shutting down"),
        _ = terminate => info!("[signing-server] SIGTERM received — shutting down"),
    }
}
