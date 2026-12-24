pub mod admin_session;
pub mod auth_middleware;
pub mod database;
pub mod ngrok;
pub mod router;
pub mod shutdown;
pub mod tasks;

pub use auth_middleware::{require_admin, require_relay_or_jwt, require_relay_secret};
pub use database::{initialize_pools, migrate_session_db, migrate_vault_db, run_migrations};
pub use ngrok::{get_ngrok_url, start_ngrok_tunnel};
pub use router::build_app_router;
pub use tasks::spawn_background_tasks;
