pub mod assets;
pub mod core;
pub mod engine;
pub mod game;
pub mod input;
pub mod motion;
pub mod multiplayer;
pub mod platform;
pub mod presentation;
pub mod puzzle;
pub mod rendering;
#[cfg(feature = "solana")]
pub mod solana;
pub mod states;
pub mod ui;
pub mod xf_animate;

use bevy::asset::AssetMetaCheck;
use bevy::audio::{AudioPlugin, Volume};
use bevy::log::{BoxedLayer, LogPlugin};
use bevy::prelude::*;
use bevy_egui::EguiPlugin;
use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn file_log_layer(_app: &mut App) -> Option<BoxedLayer> {
    let dir = crate::multiplayer::network::identity::log_dir();
    let file_appender = tracing_appender::rolling::daily(&dir, "game.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    Box::leak(Box::new(guard));
    use tracing_subscriber::Layer;
    // Bevy's LogPlugin already writes to the Android log (logcat); a second Android
    // layer here printed every line twice.
    Some(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(non_blocking)
            .boxed(),
    )
}

pub use core::egui_camera::PersistentEguiCamera;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
pub enum PlayerColor {
    White,
    Black,
}

#[derive(Parser, Resource, Debug, Clone)]
#[command(name = "xfchess")]
#[command(about = "XFChess - Decentralized Chess with Ephemeral Rollups")]
#[command(version = "0.1.0")]
pub struct GameConfig {
    #[arg(long)]
    pub game_id: Option<u64>,

    #[arg(long, value_enum)]
    pub player_color: Option<PlayerColor>,

    #[arg(
        long,
        default_value = "https://api.devnet.solana.com",
        env = "XFCHESS_RPC_URL"
    )]
    pub rpc_url: String,

    #[arg(long, env = "XFCHESS_SESSION_KEY")]
    pub session_key: Option<String>,

    #[arg(long, env = "XFCHESS_SESSION_PUBKEY")]
    pub session_pubkey: Option<String>,

    #[arg(long, default_value = "5001", env = "XFCHESS_P2P_PORT")]
    pub p2p_port: u16,

    #[arg(long, env = "XFCHESS_BOOTSTRAP_NODE")]
    pub bootstrap_node: Option<String>,

    #[arg(long, env = "XFCHESS_GAME_PDA")]
    pub game_pda: Option<String>,

    /// Per player, in USDC units.
    #[arg(long, env = "XFCHESS_WAGER_UNITS")]
    pub wager_units: Option<u64>,

    #[arg(long)]
    pub debug: bool,

    #[arg(long, default_value = "rollup_debug.log")]
    pub log_file: String,

    #[arg(long, env = "XFCHESS_AI_DIFFICULTY")]
    pub ai_difficulty: Option<u8>,

    #[arg(long, env = "XFCHESS_AI_SIDE")]
    pub ai_side: Option<PlayerColor>,

    #[arg(long)]
    pub session_config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Commands {
    Tournament {
        #[command(subcommand)]
        action: TournamentCommand,
    },
    Debug {
        #[arg(long)]
        game_id: u64,
    },
}

#[derive(Subcommand, Debug, Clone)]
pub enum TournamentCommand {
    Create {
        #[arg(long, default_value = "XFChess Cup")]
        name: String,
        #[arg(long, default_value = "5")]
        entry_fee: f64,
    },
    List,
    Start {
        #[arg(long)]
        id: u64,
    },
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            game_id: None,
            player_color: None,
            rpc_url: "https://api.devnet.solana.com".to_string(),
            session_key: None,
            session_pubkey: None,
            p2p_port: 5001,
            bootstrap_node: None,
            game_pda: None,
            wager_units: None,
            debug: false,
            log_file: "rollup_debug.log".to_string(),
            ai_difficulty: None,
            ai_side: None,
            session_config: None,
            command: None,
        }
    }
}

