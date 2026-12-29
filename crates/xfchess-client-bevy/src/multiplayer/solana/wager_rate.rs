//! The stakes the contract accepts and its fee, kept fresh while the wager lobby is open.

use bevy::prelude::*;
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::multiplayer::vps_client::{self, WagerPrices};

const REFRESH_EVERY: Duration = Duration::from_secs(60);

#[derive(Resource)]
pub struct WagerPricing {
    pub prices: Option<WagerPrices>,
    requested: Option<Instant>,
    replies: (Sender<WagerPrices>, Receiver<WagerPrices>),
}

impl Default for WagerPricing {
    fn default() -> Self {
        Self {
            prices: None,
            requested: None,
            replies: unbounded(),
        }
    }
}

pub struct WagerPricingPlugin;

impl Plugin for WagerPricingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WagerPricing>().add_systems(
            Update,
            refresh_wager_prices.in_set(crate::core::schedule::SessionSet::Wallet),
        );
    }
}

/// Asks for the prices when the wager lobby opens or a staked game starts, then once a
/// minute while the lobby is open.
fn refresh_wager_prices(
    mut pricing: ResMut<WagerPricing>,
    menu: Option<Res<State<crate::core::MenuState>>>,
    game: Option<Res<super::addon::SolanaGameSync>>,
) {
    while let Ok(prices) = pricing.replies.1.try_recv() {
        pricing.prices = Some(prices);
    }
    let in_lobby = menu.is_some_and(|m| *m.get() == crate::core::MenuState::SolanaLobby);
    let staked = game.is_some_and(|game| game.wager_amount > 0);
    let wanted = in_lobby || (staked && pricing.prices.is_none());
    let fresh = pricing
        .requested
        .is_some_and(|at| at.elapsed() < REFRESH_EVERY);
    if !wanted || fresh {
        return;
    }
    pricing.requested = Some(Instant::now());
    let reply = pricing.replies.0.clone();
    crate::core::net_task::spawn_detached("wager_prices", move || {
        match vps_client::fetch_wager_prices() {
            Ok(prices) => {
                let _ = reply.send(prices);
            }
            Err(err) => warn!("[WAGER_PRICES] {err}"),
        }
    });
}
