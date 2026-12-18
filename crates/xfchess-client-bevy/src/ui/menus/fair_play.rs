//! The player's fair play reviews: games and events of theirs under review or recently
//! decided, with what they were told, and a box to explain or to appeal once.
//!
//! The server decides what is shown (`/fair-play/reviews`); this only fetches it in the
//! background and sends what the player writes.

use std::collections::HashMap;

use bevy::prelude::*;
use serde::Deserialize;

use crate::core::net_task::{Pending, Poll};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReviewMessage {
    pub author: String,
    pub kind: String,
    pub body: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReviewAppeal {
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlayerReview {
    pub subject: String,
    pub title: String,
    /// `under_review` or `decided`.
    pub status: String,
    pub since: i64,
    pub outcome: Option<String>,
    pub can_explain: bool,
    pub can_appeal: bool,
    pub appeal: Option<ReviewAppeal>,
    #[serde(default)]
    pub messages: Vec<ReviewMessage>,
}

impl PlayerReview {
    pub fn under_review(&self) -> bool {
        self.status == "under_review"
    }

    /// The line under the title: where the review stands, in the player's words.
    pub fn state_line(&self) -> String {
        if self.under_review() {
            return "Under review. A person looks at every review; you can explain below."
                .to_string();
        }
        match self.appeal.as_ref().map(|a| a.status.as_str()) {
            Some("open") => "Your appeal is waiting for a person to read it.".to_string(),
            _ => self
                .outcome
                .clone()
                .unwrap_or_else(|| "The review is finished.".to_string()),
        }
    }
}

#[derive(Deserialize)]
struct ReviewsResponse {
    reviews: Vec<PlayerReview>,
}

/// Parses `/fair-play/reviews`.
pub fn parse_reviews(body: &str) -> Result<Vec<PlayerReview>, String> {
    serde_json::from_str::<ReviewsResponse>(body)
        .map(|r| r.reviews)
        .map_err(|e| format!("unreadable reviews: {e}"))
}

/// The player's reviews and what is being sent.
#[derive(Resource, Default)]
pub struct FairPlayInbox {
    pub reviews: Vec<PlayerReview>,
    pub loaded: bool,
    pub error: Option<String>,
    /// What the player is writing, per subject.
    pub drafts: HashMap<String, String>,
    /// A sentence about the last thing sent.
    pub notice: Option<String>,
    fetching: Option<Pending<Result<Vec<PlayerReview>, String>>>,
    sending: Option<Pending<Result<(), String>>>,
    /// The token the reviews were last fetched with; a new sign-in fetches again.
    fetched_for: Option<String>,
}

impl FairPlayInbox {
    pub fn under_review(&self) -> usize {
        self.reviews.iter().filter(|r| r.under_review()).count()
    }

    pub fn busy(&self) -> bool {
        self.fetching.is_some() || self.sending.is_some()
    }

    /// Fetches the player's reviews in the background.
    pub fn refresh(&mut self, token: &str) {
        if self.fetching.is_some() {
            return;
        }
        let base = crate::multiplayer::network::vps::vps_base();
        let token = token.to_string();
        self.fetched_for = Some(token.clone());
        self.fetching = Some(Pending::spawn("fair-play-reviews", move || {
            let response = reqwest::blocking::Client::new()
                .get(format!("{base}/fair-play/reviews"))
                .bearer_auth(token)
                .timeout(std::time::Duration::from_secs(15))
                .send()
                .map_err(|e| format!("could not reach the server: {e}"))?;
            if !response.status().is_success() {
                return Err(format!("the server answered {}", response.status()));
            }
            parse_reviews(&response.text().map_err(|e| e.to_string())?)
        }));
    }

    /// Sends the draft for `subject` as a statement, or as the one appeal.
    pub fn send(&mut self, token: &str, subject: &str, appeal: bool) {
        let Some(text) = self.drafts.get(subject).map(|t| t.trim().to_string()) else {
            return;
        };
        if text.is_empty() || self.sending.is_some() {
            return;
        }
        let base = crate::multiplayer::network::vps::vps_base();
        let token = token.to_string();
        let subject = subject.to_string();
        let path = if appeal { "appeal" } else { "statement" };
        self.notice = None;
        self.sending = Some(Pending::spawn("fair-play-send", move || {
            let response = reqwest::blocking::Client::new()
                .post(format!("{base}/fair-play/{path}"))
                .bearer_auth(token)
                .json(&serde_json::json!({ "subject": subject, "text": text }))
                .timeout(std::time::Duration::from_secs(15))
                .send()
                .map_err(|e| format!("could not reach the server: {e}"))?;
            if response.status().is_success() {
                Ok(())
            } else {
                // The server's refusals are sentences meant for the player.
                Err(response.text().unwrap_or_default())
            }
        }));
    }
}

/// Collects finished requests, and fetches the reviews once after each sign-in.
fn poll_fair_play_inbox(
    mut inbox: ResMut<FairPlayInbox>,
    identity: Option<Res<crate::states::main_menu::PlayerIdentity>>,
) {
    let token = identity.and_then(|i| i.jwt_token.clone());
    if let Some(pending) = &inbox.fetching {
        match pending.poll() {
            Poll::Running => {}
            Poll::Ready(result) => {
                inbox.fetching = None;
                inbox.loaded = true;
                match result {
                    Ok(reviews) => {
                        inbox.reviews = reviews;
                        inbox.error = None;
                    }
                    Err(e) => inbox.error = Some(e),
                }
            }
            Poll::Lost => {
                inbox.fetching = None;
                inbox.error = Some("the request stopped".to_string());
            }
        }
    }
    if let Some(pending) = &inbox.sending {
        match pending.poll() {
            Poll::Running => {}
            Poll::Ready(result) => {
                inbox.sending = None;
                match result {
                    Ok(()) => {
                        inbox.notice = Some("Sent. A person will read it.".to_string());
                        inbox.drafts.clear();
                        if let Some(token) = &token {
                            inbox.refresh(token);
                        }
                    }
                    Err(why) => {
                        inbox.notice = Some(if why.is_empty() {
                            "Could not send that; try again.".to_string()
                        } else {
                            why
                        })
                    }
                }
            }
            Poll::Lost => {
                inbox.sending = None;
                inbox.notice = Some("Could not send that; try again.".to_string());
            }
        }
    }
    if let Some(token) = token {
        if inbox.fetched_for.as_deref() != Some(token.as_str()) {
            inbox.refresh(&token);
        }
    }
}

pub struct FairPlayPlugin;

impl Plugin for FairPlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FairPlayInbox>()
            .add_systems(Update, poll_fair_play_inbox);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{"reviews":[
        {"subject":"game:88","title":"Game 88","status":"under_review","since":5,
         "outcome":null,"can_explain":true,"can_appeal":false,"appeal":null,
         "messages":[{"id":1,"subject":"game:88","wallet":"W","author":"player",
                      "kind":"statement","body":"I study this opening","created_at":6}]},
        {"subject":"event:2","title":"Event: Friday","status":"decided","since":9,
         "outcome":"The review is finished: the result stands as played.",
         "can_explain":false,"can_appeal":true,"appeal":null,"messages":[]}]}"#;

    #[test]
    fn reviews_are_read_from_the_server_and_described_plainly() -> Result<(), String> {
        let reviews = parse_reviews(BODY)?;
        assert_eq!(reviews.len(), 2);
        assert!(reviews[0].under_review());
        assert!(reviews[0].state_line().starts_with("Under review."));
        assert_eq!(reviews[0].messages[0].body, "I study this opening");
        assert_eq!(
            reviews[1].state_line(),
            "The review is finished: the result stands as played."
        );
        let appealed = PlayerReview {
            appeal: Some(ReviewAppeal {
                status: "open".into(),
            }),
            ..reviews[1].clone()
        };
        assert_eq!(
            appealed.state_line(),
            "Your appeal is waiting for a person to read it."
        );
        assert!(parse_reviews("{}").is_err());
        Ok(())
    }

    #[test]
    fn the_inbox_counts_what_is_under_review() -> Result<(), String> {
        let inbox = FairPlayInbox {
            reviews: parse_reviews(BODY)?,
            ..Default::default()
        };
        assert_eq!(inbox.under_review(), 1);
        assert!(!inbox.busy());
        Ok(())
    }
}