impl GameConfig {
    pub fn load_session_config(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(ref path) = self.session_config {
            info!("Loading session config from: {}", path.display());
            let contents = std::fs::read_to_string(path)?;
            let session: SessionConfigFile = serde_json::from_str(&contents)?;

            self.game_id = Some(session.game_id.parse()?);
            self.player_color = Some(match session.player_color.to_lowercase().as_str() {
                "white" => PlayerColor::White,
                "black" => PlayerColor::Black,
                _ => PlayerColor::White,
            });
            self.session_key = Some(session.session_key);
            self.session_pubkey = Some(session.session_pubkey);
            self.rpc_url = session.rpc_url;
            self.game_pda = Some(session.game_pda);
            self.wager_units = Some(session.wager_units);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct SessionConfigFile {
    pub game_id: String,
    pub player_color: String,
    pub session_key: String,
    pub session_pubkey: String,
    pub rpc_url: String,
    pub game_pda: String,
    pub wager_units: u64,
}

pub fn build_app(game_config: GameConfig) -> Result<App, std::io::Error> {
    let mut app = prepare_app(game_config)?;
    app.add_plugins(
        DefaultPlugins
            .set(AssetPlugin {
                meta_check: AssetMetaCheck::Never,
                #[cfg(not(target_arch = "wasm32"))]
                file_path: asset_folder(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: core::WindowConfig::default().title,
                    fit_canvas_to_parent: true,
                    prevent_default_event_handling: false,
                    position: WindowPosition::Centered(MonitorSelection::Current),
                    // Below this the panels and the board no longer fit together on a
                    // desktop window. A phone screen is fixed and smaller, so Android
                    // relies on the responsive UI scale instead.
                    #[cfg(not(target_os = "android"))]
                    resize_constraints: bevy::window::WindowResizeConstraints {
                        min_width: 960.0,
                        min_height: 600.0,
                        ..default()
                    },
                    ..default()
                }),
                ..default()
            })
            .set(AudioPlugin {
                global_volume: GlobalVolume {
                    volume: Volume::Linear(0.3),
                },
                ..default()
            })
            .set(LogPlugin {
                filter: if cfg!(debug_assertions) {
                    "info,wgpu_core=warn,wgpu_hal=warn,xfchess=info,bevy_gltf=error,bevy_image=error,iroh=warn,iroh_relay=warn,iroh_gossip=warn,netwatch=warn,portmapper=warn,braid_chess=warn,braid_http=warn".to_string()
                } else {
                    "error,xfchess=info,iroh=warn,iroh_relay=warn,iroh_gossip=warn,braid_chess=warn,braid_http=warn".to_string()
                },
                custom_layer: file_log_layer,
                ..default()
            }),
    )
    .add_plugins(EguiPlugin::default());
    add_game_plugins(&mut app);
    Ok(app)
}

/// The game's own plugins and systems, the same on every platform. Platform differences
/// belong inside the plugins: a platform switch here would leave the headless test below
/// checking a different setup from the one a phone runs.
fn add_game_plugins(app: &mut App) {
    app.add_plugins((
        core::CorePlugin,
        game::GamePlugin,
        rendering::RenderingPlugin,
        ui::UiPlugin,
        input::InputPlugin,
        presentation::PresentationPlugin,
        core::update_check::UpdateCheckPlugin,
    ));

    app.add_plugins((
        states::main_menu::MainMenuPlugin,
        states::game_over::GameOverPlugin,
        xf_animate::XfAnimatePlugin,
        puzzle::PuzzlePlugin,
    ))
    .add_plugins(multiplayer::MultiplayerPlugin);

    #[cfg(feature = "solana")]
    app.add_plugins(solana::SolanaPlugin);

    app.add_systems(Startup, set_window_icon);
}

#[cfg(not(target_arch = "wasm32"))]
fn asset_folder() -> String {
    let cwd_assets = std::path::PathBuf::from("assets");
    let exe_assets = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("assets")))
        .filter(|p| p.is_dir());
    if cwd_assets.is_dir() {
        "assets".to_string()
    } else if let Some(exe_assets) = exe_assets {
        exe_assets.to_string_lossy().into_owned()
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("apps")
            .join("xfchess-client")
            .join("assets")
            .to_string_lossy()
            .into_owned()
    }
}

/// Everything the app needs before Bevy's own plugins are added.
fn prepare_app(game_config: GameConfig) -> Result<App, std::io::Error> {
    let mut app = App::new();
    app.add_plugins(platform::PlatformPlugin);
    app.insert_resource(multiplayer::TokioRuntime(tokio::runtime::Runtime::new()?));

    core::diagnostics::error_handler::install_recovering_error_handler(&mut app);

    // Configure AI if requested
    if let Some(diff_val) = game_config.ai_difficulty {
        use crate::game::ai::resource::{AIDifficulty, AiMode, ChessAIResource};
        use crate::rendering::pieces::PieceColor;

        let difficulty = AIDifficulty::from_u8(diff_val);
        let ai_color = match game_config.ai_side.unwrap_or(PlayerColor::Black) {
            PlayerColor::White => PieceColor::White,
            PlayerColor::Black => PieceColor::Black,
        };

        info!(
            "[AI] Initializing VS Computer Match: {} (Side: {:?})",
            difficulty.description(),
            ai_color
        );

        app.insert_resource(ChessAIResource {
            mode: AiMode::VsAI { ai_color },
            difficulty,
        });
    }

    #[cfg(target_os = "android")]
    app.insert_resource(bevy::winit::WinitSettings::mobile());
    #[cfg(not(target_os = "android"))]
    app.insert_resource(bevy::winit::WinitSettings::game());

    app.insert_resource(game_config)
        .init_resource::<PersistentEguiCamera>()
        .insert_resource(bevy_egui::EguiGlobalSettings {
            auto_create_primary_context: false,
            ..default()
        })
        .add_systems(Startup, core::egui_camera::setup_persistent_egui_camera);

    Ok(app)
}

