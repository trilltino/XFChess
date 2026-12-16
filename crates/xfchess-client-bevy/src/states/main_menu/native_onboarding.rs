//! The wallet popup's profile and email steps, as in-game forms for Android.
//!
//! On desktop the Tauri wallet window asks for a handle, country, date of birth
//! and email, then creates the on-chain profile. Android has no such window, so
//! the game asks itself and makes the same backend calls: `add-email`,
//! `init-profile-tx` (a transaction the wallet alone signs and pays for) and
//! `sync-profile`. The profile check picks the new profile up on its next pass.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use super::*;
use crate::platform::native_login::{self, OnboardingStep};
use crate::platform::wallet_session;
use xfchess_client_network::backend;

#[derive(Resource, Default)]
pub struct NativeOnboarding {
    step: Option<OnboardingStep>,
    ask_email: bool,
    handle: String,
    country: String,
    date_of_birth: String,
    email: String,
    error: Option<String>,
    pending: Option<crossbeam_channel::Receiver<Result<Finished, String>>>,
}

struct Finished {
    username: Option<String>,
    email_saved: bool,
}

impl NativeOnboarding {
    fn open(&mut self, step: OnboardingStep, identity: &PlayerIdentity) {
        let placeholder = identity
            .pubkey_str
            .as_deref()
            .map(wallet_session::placeholder_username);
        *self = Self {
            step: Some(step),
            ask_email: step == OnboardingStep::Email || identity.has_email != Some(true),
            handle: identity
                .username
                .clone()
                .filter(|name| Some(name) != placeholder.as_ref())
                .unwrap_or_default(),
            country: identity.country.clone().unwrap_or_default(),
            ..Self::default()
        };
    }
}

/// What the form asks the backend for, checked before anything is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Submission {
    profile: Option<ProfileDetails>,
    email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProfileDetails {
    handle: String,
    country: String,
    date_of_birth: i64,
}

const ADULT_SECS: i64 = 567_648_000; // 18 years, as the backend counts them

fn validate(
    step: OnboardingStep,
    handle: &str,
    country: &str,
    date_of_birth: &str,
    email: &str,
    now: i64,
) -> Result<Submission, String> {
    let email = email.trim();
    let email = if email.is_empty() {
        None
    } else if email.contains('@') && email.rsplit('@').next().is_some_and(|d| d.contains('.')) {
        Some(email.to_lowercase())
    } else {
        return Err("Enter a valid email address".into());
    };
    if step == OnboardingStep::Email {
        return email
            .map(|email| Submission {
                profile: None,
                email: Some(email),
            })
            .ok_or_else(|| "Enter your email address".to_string());
    }

    let handle = handle.trim();
    if !(3..=20).contains(&handle.chars().count()) {
        return Err("Your handle must be 3 to 20 characters".into());
    }
    if !handle
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Use only letters, numbers, - and _ in your handle".into());
    }
    let country = country.trim().to_uppercase();
    if country.len() != 2 || !country.chars().all(|c| c.is_ascii_uppercase()) {
        return Err("Enter your country as a 2-letter code, e.g. GB".into());
    }
    let date = chrono::NaiveDate::parse_from_str(date_of_birth.trim(), "%Y-%m-%d")
        .map_err(|_| "Enter your date of birth as YYYY-MM-DD".to_string())?;
    let date_of_birth = date
        .and_hms_opt(0, 0, 0)
        .map(|dt| dt.and_utc().timestamp())
        .ok_or("Invalid date of birth")?;
    if date_of_birth <= 0 || date_of_birth > now - ADULT_SECS {
        return Err("You must be 18 or older to play for stakes".into());
    }
    Ok(Submission {
        profile: Some(ProfileDetails {
            handle: handle.to_string(),
            country,
            date_of_birth,
        }),
        email,
    })
}

