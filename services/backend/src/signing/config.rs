use solana_sdk::pubkey::Pubkey;
use std::env;
use std::str::FromStr;

#[derive(Clone)]
pub struct SigningConfig {
    pub port: u16,
    pub solana_rpc_url: String,
    pub solana_mainnet_rpc_url: Option<String>,
    pub er_rpc_url: String,
    pub magic_router_rpc_url: String,
    pub program_id: String,
    pub jwt_secret: String,
    pub identity_encryption_key: String,
    pub identity_salt: String,
    pub fee_payer_keys: Vec<String>,
    pub vps_authority_key: Option<String>,
    pub kyc_authority_key: Option<String>,
    pub link_authority_key: Option<String>,
    pub treasury_authority_pubkey: String,
    pub admin_token: Option<String>,
    pub usdc_mint_pubkey: String,
    pub lichess_client_id: String,
    pub allowed_origins: Vec<String>,
}

fn required_env(name: &str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("{name} must be set to a valid value"))
}

impl SigningConfig {
    pub fn is_devnet(&self) -> bool {
        self.solana_rpc_url.contains("devnet")
    }

    pub fn is_production(&self) -> bool {
        env::var("APP_ENV")
            .map(|v| v.eq_ignore_ascii_case("production"))
            .unwrap_or(false)
    }

