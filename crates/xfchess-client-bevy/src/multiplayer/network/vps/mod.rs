//! Blocking HTTP client for the XFChess backend (games, sessions, money actions,
//! social, tournaments, Lichess linking). Call it from background threads only;
//! see [`crate::core::net_task`].

mod client;
pub mod client_events;
pub mod game;
pub mod identity;
pub mod lichess;
pub mod money_actions;
pub mod p2p;
pub mod profile_social;
pub mod rematch;
pub mod session;
mod skr;
pub mod social;
pub mod tournament;

// Re-exports preserving the flat `crate::multiplayer::network::vps::*` API.
pub use client::{
    auth_headers, client, client_fast, logout, set_auth_token, set_node_key, vps_base, vps_ws_base,
    wallet_bridge_port,
};
pub use client_events::{emit_client_event, ClientEvent};
pub use game::{
    claim_seat, fetch_game_events, fetch_game_events_by_id, fetch_game_nodes, fetch_move_log,
    fetch_verified_participants, get_active_game_for_wallet, get_broadcast_delay,
    get_game_moves_for_spectator, get_seat, record_move, report_blur, vps_delegate_game,
    vps_fetch_move_nonce, vps_finalize_game, vps_submit_free_rated_result, vps_undelegate_game,
    SeatLease,
};
pub use identity::{
    fetch_player_profile, get_user_status, get_user_status_async, link_wallet, register_identity,
    register_wallet, require_wager_eligibility, IdentityPayload, LinkWalletReq, PlayerProfile,
    RegisterReq, UserStatus,
};
pub use lichess::start_lichess_link;
pub use money_actions::{
    fetch_money_actions_by_scope, register_money_action, MoneyActionList, MoneyActionRecord,
    RegisterMoneyActionReq,
};
pub use p2p::{
    p2p_accept_join, p2p_announce_game, p2p_announce_game_with_password, p2p_heartbeat,
    p2p_join_game, p2p_join_game_with_password, p2p_leave_game, p2p_leave_game_fast,
    p2p_list_games, p2p_list_games_filtered, p2p_poll_messages, p2p_send_message, P2PGameListing,
    P2PListFilter,
};
pub use rematch::{rematch_request, RematchRequest, RematchStatus};
pub use session::{
    abandon_session, activate_session, create_session, fetch_wager_prices, fetch_wallet_balance,
    session_status, track_global_session_game, verify_global_session, GameSetup, PreparedSetup,
    SessionStatus, WagerPrices, WalletBalance,
};
pub use skr::wallet_label;
pub use social::{
    fetch_region, get_contacts, get_node_presence, get_online, get_pending_requests, poll_social,
    push_lobby_invite, remove_contact, respond_friend_request, send_friend_request,
    update_presence, BlockedPlayer as SocialBlocked, Contact as SocialContact,
    FriendRequest as SocialFriendRequest, LobbyInvite, Presence as SocialPresence,
    SocialPollResponse,
};
pub use tournament::{
    confirm_join, confirm_join_with_retry, fetch_game_pgn, fetch_tournament_games,
    list_tournament_games, list_tournaments, my_tournament_status, tournament_session_create_game,
    tournament_session_join_game, BlockedBy, GameState as TournamentGameState, LastMatchResult,
    MyTournamentStatus, PlayerState, TournamentGameListing, TournamentSummary,
};
