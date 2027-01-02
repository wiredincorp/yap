//! yap-mcp: an optional server for the Model Context Protocol, over standard
//! input and output. An agent the user chose starts it, sees what yap is
//! doing, and suggests changes; yap changes only with the user's permission.
//!
//! It is another client of the engine's pipe, like the app, and does no audio
//! work in the engine. It opens a port on this PC only when the user starts
//! `yap-mcp serve` (see [`remote`]). It connects to the internet only when the
//! user lets web apps in (see [`online`]), or starts `serve` with `--events`
//! (see [`notify`]).
//! See `docs/MCP.md`.

pub mod apply;
pub mod chain;
pub mod dialog;
pub mod engine;
pub mod events;
pub mod levels;
pub mod notify;
pub mod online;
pub mod permission;
pub mod plugins;
pub mod remote;
pub mod reverse;
pub mod server;
pub mod setup;
pub mod store;
pub mod window;

use sha2::{Digest, Sha256};

/// The first `length` hex digits of a hash.
pub(crate) fn short_hash(bytes: &[u8], length: usize) -> String {
    let hash = Sha256::digest(bytes);
    let mut out: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    out.truncate(length);
    out
}

/// An ID nobody can guess or run into twice.
pub(crate) fn new_id(prefix: &str) -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut seed = Vec::new();
    for _ in 0..4 {
        // Each has fresh keys from the system's random source.
        seed.extend(RandomState::new().build_hasher().finish().to_le_bytes());
    }
    format!("{prefix}-{}", short_hash(&seed, 12))
}

pub(crate) fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A time as ISO 8601 in UTC.
pub fn iso(seconds: u64) -> String {
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Days to a date, by eras of 400 years that begin in March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day = z.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let (d, m) = (
        of_year - (153 * month + 2) / 5 + 1,
        if month < 10 { month + 3 } else { month - 9 },
    );
    let y = year + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// JSON with its keys in order, so that equal values are equal text.
pub(crate) fn canonical(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            let parts: Vec<_> = keys
                .into_iter()
                .map(|k| format!("{}:{}", serde_json::json!(k), canonical(&map[k])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(list) => {
            format!(
                "[{}]",
                list.iter().map(canonical).collect::<Vec<_>>().join(",")
            )
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times_and_canonical_json_are_right() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_798_287_759), "2026-12-26T12:22:39Z");
        let a: serde_json::Value =
            serde_json::from_str(r#"{"b":[1,{"d":2,"c":3}],"a":"x"}"#).unwrap();
        assert_eq!(canonical(&a), r#"{"a":"x","b":[1,{"c":3,"d":2}]}"#);
        assert_ne!(new_id("x"), new_id("x"));
        assert_eq!(canonical(&json!([])), "[]");
    }
}
