//! The end-of-game popup ([`popup`]), its PGN ([`pgn`]), and payout
//! status ([`payout`]).

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};

use crate::core::GameState;
use crate::game::components::piece_types::PieceColor;
use crate::game::resources::{GameOverState, MoveHistory};
use crate::ui::styles::*;

mod payout;
mod pgn;
mod popup;
pub use payout::*;
pub use pgn::*;
pub use popup::*;

pub struct GameOverPopupPlugin;

impl Plugin for GameOverPopupPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameOverPayoutInfo>();
        app.init_resource::<CachedGamePgn>();

        app.add_systems(OnEnter(GameState::GameOver), cache_pgn_on_game_over);

        app.add_systems(
            bevy_egui::EguiPrimaryContextPass,
            game_over_popup_system
                .run_if(in_state(GameState::GameOver))
                .run_if(|gm: Res<crate::core::GameMode>| *gm != crate::core::GameMode::Spectator),
        );

        app.add_systems(
            bevy_egui::EguiPrimaryContextPass,
            spectator_game_over_overlay
                .run_if(in_state(GameState::GameOver))
                .run_if(|gm: Res<crate::core::GameMode>| *gm == crate::core::GameMode::Spectator),
        );

        #[cfg(feature = "solana")]
        app.add_systems(
            OnExit(GameState::InGame),
            // The reset forgets this player's seat, which the popup needs.
            fetch_game_payout_info
                .before(crate::multiplayer::systems::reset_multiplayer_session_state),
        );
    }
}
