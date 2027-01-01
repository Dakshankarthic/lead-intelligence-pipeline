use chrono::Utc;
use sha2::{Digest, Sha256};

use crate::models::{InboundPayload, RawRecord};

/// Collapses consecutive whitespace and trims leading/trailing spaces.
pub fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalizes an optional text field, returning `None` if empty after trimming.
pub fn normalize_optional(input: Option<&str>) -> Option<String> {
    input.map(normalize_whitespace).filter(|s| !s.is_empty())
}

/// Computes a deterministic lowercase SHA-256 hex fingerprint over normalized fields.
pub fn compute_content_hash(
    source: &str,
    raw_text: &str,
    company_hint: Option<&str>,
    address: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source.trim().to_lowercase().as_bytes());
    hasher.update(b"|");
    hasher.update(raw_text.to_lowercase().as_bytes());
    hasher.update(b"|");
    hasher.update(company_hint.unwrap_or("").to_lowercase().as_bytes());
    hasher.update(b"|");
    hasher.update(address.unwrap_or("").to_lowercase().as_bytes());
    hex::encode(hasher.finalize())
}

/// Converts a raw inbound payload into a normalized `RawRecord`, or `None` if `raw_text` is missing.
pub fn build_raw_record(source: &str, payload: InboundPayload) -> Option<RawRecord> {
    let raw_text = normalize_optional(payload.raw_text.as_deref())?;
    let company_hint = normalize_optional(payload.company_hint.as_deref());
    let address = normalize_optional(payload.address.as_deref());
    let content_hash = compute_content_hash(
        source,
        &raw_text,
        company_hint.as_deref(),
        address.as_deref(),
    );

    let record_id = normalize_optional(payload.record_id.as_deref())
        .unwrap_or_else(|| format!("{}-{}", source, &content_hash[..12]));

    Some(RawRecord {
        record_id,
        source: source.to_string(),
        raw_text,
        company_hint,
        address,
        content_hash,
        fetched_at: Utc::now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_hash_ignores_extra_whitespace_and_case() {
        let h1 = compute_content_hash(
            "permits",
            "Bakery Renovation $50k",
            Some("Joe's Bakery Ltd."),
            Some("120 King St W"),
        );
        let h2 = compute_content_hash(
            "PERMITS",
            "bakery renovation $50k",
            Some("joe's bakery ltd."),
            Some("120 king st w"),
        );
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 64);
    }

    #[test]
    fn whitespace_collapses_cleanly() {
        assert_eq!(
            normalize_whitespace("  Joe's   Bakery\t\nLtd. "),
            "Joe's Bakery Ltd."
        );
    }
}