pub fn native_onboarding_ui(
    mut contexts: EguiContexts,
    mut form: ResMut<NativeOnboarding>,
    mut identity: ResMut<PlayerIdentity>,
) {
    if let Some(step) = native_login::take_onboarding() {
        form.open(step, &identity);
    }
    let Some(step) = form.step else {
        return;
    };

    if let Some(rx) = &form.pending {
        match rx.try_recv() {
            Ok(Ok(done)) => {
                if let Some(name) = done.username.clone() {
                    identity.username = Some(name);
                    identity.has_onchain_profile = true;
                }
                if done.email_saved {
                    identity.has_email = Some(true);
                }
                wallet_session::update(|session| {
                    if let Some(name) = done.username {
                        session.username = Some(name);
                    }
                    if done.email_saved {
                        session.has_email = Some(true);
                    }
                });
                *form = NativeOnboarding::default();
                return;
            }
            Ok(Err(error)) => {
                form.error = Some(error);
                form.pending = None;
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {}
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                form.error = Some("Setup stopped unexpectedly; try again".into());
                form.pending = None;
            }
        }
    }

    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let ctx = ctx.clone();
    let frame = egui::Frame {
        fill: egui::Color32::from_rgb(18, 18, 24),
        inner_margin: egui::Margin::same(24),
        corner_radius: egui::CornerRadius::same(12),
        stroke: egui::Stroke::new(
            1.0,
            egui::Color32::from_rgba_unmultiplied(100, 140, 255, 80),
        ),
        ..egui::Frame::NONE
    };
    let busy = form.pending.is_some();
    let mut submit = false;
    let mut cancel = false;
    let title = match step {
        OnboardingStep::Profile => "Create your profile",
        OnboardingStep::Email => "Add your email",
    };
    let dim = egui::Color32::from_rgb(160, 170, 200);

    crate::ui::modal::show(&ctx, "native_onboarding", 420.0, frame, |ui| {
        ui.label(
            egui::RichText::new(title)
                .size(20.0)
                .strong()
                .color(egui::Color32::WHITE),
        );
        ui.add_space(6.0);
        let intro = match step {
            OnboardingStep::Profile => {
                "Wagered games need an on-chain profile. Your wallet approves one transaction."
            }
            OnboardingStep::Email => "Wagered games need an email on your account.",
        };
        ui.label(egui::RichText::new(intro).size(12.0).color(dim));
        ui.add_space(12.0);

        let field = |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str| {
            ui.label(egui::RichText::new(label).size(12.0).color(dim));
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(value)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(0.0, 36.0)),
            );
            ui.add_space(8.0);
        };
        if step == OnboardingStep::Profile {
            field(ui, "Chess handle", &mut form.handle, "e.g. DragonKnight99");
            field(ui, "Country (2-letter code)", &mut form.country, "e.g. GB");
            field(ui, "Date of birth", &mut form.date_of_birth, "YYYY-MM-DD");
        }
        if form.ask_email {
            let label = if step == OnboardingStep::Email {
                "Email"
            } else {
                "Email (needed before your first wager)"
            };
            field(ui, label, &mut form.email, "you@example.com");
        }
        if let Some(error) = &form.error {
            ui.label(
                egui::RichText::new(error)
                    .size(12.0)
                    .color(egui::Color32::from_rgb(220, 120, 120)),
            );
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
                ui.label(egui::RichText::new("Waiting for your wallet…").color(dim));
            } else {
                if ui
                    .add_sized([150.0, 42.0], egui::Button::new("Save"))
                    .clicked()
                {
                    submit = true;
                }
                if ui
                    .add_sized([120.0, 42.0], egui::Button::new("Cancel"))
                    .clicked()
                {
                    cancel = true;
                }
            }
        });
    });

    if cancel {
        *form = NativeOnboarding::default();
        return;
    }
    if submit {
        let now = chrono::Utc::now().timestamp();
        match validate(
            step,
            &form.handle,
            &form.country,
            &form.date_of_birth,
            &form.email,
            now,
        ) {
            Ok(submission) => {
                form.error = None;
                let (tx, rx) = crossbeam_channel::bounded(1);
                form.pending = Some(rx);
                crate::core::net_task::spawn_detached("native-onboarding", move || {
                    let _ = tx.send(run(submission));
                });
            }
            Err(error) => form.error = Some(error),
        }
    }
}

fn run(submission: Submission) -> Result<Finished, String> {
    let token = wallet_session::load()
        .map(|session| session.token)
        .ok_or("Connect a wallet first")?;
    let client = backend::client()?;
    let base = backend::vps_base();
    let mut email_saved = false;
    if let Some(email) = &submission.email {
        let resp = client
            .post(format!("{base}/api/auth/add-email"))
            .bearer_auth(&token)
            .json(&serde_json::json!({ "email": email }))
            .send()
            .map_err(|e| format!("Could not reach XFChess: {e}"))?;
        if resp.status() == reqwest::StatusCode::CONFLICT {
            return Err(
                "That email is already on another XFChess account. Use a different address.".into(),
            );
        }
        if !resp.status().is_success() {
            return Err(format!(
                "Could not save your email: {}",
                resp.text().unwrap_or_default()
            ));
        }
        email_saved = true;
    }
    let Some(profile) = submission.profile else {
        return Ok(Finished {
            username: None,
            email_saved,
        });
    };
    create_profile(&client, &base, &token, &profile)?;
    // Best effort: mirrors the on-chain handle into the account; the profile check
    // finds the profile on chain either way.
    let _ = client
        .post(format!("{base}/api/auth/sync-profile"))
        .bearer_auth(&token)
        .send();
    Ok(Finished {
        username: Some(profile.handle),
        email_saved,
    })
}

