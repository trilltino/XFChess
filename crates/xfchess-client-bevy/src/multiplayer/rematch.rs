//! Rematch of a free online game, from the end screen. The server arranges it, because the
//! players' direct link ends with the game: each side asks, this module checks every two
//! seconds, and once both have asked it enters the new game with the sides swapped.

use bevy::prelude::*;
use std::time::{Duration, Instant};

use crate::core::net_task::{Pending, Poll};
use crate::core::{GameMode, GameState};
use crate::multiplayer::network::online_game_session::{
    numeric_game_id, start_session, OnlineGameSession,
};
use crate::multiplayer::network::p2p::{
    bootstrap_known_peer, P2PConnectionState, P2PConnectionStatus,
};
use crate::multiplayer::network::vps::{rematch_request, RematchRequest, RematchStatus};
use crate::rendering::pieces::PieceColor;

const CHECK_EVERY: Duration = Duration::from_secs(2);

/// The game that just ended, if it can be played again.
#[derive(Debug, Clone)]
struct FinishedGame {
    game_id: String,
    opponent_name: Option<String>,
}

#[derive(Resource, Default)]
pub struct Rematch {
    game: Option<FinishedGame>,
    /// `None` until the server answered: there is no button for a game it does not know.
    status: Option<RematchStatus>,
    request: Option<Pending<Result<RematchStatus, String>>>,
    last_request: Option<Instant>,
    /// What the player pressed, until it is sent.
    pressed: Option<RematchRequest>,
}

impl Rematch {
    /// The button's text, hover text and whether it can be pressed. `None`: no button.
    pub fn button(&self) -> Option<(&'static str, &'static str, bool)> {
        const WAITING: (&str, &str, bool) = (
            "Waiting…",
            "Waiting for your opponent. Press to cancel.",
            true,
        );
        const ASK: (&str, &str, bool) = (
            "Rematch",
            "Play again with the sides swapped and the same clock.",
            true,
        );
        self.game.as_ref()?;
        let status = self.status.as_ref()?;
        if *status == RematchStatus::Unavailable {
            return None;
        }
        Some(match (self.pressed, status) {
            (_, RematchStatus::OpponentLeft) => {
                ("Opponent left", "Your opponent left this screen.", false)
            }
            (_, RematchStatus::Ready { .. }) => ("Starting…", "Starting the new game.", false),
            (Some(RematchRequest::Ask), _) => WAITING,
            (Some(_), _) => ASK,
            (None, RematchStatus::Waiting) => WAITING,
            (None, RematchStatus::Offered) => {
                ("Accept rematch", "Your opponent wants to play again.", true)
            }
            (None, RematchStatus::None | RematchStatus::Unavailable) => ASK,
        })
    }

    pub fn press(&mut self) {
        self.pressed = match self.status {
            Some(RematchStatus::None | RematchStatus::Offered) => Some(RematchRequest::Ask),
            Some(RematchStatus::Waiting) => Some(RematchRequest::Cancel),
            _ => None,
        };
    }

    /// Takes the server's answer. Returns the new game once there is one.
    fn check(&mut self) -> Option<(FinishedGame, NewGame)> {
        match self.request.as_ref()?.poll() {
            Poll::Running => return None,
            Poll::Ready(Ok(RematchStatus::Unavailable)) => {
                *self = Self::default();
                return None;
            }
            Poll::Ready(Ok(RematchStatus::Ready {
                new_game_id,
                you_are_host,
                opponent_node_id,
                base_time_seconds,
                increment_seconds,
            })) => {
                // Forgetting the old game also keeps the exit from telling the opponent we left.
                let game = self.game.take()?;
                *self = Self::default();
                return Some((
                    game,
                    NewGame {
                        game_id: new_game_id,
                        is_host: you_are_host,
                        opponent_node_id,
                        base_time_seconds,
                        increment_seconds,
                    },
                ));
            }
            Poll::Ready(Ok(status)) => self.status = Some(status),
            // The next check tries again.
            Poll::Ready(Err(e)) => warn!("[REMATCH] {e}"),
            Poll::Lost => {}
        }
        self.request = None;
        None
    }

    fn send_when_due(&mut self) {
        let Some(game) = &self.game else { return };
        if self.request.is_some()
            || matches!(self.status, Some(RematchStatus::OpponentLeft))
            || (self.pressed.is_none()
                && self
                    .last_request
                    .is_some_and(|sent| sent.elapsed() < CHECK_EVERY))
        {
            return;
        }
        let request = self.pressed.take().unwrap_or(RematchRequest::Status);
        // Show the press at once instead of after the round trip.
        match request {
            RematchRequest::Ask => self.status = Some(RematchStatus::Waiting),
            RematchRequest::Cancel => self.status = Some(RematchStatus::None),
            RematchRequest::Status | RematchRequest::Leave => {}
        }
        let game_id = game.game_id.clone();
        self.last_request = Some(Instant::now());
        self.request = Some(Pending::spawn("rematch", move || {
            rematch_request(request, &game_id)
        }));
    }
}