    pub fn from_env() -> Result<Self, String> {
        Ok(Self {
            port: match env::var("SIGNING_PORT") {
                Ok(value) => value
                    .parse()
                    .map_err(|_| "SIGNING_PORT must be a valid port".to_string())?,
                Err(env::VarError::NotPresent) => 8090,
                Err(_) => return Err("SIGNING_PORT must contain valid text".into()),
            },
            solana_rpc_url: env::var("SOLANA_RPC_URL")
                .unwrap_or_else(|_| "https://api.devnet.solana.com".into()),
            solana_mainnet_rpc_url: env::var("SOLANA_MAINNET_RPC_URL").ok(),
            er_rpc_url: env::var("ER_RPC_URL")
                .unwrap_or_else(|_| "https://devnet-eu.magicblock.app/".into()),
            magic_router_rpc_url: env::var("MAGIC_ROUTER_RPC_URL")
                .or_else(|_| env::var("MAGIC_ROUTER_URL"))
                .unwrap_or_else(|_| "https://devnet-router.magicblock.app".into()),
            // Match declare_id; PROGRAM_ID overrides it for other deployments.
            program_id: env::var("PROGRAM_ID")
                .unwrap_or_else(|_| "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N".into()),
            jwt_secret: required_env("JWT_SECRET")?,
            identity_encryption_key: required_env("IDENTITY_ENCRYPTION_KEY")?,
            identity_salt: required_env("IDENTITY_SALT")?,
            fee_payer_keys: env::var("FEE_PAYER_KEYS")
                .unwrap_or_default()
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            vps_authority_key: env::var("VPS_AUTHORITY_KEY").ok(),
            kyc_authority_key: env::var("KYC_AUTHORITY_KEY").ok(),
            link_authority_key: env::var("LINK_AUTHORITY_KEY").ok(),
            treasury_authority_pubkey: env::var("TREASURY_AUTHORITY_PUBKEY")
                .unwrap_or_else(|_| "9jpjASzudVvpbgw5G7zCf7o6EvCw4ejRVcEN1aBLq4Kd".to_string()),
            admin_token: env::var("ADMIN_TOKEN").ok(),
            usdc_mint_pubkey: env::var("USDC_MINT")
                .unwrap_or_else(|_| "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string()),
            lichess_client_id: env::var("LICHESS_CLIENT_ID").unwrap_or_default(),
            allowed_origins: env::var("ALLOWED_ORIGINS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        let prod = self.is_production();

        let zero64 = "0".repeat(64);
        let one64 = "1".repeat(64);
        let is_hex64 = |s: &str| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit());

        let checks: Vec<(bool, &str)> = vec![
            (
                self.jwt_secret.len() >= 32,
                "JWT_SECRET too short (need >= 32 chars; openssl rand -hex 32)",
            ),
            (
                self.jwt_secret != zero64,
                "JWT_SECRET is the all-zeros dev placeholder — generate a real one",
            ),
            (
                is_hex64(&self.identity_encryption_key),
                "IDENTITY_ENCRYPTION_KEY must be 64 hex chars (openssl rand -hex 32)",
            ),
            (
                self.identity_encryption_key != zero64,
                "IDENTITY_ENCRYPTION_KEY is the all-zeros dev placeholder",
            ),
            (
                is_hex64(&self.identity_salt),
                "IDENTITY_SALT must be 64 hex chars (openssl rand -hex 32)",
            ),
            (
                self.identity_salt != one64,
                "IDENTITY_SALT is the all-ones dev placeholder",
            ),
            (
                self.solana_rpc_url.starts_with("http"),
                "SOLANA_RPC_URL must be an http(s) URL",
            ),
        ];
        // Without a usable admin account nobody can sign in to the admin panel or the CLIs.
        let admin_problem = crate::infrastructure::admin_session::configuration_problem();
        let anticheat_problem = xfchess_anticheat::config::configuration_problem();

        let mut problems: Vec<&str> = checks
            .into_iter()
            .filter(|(ok, _)| !ok)
            .map(|(_, m)| m)
            .collect();
        if prod && self.fee_payer_keys.is_empty() {
            problems
                .push("FEE_PAYER_KEYS empty — backend cannot pay transaction fees in production");
        }
        if let Some(problem) = &admin_problem {
            problems.push(problem);
        }
        if let Some(problem) = &anticheat_problem {
            problems.push(problem);
        }
        if prod && self.vps_authority_key.is_none() {
            problems.push(
                "VPS_AUTHORITY_KEY not set — refusing to generate a random fallback in production",
            );
        }
        if prod && self.kyc_authority_key.is_none() {
            problems.push(
                "KYC_AUTHORITY_KEY not set — refusing to generate a random fallback in production",
            );
        }
        if prod && self.link_authority_key.is_none() {
            problems.push(
                "LINK_AUTHORITY_KEY not set — refusing to generate a random fallback in production",
            );
        }
        if Pubkey::from_str(&self.treasury_authority_pubkey).is_err() {
            problems.push("TREASURY_AUTHORITY_PUBKEY is not a valid base58 pubkey");
        }
        if prod && self.allowed_origins.is_empty() {
            problems
                .push("ALLOWED_ORIGINS empty — refusing to allow any origin (CORS) in production");
        }

        if problems.is_empty() {
            return Ok(());
        }
        if prod {
            Err(problems
                .iter()
                .map(|p| format!("  - {p}"))
                .collect::<Vec<_>>()
                .join("\n"))
        } else {
            for p in &problems {
                tracing::warn!("[config] {} (APP_ENV != production, continuing)", p);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;

    fn base_config() -> SigningConfig {
        SigningConfig {
            port: 8090,
            solana_rpc_url: "https://api.devnet.solana.com".into(),
            solana_mainnet_rpc_url: None,
            er_rpc_url: "https://devnet-eu.magicblock.app/".into(),
            magic_router_rpc_url: "https://devnet-router.magicblock.app".into(),
            program_id: "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N".into(),
            jwt_secret: "a".repeat(32),
            identity_encryption_key: "a".repeat(64),
            identity_salt: "b".repeat(64),
            fee_payer_keys: vec!["dummy".into()],
            vps_authority_key: Some("dummy".into()),
            kyc_authority_key: Some("dummy".into()),
            link_authority_key: Some("dummy".into()),
            treasury_authority_pubkey: "9jpjASzudVvpbgw5G7zCf7o6EvCw4ejRVcEN1aBLq4Kd".into(),
            admin_token: None,
            usdc_mint_pubkey: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".into(),
            lichess_client_id: String::new(),
            allowed_origins: vec!["https://xfchess.com".into()],
        }
    }

    /// A usable admin account, which production validation requires.
    fn set_admin_users() -> anyhow::Result<()> {
        let hash = crate::infrastructure::admin_session::hash_password("test password")
            .map_err(anyhow::Error::msg)?;
        std::env::set_var("ADMIN_USERS", format!("tino:{hash}"));
        Ok(())
    }

    #[tokio::test]
    async fn missing_authority_key_is_fine_outside_production() {
        let _env = crate::test_env::lock().await;
        std::env::remove_var("APP_ENV");
        let mut config = base_config();
        config.vps_authority_key = None;
        assert!(config.validate().is_ok());
    }

    #[tokio::test]
    async fn missing_authority_key_is_fatal_in_production() -> anyhow::Result<()> {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        set_admin_users()?;
        let mut config = base_config();
        config.vps_authority_key = None;
        let result = config.validate();
        std::env::remove_var("APP_ENV");
        std::env::remove_var("ADMIN_USERS");
        let err = result
            .err()
            .context("missing VPS_AUTHORITY_KEY must be fatal in production")?;
        assert!(err.contains("VPS_AUTHORITY_KEY"));
        Ok(())
    }

    #[tokio::test]
    async fn all_authority_keys_present_passes_in_production() -> anyhow::Result<()> {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        set_admin_users()?;
        let tuning = private_tuning_file("valid", |tuning| tuning.flag_threshold = 0.9)?;
        std::env::set_var("AC_TUNING_FILE", &tuning);
        let result = base_config().validate();
        std::env::remove_var("APP_ENV");
        std::env::remove_var("ADMIN_USERS");
        std::env::remove_var("AC_TUNING_FILE");
        std::fs::remove_file(tuning)?;
        assert!(result.is_ok(), "{result:?}");
        Ok(())
    }

    /// A tuning file for the test called `name`: the public example, changed by `edit`.
    fn private_tuning_file(
        name: &str,
        edit: impl FnOnce(&mut xfchess_anticheat::config::Tuning),
    ) -> anyhow::Result<std::path::PathBuf> {
        let mut tuning = xfchess_anticheat::config::Tuning::default();
        edit(&mut tuning);
        let file = format!("xfchess-tuning-{name}-{}.json", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, serde_json::to_string(&tuning)?)?;
        Ok(path)
    }

    #[tokio::test]
    async fn missing_or_unusable_anticheat_tuning_is_fatal_in_production() -> anyhow::Result<()> {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        set_admin_users()?;
        std::env::remove_var("AC_TUNING_FILE");
        let mut results = vec![base_config().validate()];
        let example = private_tuning_file("example", |_| {})?;
        let invalid = private_tuning_file("invalid", |tuning| tuning.flag_threshold = 2.0)?;
        let absent = example.with_extension("absent");
        for path in [&example, &invalid, &absent] {
            std::env::set_var("AC_TUNING_FILE", path);
            results.push(base_config().validate());
        }
        std::env::remove_var("APP_ENV");
        std::env::remove_var("ADMIN_USERS");
        std::env::remove_var("AC_TUNING_FILE");
        std::fs::remove_file(example)?;
        std::fs::remove_file(invalid)?;
        for result in results {
            let err = result
                .err()
                .context("a missing or unusable AC_TUNING_FILE must be fatal in production")?;
            assert!(err.contains("AC_TUNING_FILE"), "{err}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn missing_or_unusable_admin_users_is_fatal_in_production() -> anyhow::Result<()> {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        std::env::remove_var("ADMIN_USERS");
        let missing = base_config().validate();
        std::env::set_var("ADMIN_USERS", "tino:plaintext-password");
        let plaintext = base_config().validate();
        std::env::remove_var("APP_ENV");
        std::env::remove_var("ADMIN_USERS");
        for result in [missing, plaintext] {
            let err = result
                .err()
                .context("a missing or unusable ADMIN_USERS must be fatal in production")?;
            assert!(err.contains("ADMIN_USERS"), "{err}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn invalid_treasury_pubkey_is_fatal_in_production() -> anyhow::Result<()> {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        set_admin_users()?;
        let mut config = base_config();
        config.treasury_authority_pubkey = "not-a-real-pubkey".into();
        let result = config.validate();
        std::env::remove_var("APP_ENV");
        std::env::remove_var("ADMIN_USERS");
        let err = result
            .err()
            .context("an invalid TREASURY_AUTHORITY_PUBKEY must fail validate()")?;
        assert!(err.contains("TREASURY_AUTHORITY_PUBKEY"));
        Ok(())
    }

    #[tokio::test]
    async fn missing_allowed_origins_is_fatal_in_production() -> anyhow::Result<()> {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        set_admin_users()?;
        let mut config = base_config();
        config.allowed_origins = vec![];
        let result = config.validate();
        std::env::remove_var("APP_ENV");
        std::env::remove_var("ADMIN_USERS");
        let err = result
            .err()
            .context("empty ALLOWED_ORIGINS must be fatal in production")?;
        assert!(err.contains("ALLOWED_ORIGINS"));
        Ok(())
    }

    #[tokio::test]
    async fn is_production_reflects_app_env() {
        let _env = crate::test_env::lock().await;
        std::env::set_var("APP_ENV", "production");
        assert!(base_config().is_production());
        std::env::set_var("APP_ENV", "development");
        assert!(!base_config().is_production());
        std::env::remove_var("APP_ENV");
        assert!(!base_config().is_production());
    }
}
