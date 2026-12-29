//! Wallets shown by their primary `.skr` name, resolved by the backend
//! (`GET /api/skr/{wallet}`).
//!
//! UI code calls these every frame: they never block, and until an answer
//! arrives (or if none does) they give the short address. A name is always
//! followed by the short address, because a name alone does not identify who is
//! being paid or played.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const REFRESH_AFTER: Duration = Duration::from_secs(600);
const RETRY_AFTER: Duration = Duration::from_secs(60);

struct Entry {
    name: Option<String>,
    ask_again: Instant,
}

static NAMES: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Default::default);

#[derive(serde::Deserialize)]
struct SkrNameResponse {
    name: Option<String>,
}

/// `alice.skr (Ab12…cd34)`, or `Ab12…cd34` when there is no name.
pub fn wallet_label(wallet: &str) -> String {
    label_with(primary_name(wallet).as_deref(), wallet)
}

fn label_with(name: Option<&str>, wallet: &str) -> String {
    match name {
        Some(name) => format!("{name} ({})", short_address(wallet)),
        None => short_address(wallet),
    }
}

/// The first and last four characters of an address.
fn short_address(wallet: &str) -> String {
    let chars: Vec<char> = wallet.chars().collect();
    if chars.len() <= 9 {
        return wallet.to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// The cached name, asking the backend in the background when it is due.
fn primary_name(wallet: &str) -> Option<String> {
    // Anything but a base58 public key is not worth a request, nor safe in a URL.
    if !(32..=44).contains(&wallet.len()) || !wallet.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let mut names = NAMES.lock().ok()?;
    let now = Instant::now();
    let known = match names.get(wallet) {
        Some(entry) if entry.ask_again > now => return entry.name.clone(),
        Some(entry) => entry.name.clone(),
        None => None,
    };
    // Recorded before the request, so the next frames do not start another.
    names.insert(
        wallet.to_string(),
        Entry {
            name: known.clone(),
            ask_again: now + RETRY_AFTER,
        },
    );
    let wallet = wallet.to_string();
    crate::core::net_task::spawn_detached("skr", move || {
        let Ok(name) = fetch(&wallet) else {
            return;
        };
        if let Ok(mut names) = NAMES.lock() {
            names.insert(
                wallet,
                Entry {
                    name,
                    ask_again: Instant::now() + REFRESH_AFTER,
                },
            );
        }
    });
    known
}

fn fetch(wallet: &str) -> Result<Option<String>, String> {
    let url = format!("{}/api/skr/{wallet}", super::vps_base());
    let response: SkrNameResponse = super::client_fast()?
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(reqwest::blocking::Response::json)
        .map_err(|e| format!("skr name: {e}"))?;
    Ok(response.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALLET: &str = "2c43Cag8oYcLKdSDKde9dj632LpejDAXB6DF32z9Ef7P";

    #[test]
    fn a_name_keeps_the_short_address_beside_it() {
        assert_eq!(
            label_with(Some("beeman.skr"), WALLET),
            "beeman.skr (2c43…Ef7P)"
        );
        assert_eq!(label_with(None, WALLET), "2c43…Ef7P");
        assert_eq!(label_with(None, "abc"), "abc");
    }
}