#[derive(Debug)]
struct NewGame {
    game_id: String,
    is_host: bool,
    opponent_node_id: String,
    base_time_seconds: u32,
    increment_seconds: u16,
}

pub struct RematchPlugin;

impl Plugin for RematchPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Rematch>()
            .add_systems(
                OnExit(GameState::InGame),
                // The reset forgets the opponent's name.
                remember_finished_game.before(super::systems::reset_multiplayer_session_state),
            )
            .add_systems(
                Update,
                drive_rematch
                    .in_set(crate::core::schedule::ReceiveSet::Relay)
                    .run_if(in_state(GameState::GameOver)),
            )
            .add_systems(OnExit(GameState::GameOver), leave_rematch)
            .add_systems(Last, leave_rematch_on_quit.after(bevy::window::ExitSystems));
    }
}

/// Only a free game between two people, met through the lobby, can be rematched.
fn remember_finished_game(
    mut rematch: ResMut<Rematch>,
    game_over: Res<crate::game::resources::GameOverState>,
    mode: Res<GameMode>,
    session: Res<OnlineGameSession>,
    p2p: Res<P2PConnectionState>,
    #[cfg(feature = "solana")] sync: Option<Res<crate::multiplayer::solana::addon::SolanaGameSync>>,
) {
    *rematch = Rematch::default();
    #[cfg(feature = "solana")]
    let on_chain = sync.is_some_and(|sync| sync.game_id.is_some());
    #[cfg(not(feature = "solana"))]
    let on_chain = false;
    if !game_over.is_game_over()
        || *mode != GameMode::OnlineMultiplayer
        || on_chain
        || session.wager_amount > 0.0
        || !session.is_configured()
    {
        return;
    }
    rematch.game = Some(FinishedGame {
        game_id: session.game_id.clone(),
        opponent_name: p2p.opponent_display_name.clone(),
    });
}

fn drive_rematch(
    mut rematch: ResMut<Rematch>,
    mut session: ResMut<OnlineGameSession>,
    network_config: Res<crate::multiplayer::types::NetworkConfig>,
    network_state: Res<crate::multiplayer::OnlineNetworkState>,
    mut p2p: ResMut<P2PConnectionState>,
    mut clock: ResMut<crate::game::resources::active_time_control::ActiveTimeControl>,
    mut ai_config: ResMut<crate::game::ai::ChessAIResource>,
    mut mode: ResMut<GameMode>,
    mut next_state: ResMut<NextState<GameState>>,
    mut started: MessageWriter<crate::game::events::GameStartedEvent>,
) {
    if rematch.game.is_none() {
        return;
    }
    let Some((finished, new)) = rematch.check() else {
        rematch.send_when_due();
        return;
    };
    info!(
        "[REMATCH] game {} continues as {} (host={})",
        finished.game_id, new.game_id, new.is_host
    );
    clock.control = crate::multiplayer::network::p2p_vps::tc_from_secs(
        new.base_time_seconds,
        new.increment_seconds,
    );
    clock.ai_game = false;
    start_session(
        &mut session,
        network_config.vps_base_url.clone(),
        new.game_id.clone(),
        0.0,
        &network_state,
    );
    let game_id = numeric_game_id(&new.game_id);
    *p2p = P2PConnectionState {
        local_node_id: network_state.node_id,
        peer_node_id: Some(new.opponent_node_id.clone()),
        status: P2PConnectionStatus::InGame,
        game_id: Some(game_id),
        is_host: new.is_host,
        player_color: Some(if new.is_host {
            PieceColor::White
        } else {
            PieceColor::Black
        }),
        opponent_display_name: finished.opponent_name,
        ..Default::default()
    };
    // The direct link is optional: moves also travel over the server's log.
    bootstrap_known_peer(&network_state, &new.opponent_node_id);
    ai_config.mode = crate::game::ai::resource::AiMode::Multiplayer;
    *mode = GameMode::OnlineMultiplayer;
    started.write(crate::game::events::GameStartedEvent { game_id });
    next_state.set(GameState::InGame);
}

fn leave_rematch(mut rematch: ResMut<Rematch>) {
    if let Some(game) = std::mem::take(&mut *rematch).game {
        crate::core::net_task::spawn_detached("rematch-leave", move || {
            if let Err(e) = rematch_request(RematchRequest::Leave, &game.game_id) {
                warn!("[REMATCH] {e}");
            }
        });
    }
}

