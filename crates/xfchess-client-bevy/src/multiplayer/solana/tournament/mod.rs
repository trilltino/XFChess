//! Client side of tournaments: discovery and status polling ([`polling`]),
//! registration ([`registration`]) and starting assigned matches ([`matches`]).

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use solana_sdk::pubkey::Pubkey;
use std::time::Instant;
use tokio::sync::oneshot;

mod matches;
mod polling;
mod registration;
use matches::*;
use polling::*;
pub use registration::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum TournamentStatus {
    Registration,
    Active,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum TournamentFormat {
    SingleElimination,
    Swiss { rounds: u8 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TournamentSummary {
    pub tournament_id: u64,
    pub name: String,
    /// USDC units.
    pub entry_fee_units: u64,
    pub prize_units: u64,
    pub player_count: u16,
    pub max_players: u16,
    pub status: TournamentStatus,
    pub format: TournamentFormat,
    pub started_at: Option<i64>,
    pub scheduled_at: Option<i64>,
    pub is_private: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GameTab {
    #[default]
    Live,
    Upcoming,
    Finished,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum TournamentJoinStatus {
    #[default]
    Idle,
    Pending,
    Registered(usize),
    Error(String),
}

#[derive(Resource)]
pub struct TournamentClientState {
    pub active_tournament_id: Option<u64>,
    pub my_slot: Option<usize>,
    pub available_tournaments: Vec<crate::multiplayer::network::vps::TournamentSummary>,
    pub status_message: String,
    pub poll_timer: f32,
    pub join_status: TournamentJoinStatus,
    pub tx_rx: Option<oneshot::Receiver<Result<usize, String>>>,
    pub list_rx: Option<
        crossbeam_channel::Receiver<
            Result<Vec<crate::multiplayer::network::vps::TournamentSummary>, String>,
        >,
    >,
    pub last_list_poll: Option<Instant>,
    pub tournament_games: Vec<crate::multiplayer::network::vps::TournamentGameListing>,
    pub games_rx: Option<
        crossbeam_channel::Receiver<Vec<crate::multiplayer::network::vps::TournamentGameListing>>,
    >,
    pub last_games_poll: Option<Instant>,
    pub detail_games: Vec<crate::multiplayer::network::vps::TournamentGameListing>,
    pub detail_games_for: Option<u64>,
    pub detail_games_rx: Option<
        crossbeam_channel::Receiver<
            Result<Vec<crate::multiplayer::network::vps::TournamentGameListing>, String>,
        >,
    >,
    pub last_detail_poll: Option<Instant>,
    pub detail_tab: GameTab,
    pub password_input: String,
    pub password_error: Option<String>,
    pub last_poll_error: Option<String>,
    pub waiting_for_next_match: bool,
    pub last_match_result: Option<String>,
    pub active_game_id: Option<u64>,
    pub status_filter: Option<String>,
    pub expanded_tournament_id: Option<u64>,

    // Waiting room
    pub registered_players: Vec<String>,
    pub players_rx: Option<crossbeam_channel::Receiver<Vec<String>>>,
    pub players_poll_timer: f32,
    pub private_code_input: String,
    pub private_code_error: Option<String>,
    pub private_join_rx: Option<crossbeam_channel::Receiver<Result<(), String>>>,
    pub leave_rx: Option<crossbeam_channel::Receiver<Result<String, String>>>,
    pub money_flow: crate::multiplayer::solana::money_flow::MoneyFlowState,

    pub status_rx: Option<
        crossbeam_channel::Receiver<
            Result<crate::multiplayer::network::vps::MyTournamentStatus, String>,
        >,
    >,
    pub my_state: Option<crate::multiplayer::network::vps::PlayerState>,
    pub placing: Option<u8>,
    pub prize_units: Option<u64>,

    pub dismissed_ids: std::collections::HashSet<u64>,
}

impl Default for TournamentClientState {
    fn default() -> Self {
        Self {
            active_tournament_id: None,
            my_slot: None,
            available_tournaments: Vec::new(),
            status_message: String::new(),
            poll_timer: 0.0,
            join_status: TournamentJoinStatus::Idle,
            tx_rx: None,
            list_rx: None,
            last_list_poll: None,
            tournament_games: Vec::new(),
            games_rx: None,
            last_games_poll: None,
            detail_games: Vec::new(),
            detail_games_for: None,
            detail_games_rx: None,
            last_detail_poll: None,
            detail_tab: GameTab::Live,
            password_input: String::new(),
            password_error: None,
            last_poll_error: None,
            waiting_for_next_match: false,
            last_match_result: None,
            active_game_id: None,
            status_filter: None,
            expanded_tournament_id: None,
            registered_players: Vec::new(),
            players_rx: None,
            players_poll_timer: 0.0,
            private_code_input: String::new(),
            private_code_error: None,
            private_join_rx: None,
            leave_rx: None,
            money_flow: crate::multiplayer::solana::money_flow::MoneyFlowState::default(),
            dismissed_ids: std::collections::HashSet::new(),
            status_rx: None,
            my_state: None,
            placing: None,
            prize_units: None,
        }
    }
}

impl TournamentClientState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_registered(&self) -> bool {
        matches!(self.join_status, TournamentJoinStatus::Registered(_))
    }
}

#[derive(Message, Debug, Clone)]
pub struct OpenTournamentDiscoveryEvent;

#[derive(Message, Debug, Clone)]
pub struct RegisterForTournamentEvent {
    pub tournament_id: u64,
    pub password: Option<String>,
}

#[derive(Message, Debug, Clone)]
pub struct TournamentMatchAssignedEvent {
    pub tournament_id: u64,
    pub match_index: u8,
    pub game_id: Option<u64>,
    pub opponent_pubkey: String,
    pub opponent_node_id: Option<String>,
    pub your_color: String,
}

pub struct TournamentClientPlugin;

impl Plugin for TournamentClientPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TournamentClientState>()
            .add_message::<TournamentMatchAssignedEvent>()
            .add_systems(
                Update,
                (
                    poll_tournament_tasks,
                    poll_tournament_list,
                    poll_tournament_games_list,
                    poll_expanded_tournament_games,
                    poll_my_tournament_status,
                    handle_tournament_match_assigned,
                )
                    .chain()
                    .in_set(crate::core::schedule::SessionSet::Tournament)
                    .run_if(|| crate::core::TOURNAMENTS_ENABLED),
            );
    }
}
