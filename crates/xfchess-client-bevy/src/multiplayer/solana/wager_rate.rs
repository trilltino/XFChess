//! The SOL/USD price behind every amount on screen, from Pyth.
//!
//! The server reads the contract's settings and Pyth's SOL/USD account and answers with
//! the minimum stake both in cents and in lamports; their ratio is Pyth's price.

use bevy::prelude::*;
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::time::{Duration, Instant};
use tracing::warn;

use crate::multiplayer::vps_client;

/// How often the price is asked for. Pyth refreshes the feed about once a minute.
const REFRESH: Duration = Duration::from_secs(60);
/// A price older than this is not shown at all.
const STALE_AFTER: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub struct SolUsdRateSnapshot {
    pub usd_per_sol: f64,
}

#[derive(Resource)]
pub struct SolUsdRate {
    pub current: Option<SolUsdRateSnapshot>,
    /// The contract's minimum stake and fees in lamports.
    pub prices: Option<vps_client::WagerPrices>,
    requested: Option<Instant>,
    received: Option<Instant>,
    response_tx: Sender<vps_client::WagerPrices>,
    response_rx: Receiver<vps_client::WagerPrices>,
}

impl Default for SolUsdRate {
    fn default() -> Self {
        let (response_tx, response_rx) = unbounded();
        Self {
            current: None,
            prices: None,
            requested: None,
            received: None,
            response_tx,
            response_rx,
        }
    }
}

impl SolUsdRate {
    pub fn snapshot(&self) -> Option<&SolUsdRateSnapshot> {
        self.current.as_ref()
    }
}

/// Dollars per SOL, as the cents and lamports of one price imply.
fn usd_per_sol(prices: &vps_client::WagerPrices) -> Option<f64> {
    let lamports = prices.min_wager_lamports;
    (lamports > 0 && prices.min_wager_usd_cents > 0)
        .then(|| f64::from(prices.min_wager_usd_cents) / 100.0 / (lamports as f64 / 1e9))
}

pub struct SolUsdRatePlugin;

impl Plugin for SolUsdRatePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SolUsdRate>().add_systems(
            Update,
            refresh_wager_prices.in_set(crate::core::schedule::SessionSet::Wallet),
        );
    }
}

fn refresh_wager_prices(mut rate: ResMut<SolUsdRate>) {
    while let Ok(prices) = rate.response_rx.try_recv() {
        rate.current = usd_per_sol(&prices).map(|usd_per_sol| SolUsdRateSnapshot { usd_per_sol });
        rate.prices = Some(prices);
        rate.received = Some(Instant::now());
        crate::ui::money::set_rate(rate.snapshot().map(|s| s.usd_per_sol));
    }
    if rate.received.is_some_and(|at| at.elapsed() > STALE_AFTER) {
        rate.received = None;
        rate.current = None;
        crate::ui::money::set_rate(None);
    }
    if rate.requested.is_some_and(|at| at.elapsed() < REFRESH) {
        return;
    }
    rate.requested = Some(Instant::now());
    let response_tx = rate.response_tx.clone();
    crate::core::net_task::spawn_detached("wager_prices", move || {
        match vps_client::fetch_wager_prices() {
            Ok(prices) => {
                let _ = response_tx.send(prices);
            }
            Err(err) => warn!("[WAGER_PRICES] {err}"),
        }
    });
}
