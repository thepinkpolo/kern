use chrono::{SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Current UTC timestamp in RFC 3339 format with second precision.
///
/// Fixed-width UTC timestamps sort lexicographically, which keeps SQLite
/// ordering predictable across platforms.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Current UTC timestamp in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// RFC 3339 UTC timestamp `seconds` from now (negative values go to the past).
pub fn timestamp_after_seconds(seconds: i64) -> String {
    let ts = Utc::now() + chrono::Duration::seconds(seconds);
    ts.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// RFC 3339 UTC timestamp `days` before now.
pub fn timestamp_days_ago(days: u32) -> String {
    timestamp_after_seconds(-(days as i64) * 86_400)
}

/// Parse an RFC 3339 timestamp, returning `None` when invalid.
pub fn parse_timestamp(value: &str) -> Option<chrono::DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Generate a short, prefixed, URL-safe identifier such as `kn_3f9a1c2b7d4e`.
pub fn new_id(prefix: &str) -> String {
    let raw = Uuid::new_v4().simple().to_string();
    format!("{prefix}_{}", &raw[..12])
}

/// Lowercase SHA-256 hex digest of arbitrary bytes.
pub fn sha256_hex(bytes: impl AsRef<[u8]>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes.as_ref());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_prefix_and_expected_length() {
        let id = new_id("task");
        assert!(id.starts_with("task_"));
        assert_eq!(id.len(), 5 + 12);
        assert_ne!(id, new_id("task"));
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn timestamp_arithmetic_round_trips() {
        let past = timestamp_days_ago(7);
        let parsed = parse_timestamp(&past).unwrap();
        let age = Utc::now().signed_duration_since(parsed).num_days();
        assert!((6..=7).contains(&age));
    }

    #[test]
    fn timestamps_are_utc_rfc3339() {
        let ts = now_rfc3339();
        assert!(ts.ends_with('Z'));
        assert_eq!(ts.len(), 20);
    }
}