#[cfg(feature = "solana")]
fn create_profile(
    client: &reqwest::blocking::Client,
    base: &str,
    token: &str,
    profile: &ProfileDetails,
) -> Result<(), String> {
    use base64::{engine::general_purpose, Engine as _};
    use solana_client::rpc_client::RpcClient;
    use solana_commitment_config::CommitmentConfig;
    use solana_sdk::transaction::Transaction;

    let rpc_url = crate::multiplayer::solana::integration::state::DEVNET_RPC_URL.as_str();
    const ATTEMPTS: usize = 2;
    for attempt in 1..=ATTEMPTS {
        let resp = client
            .post(format!("{base}/api/auth/init-profile-tx"))
            .bearer_auth(token)
            .json(&serde_json::json!({
                "username": profile.handle,
                "country": profile.country,
                "date_of_birth": profile.date_of_birth,
            }))
            .send()
            .map_err(|e| format!("Could not reach XFChess: {e}"))?;
        if !resp.status().is_success() {
            return Err(resp
                .text()
                .unwrap_or_else(|_| "Profile setup was refused".into()));
        }
        let built: serde_json::Value = resp
            .json()
            .map_err(|e| format!("Unreadable profile transaction: {e}"))?;
        let tx_b64 = built["tx_b64"]
            .as_str()
            .ok_or("The backend sent no profile transaction")?;
        let bytes = general_purpose::STANDARD
            .decode(tx_b64)
            .map_err(|e| format!("Unreadable profile transaction: {e}"))?;
        let mut tx: Transaction = bincode::deserialize(&bytes)
            .map_err(|e| format!("Unreadable profile transaction: {e}"))?;
        // A fresh blockhash buys the person the full validity window to approve.
        let rpc =
            RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::finalized());
        if let Ok(hash) = rpc.get_latest_blockhash() {
            tx.message.recent_blockhash = hash;
        }
        let tx_b64 = general_purpose::STANDARD
            .encode(bincode::serialize(&tx).map_err(|e| format!("serialize: {e}"))?);
        match crate::multiplayer::solana::wallet_signer::sign_and_send_b64(
            rpc_url,
            &tx_b64,
            "Create your XFChess profile",
        ) {
            Ok(_) => return Ok(()),
            Err(error) if attempt < ATTEMPTS && error.to_lowercase().contains("blockhash") => {
                bevy::log::info!(%error, "Profile transaction expired; building a fresh one");
            }
            Err(error) => return Err(error),
        }
    }
    Err("The profile transaction kept expiring; try again".into())
}

#[cfg(not(feature = "solana"))]
fn create_profile(
    _client: &reqwest::blocking::Client,
    _base: &str,
    _token: &str,
    _profile: &ProfileDetails,
) -> Result<(), String> {
    Err("This build cannot create on-chain profiles".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000; // 2027-01-15

    #[test]
    fn a_complete_profile_form_is_accepted() {
        let submission = validate(
            OnboardingStep::Profile,
            " Dragon_99 ",
            "gb",
            "1990-04-02",
            "Me@Example.com",
            NOW,
        );
        assert_eq!(
            submission,
            Ok(Submission {
                profile: Some(ProfileDetails {
                    handle: "Dragon_99".into(),
                    country: "GB".into(),
                    date_of_birth: 639_014_400,
                }),
                email: Some("me@example.com".into()),
            })
        );
    }

    #[test]
    fn bad_fields_are_caught_before_anything_is_sent() {
        let check = |handle, country, dob, email| {
            validate(OnboardingStep::Profile, handle, country, dob, email, NOW).is_err()
        };
        assert!(check("ab", "GB", "1990-01-01", ""));
        assert!(check("has space", "GB", "1990-01-01", ""));
        assert!(check("Dragon", "GBR", "1990-01-01", ""));
        assert!(check("Dragon", "GB", "01/02/1990", ""));
        assert!(check("Dragon", "GB", "2015-01-01", ""));
        assert!(check("Dragon", "GB", "1990-01-01", "not-an-email"));
        assert!(!check("Dragon", "GB", "1990-01-01", ""));
    }

    #[test]
    fn the_email_step_needs_only_an_email() {
        assert_eq!(
            validate(OnboardingStep::Email, "", "", "", "a@b.co", NOW),
            Ok(Submission {
                profile: None,
                email: Some("a@b.co".into()),
            })
        );
        assert!(validate(OnboardingStep::Email, "", "", "", "", NOW).is_err());
    }
}
