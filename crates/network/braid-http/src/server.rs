use crate::protocol::constants::status;
use std::time::Duration;

pub const HTTP_HISTORY: &str = "application/http-history";

pub const DEFAULT_HEARTBEAT_SECS: u64 = 20;

/// The head of a `209 Multiresponse`. Every subscription endpoint builds its response
/// from this, so they all speak the same protocol.
#[derive(Debug, Clone)]
pub struct SubscriptionResponse {
    pub status: u16,
    /// The mode granted, as [`subscribe_mode`] returned it. A server must echo it.
    pub mode: &'static str,
    pub heartbeat_interval: Duration,
}

impl SubscriptionResponse {
    #[must_use]
    pub fn new(mode: &'static str) -> Self {
        Self::with_heartbeat_secs(mode, DEFAULT_HEARTBEAT_SECS)
    }

    #[must_use]
    pub fn with_heartbeat_secs(mode: &'static str, secs: u64) -> Self {
        Self {
            status: status::SUBSCRIPTION,
            mode,
            heartbeat_interval: Duration::from_secs(secs),
        }
    }

    #[must_use]
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Content-Type", HTTP_HISTORY.to_string()),
            ("Subscribe", self.mode.to_string()),
            ("Cache-Control", "no-store".to_string()),
            ("Vary", "Subscribe, Parents, Version".to_string()),
            // Ask proxies to forward each update as it arrives: the standard header,
            // and the one nginx understands.
            ("Incremental", "?1".to_string()),
            ("X-Accel-Buffering", "no".to_string()),
            ("Heartbeats", self.heartbeat_interval.as_secs().to_string()),
        ]
    }
}

/// The subscription mode a request asks for, or `None` for an ordinary GET.
pub fn subscribe_mode<'a>(lookup: impl Fn(&str) -> Option<&'a str>) -> Option<&'static str> {
    lookup("subscribe")
        .and_then(|v| crate::protocol::headers::subscribe_mode(v).ok().flatten())
        .or_else(|| {
            lookup("prefer")
                .is_some_and(|v| v.to_ascii_lowercase().contains("subscribe"))
                .then_some("true")
        })
}

#[must_use]
pub fn resume_from<'a>(lookup: impl Fn(&str) -> Option<&'a str>) -> Vec<crate::types::Version> {
    lookup("parents")
        .and_then(|v| crate::protocol::parse_version_header(v).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given<'a>(
        pairs: &'a [(&'static str, &'static str)],
    ) -> impl Fn(&str) -> Option<&'static str> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
    }

    #[test]
    fn subscription_response_is_209_with_http_history() {
        let res = SubscriptionResponse::new("stream");
        assert_eq!(res.status, 209);
        let hs = res.headers();
        assert!(hs.contains(&("Subscribe", "stream".to_string())));
        assert!(hs.contains(&("Content-Type", HTTP_HISTORY.to_string())));
        assert!(hs.iter().any(|(k, _)| *k == "Heartbeats"));
        // The old server advertised multipart; nothing may reintroduce it.
        assert!(!hs.iter().any(|(_, v)| v.contains("multipart")));
    }

    #[test]
    fn every_subscribe_spelling_is_accepted_and_echoed() {
        for (pairs, echoed) in [
            (&[("subscribe", "stream")][..], "stream"),
            (&[("subscribe", "long-poll, stream")][..], "stream"),
            (&[("subscribe", "stream;q=1, long-poll")][..], "stream"),
            (&[("subscribe", "?1")][..], "?1"),
            (&[("subscribe", "true")][..], "true"),
            (&[("subscribe", "keep-alive")][..], "keep-alive"),
            (&[("prefer", "subscribe")][..], "true"),
            (&[("prefer", "wait=10, subscribe")][..], "true"),
        ] {
            assert_eq!(subscribe_mode(given(pairs)), Some(echoed), "{pairs:?}");
        }
    }

    #[test]
    fn whatever_opens_a_subscription_also_passes_the_header_parser() -> crate::Result<()> {
        // The endpoints check the mode, then parse all Braid headers: `keep-alive` used
        // to pass the first and fail the second, answering 400.
        for value in ["stream", "?1", "true", "keep-alive"] {
            let mut headers = http::HeaderMap::new();
            headers.insert("subscribe", http::HeaderValue::from_static(value));
            assert!(crate::client::BraidHeaders::from_header_map(&headers)?.subscribe);
        }
        Ok(())
    }

    #[test]
    fn a_plain_get_is_not_a_subscribe() {
        for pairs in [
            &[][..],
            &[("accept", "application/json")][..],
            &[("subscribe", "false")][..],
            &[("subscribe", "?0")][..],
            &[("subscribe", "long-poll")][..],
            &[("subscribe", "webhook;to=\"https://example.com/stream\"")][..],
            &[("subscribe", "(")][..],
        ] {
            assert_eq!(subscribe_mode(given(pairs)), None, "{pairs:?}");
        }
    }

    #[test]
    fn resume_from_reads_the_parents_header() {
        let versions = resume_from(given(&[("parents", "\"7\"")]));
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].to_string(), "7");
    }

    #[test]
    fn no_parents_header_means_replay_everything() {
        assert!(resume_from(given(&[])).is_empty());
        assert!(resume_from(given(&[("parents", "")])).is_empty());
    }

    #[test]
    fn multiple_parents_are_all_returned() {
        let versions = resume_from(given(&[("parents", "\"3\", \"7\"")]));
        assert_eq!(versions.len(), 2);
    }

    #[test]
    fn an_unrecognised_parent_is_the_servers_problem_not_a_parse_error() {
        // Versions are opaque; replay from the start when a well-formed version is unknown.
        assert_eq!(resume_from(given(&[("parents", "\"nonsense\"")])).len(), 1);
    }
}