/// Quitting ends the process, so this one waits for the short request.
fn leave_rematch_on_quit(mut exits: MessageReader<AppExit>, mut rematch: ResMut<Rematch>) {
    if exits.read().next().is_none() {
        return;
    }
    if let Some(game) = std::mem::take(&mut *rematch).game {
        if let Err(e) = rematch_request(RematchRequest::Leave, &game.game_id) {
            warn!("[REMATCH] {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_end_screen(status: RematchStatus) -> Rematch {
        Rematch {
            game: Some(FinishedGame {
                game_id: "BZ5-ABCD".into(),
                opponent_name: Some("Ada".into()),
            }),
            status: Some(status),
            ..Default::default()
        }
    }

    fn text(rematch: &Rematch) -> Option<&'static str> {
        rematch.button().map(|(text, ..)| text)
    }

    #[test]
    fn the_button_follows_the_server_and_the_press() {
        assert_eq!(text(&Rematch::default()), None);
        let mut rematch = on_end_screen(RematchStatus::None);
        assert_eq!(text(&rematch), Some("Rematch"));
        rematch.press();
        assert_eq!(rematch.pressed, Some(RematchRequest::Ask));
        assert_eq!(text(&rematch), Some("Waiting…"));

        let mut rematch = on_end_screen(RematchStatus::Waiting);
        rematch.press();
        assert_eq!(rematch.pressed, Some(RematchRequest::Cancel));
        assert_eq!(text(&rematch), Some("Rematch"));

        let mut rematch = on_end_screen(RematchStatus::Offered);
        assert_eq!(text(&rematch), Some("Accept rematch"));
        rematch.press();
        assert_eq!(rematch.pressed, Some(RematchRequest::Ask));

        let left = on_end_screen(RematchStatus::OpponentLeft);
        assert_eq!(left.button().map(|(.., enabled)| enabled), Some(false));
    }

    #[test]
    fn an_accepted_rematch_starts_clean_with_the_sides_swapped() {
        let mut app = App::new();
        app.add_plugins(bevy::state::app::StatesPlugin)
            .init_state::<GameState>()
            .add_message::<crate::game::events::GameStartedEvent>()
            .init_resource::<crate::multiplayer::types::NetworkConfig>()
            .init_resource::<crate::multiplayer::OnlineNetworkState>()
            .init_resource::<crate::game::resources::active_time_control::ActiveTimeControl>()
            .init_resource::<crate::game::ai::ChessAIResource>()
            .insert_resource(GameMode::OnlineMultiplayer)
            .insert_resource(P2PConnectionState::default())
            // What the finished game left behind.
            .insert_resource(OnlineGameSession {
                base_url: "http://127.0.0.1:9".into(),
                game_id: "BZ5-ABCD".into(),
                active: true,
                next_move_number: 31,
                next_nonce: 31,
                last_published_move_version: "old".into(),
                last_move_uci: Some("e2e4".into()),
                ..Default::default()
            });
        let mut rematch = on_end_screen(RematchStatus::Waiting);
        rematch.request = Some(Pending::spawn("test-rematch", || {
            Ok(RematchStatus::Ready {
                new_game_id: "RM-1".into(),
                you_are_host: true,
                opponent_node_id: "node".into(),
                base_time_seconds: 300,
                increment_seconds: 2,
            })
        }));
        app.insert_resource(rematch)
            .add_systems(Update, drive_rematch);
        for _ in 0..200 {
            app.update();
            if *app.world().resource::<State<GameState>>().get() == GameState::InGame {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let world = app.world();
        assert_eq!(
            *world.resource::<State<GameState>>().get(),
            GameState::InGame
        );
        let session = world.resource::<OnlineGameSession>();
        assert_eq!(session.game_id, "RM-1");
        assert_eq!((session.next_move_number, session.next_nonce), (1, 1));
        assert_eq!(session.last_published_move_version, "0");
        assert_eq!(session.last_move_uci, None);
        let p2p = world.resource::<P2PConnectionState>();
        assert_eq!(p2p.player_color, Some(PieceColor::White));
        assert_eq!(p2p.opponent_display_name.as_deref(), Some("Ada"));
        let clock = world
            .resource::<crate::game::resources::active_time_control::ActiveTimeControl>()
            .control;
        assert_eq!((clock.base_seconds(), clock.increment_seconds()), (300, 2));
        assert!(
            world.resource::<Rematch>().game.is_none(),
            "entering the new game must not tell the opponent we left"
        );
    }
}