fn set_window_icon(
    windows: Option<NonSend<bevy::winit::WinitWindows>>,
    primary: Query<Entity, With<bevy::window::PrimaryWindow>>,
) {
    const ICON_PNG: &[u8] = include_bytes!("../../../apps/xfchess-client/assets/icon.png");
    // A phone shows the launcher icon from the APK; decoding this one would be wasted work.
    if cfg!(target_os = "android") {
        return;
    }
    let Some(windows) = windows else {
        return;
    };
    let Ok(entity) = primary.single() else {
        return;
    };
    let Some(window) = windows.get_window(entity) else {
        return;
    };
    let Ok(image) = image::load_from_memory(ICON_PNG) else {
        warn!("[window_icon] failed to decode embedded icon");
        return;
    };
    let rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    match winit::window::Icon::from_rgba(rgba.into_raw(), width, height) {
        Ok(icon) => window.set_window_icon(Some(icon)),
        Err(e) => warn!("[window_icon] invalid icon data: {e}"),
    }
}

#[cfg(test)]
mod headless_app_tests {
    use super::*;
    use bevy::ecs::error::{BevyError, ErrorContext, FallbackErrorHandler};
    use bevy::render::settings::{RenderCreation, WgpuSettings};
    use bevy::render::RenderPlugin;
    use std::sync::Mutex;

    static FAILED_SYSTEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn record_failure(error: BevyError, ctx: ErrorContext) {
        let error = error.to_string();
        let first = error.lines().next().unwrap_or_default();
        let line = format!("{} `{}`: {first}", ctx.kind(), ctx.name());
        match FAILED_SYSTEMS.lock() {
            Ok(mut failed) => failed.push(line),
            Err(poisoned) => poisoned.into_inner().push(line),
        }
    }

    #[derive(Resource, Default)]
    struct MenuProbeRuns(u32);

    /// Takes the same data as the main menu, so it is skipped exactly when the menu would be.
    fn menu_probe(
        _menu: crate::ui::system_params::MainMenuUIContext,
        mut runs: ResMut<MenuProbeRuns>,
    ) {
        runs.0 += 1;
    }

    /// The real app without a window or graphics card. Bevy skips a system whose data is
    /// missing and hands the error to the fallback handler, which in the game only logs it.
    /// That is how the menu stayed blank on Android: the update-check plugin was left out
    /// there, and every frame skipped the menu. Here any such skip fails the test.
    #[test]
    fn no_system_is_skipped_for_missing_data() {
        let mut app = match prepare_app(GameConfig::default()) {
            Ok(app) => app,
            Err(e) => panic!("could not prepare the app: {e}"),
        };
        app.add_plugins(
            DefaultPlugins
                .build()
                .disable::<bevy::winit::WinitPlugin>()
                .disable::<LogPlugin>()
                .set(AssetPlugin {
                    meta_check: AssetMetaCheck::Never,
                    file_path: asset_folder(),
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        backends: None,
                        ..default()
                    })),
                    ..default()
                }),
        )
        .add_plugins(EguiPlugin::default());
        add_game_plugins(&mut app);
        app.init_resource::<MenuProbeRuns>()
            .add_systems(Update, menu_probe)
            .insert_resource(FallbackErrorHandler(record_failure));

        app.finish();
        app.cleanup();
        for _ in 0..5 {
            app.update();
        }

        let failed = match FAILED_SYSTEMS.lock() {
            Ok(failed) => failed.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        assert!(
            failed.is_empty(),
            "systems failed or were skipped: {failed:#?}"
        );
        let menu_runs = app.world().resource::<MenuProbeRuns>().0;
        assert_eq!(
            menu_runs, 5,
            "the main menu's data was missing on some frames"
        );
    }
}
