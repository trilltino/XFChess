use crate::GameConfig;
use bevy::prelude::*;
use xfchess_platform_api::money::usdc;

#[derive(Resource, Debug, Clone, Default)]
pub struct WagerState {
    pub game_id: Option<u64>,
    /// Per player, in USDC units.
    pub wager_units: Option<u64>,
    pub pot_units: Option<u64>,
    pub player_color: Option<String>,
    pub game_pda: Option<String>,
    pub is_loaded: bool,
    pub match_type: Option<String>,
}

impl WagerState {
    pub fn from_config(config: &GameConfig) -> Self {
        let pot_units = config.wager_units.map(|w| w.saturating_mul(2));

        Self {
            game_id: config.game_id,
            wager_units: config.wager_units,
            pot_units,
            player_color: config.player_color.map(|c| format!("{:?}", c)),
            game_pda: config.game_pda.clone(),
            is_loaded: config.wager_units.is_some(),
            match_type: None,
        }
    }

    pub fn wager_display(&self) -> String {
        self.wager_units
            .map_or_else(|| "Free Game".to_string(), usdc)
    }

    pub fn pot_display(&self) -> String {
        usdc(self.pot_units.unwrap_or(0))
    }

    pub fn has_wager(&self) -> bool {
        self.wager_units.is_some_and(|units| units > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlayerColor;

    #[test]
    fn test_wager_state_from_config() {
        let config = GameConfig {
            game_id: Some(12345),
            player_color: Some(PlayerColor::White),
            wager_units: Some(5_000_000),
            ..Default::default()
        };

        let state = WagerState::from_config(&config);

        assert_eq!(state.game_id, Some(12345));
        assert_eq!(state.wager_units, Some(5_000_000));
        assert_eq!(state.pot_units, Some(10_000_000));
        assert!(state.is_loaded);
    }

    #[test]
    fn test_wager_display() {
        let state = WagerState {
            wager_units: Some(5_250_000),
            ..Default::default()
        };

        assert_eq!(state.wager_display(), "5.25 USDC");
    }

    #[test]
    fn test_has_wager() {
        let state_with = WagerState {
            wager_units: Some(5_000_000),
            ..Default::default()
        };
        assert!(state_with.has_wager());

        let state_without = WagerState {
            wager_units: None,
            ..Default::default()
        };
        assert!(!state_without.has_wager());
    }
}
