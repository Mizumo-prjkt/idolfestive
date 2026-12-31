use anyhow::{Context, Result, bail};
use idolfestive_core::{constant_time_eq, hmac_sha1_hex};
use serde::Serialize;
use serde_json::value::RawValue;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct SignedRequest {
    pub raw_payload: String,
    pub signature: String,
}

/// Parses KLab's `[..., payload, "hmac_sha1_hex"]` request array without reformatting `payload`.
pub fn parse_signed_request(body: &[u8]) -> Result<SignedRequest> {
    let elements: Vec<Box<RawValue>> =
        serde_json::from_slice(body).context("KLab request body must be a JSON array")?;
    if elements.len() < 2 {
        bail!(
            "KLab request array requires at least 2 elements, got {}",
            elements.len()
        );
    }
    let n = elements.len();
    let raw_payload = elements[n - 2].get().to_string();
    let signature: String = serde_json::from_str(elements[n - 1].get())
        .context("final element of KLab request must be a JSON string signature")?;
    Ok(SignedRequest {
        raw_payload,
        signature,
    })
}

pub fn verify_request_signature(
    request_uri: &str,
    raw_payload: &str,
    signature: &str,
    key: &[u8],
) -> bool {
    let mut msg = Vec::with_capacity(request_uri.len() + 1 + raw_payload.len());
    msg.extend_from_slice(request_uri.as_bytes());
    msg.push(b' ');
    msg.extend_from_slice(raw_payload.as_bytes());
    let expected = hmac_sha1_hex(&msg, key);
    // Security best practice: compare HMAC digests in constant time to prevent
    // timing side channels on signature verification.
    if expected.len() != signature.len() {
        return false;
    }
    let normalized_sig = signature.to_ascii_lowercase();
    constant_time_eq(expected.as_bytes(), normalized_sig.as_bytes())
}

pub fn sign_response_raw(
    request_uri: &str,
    master_version: &str,
    response_type: i32,
    json_body: &str,
    key: &[u8],
) -> String {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let sign_body = format!("{},\"{}\",{},{}", now_ms, master_version, response_type, json_body);
    let mut msg = Vec::with_capacity(request_uri.len() + 1 + sign_body.len());
    msg.extend_from_slice(request_uri.as_bytes());
    msg.push(b' ');
    msg.extend_from_slice(sign_body.as_bytes());
    let sig = hmac_sha1_hex(&msg, key);
    format!("[{},\"{}\"]", sign_body, sig)
}

pub fn sign_response<T: Serialize>(
    request_uri: &str,
    master_version: &str,
    response_type: i32,
    resp: &T,
    key: &[u8],
) -> Result<String> {
    let json_body = serde_json::to_string(resp)?;
    Ok(sign_response_raw(
        request_uri,
        master_version,
        response_type,
        &json_body,
        key,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_envelope_roundtrip_verifies_exactly() {
        let uri = "/login/startup?l=en";
        let payload = r#"{"mask":"AAAA","time_difference":0}"#;
        let key = b"TxQFwgNcKDlesb93";
        let sig = hmac_sha1_hex(format!("{} {}", uri, payload).as_bytes(), key);
        let wire = format!(r#"[{},"{}"]"#, payload, sig);

        let parsed = parse_signed_request(wire.as_bytes()).unwrap();
        assert_eq!(parsed.raw_payload, payload);
        assert!(verify_request_signature(
            uri,
            &parsed.raw_payload,
            &parsed.signature,
            key
        ));
        assert!(verify_request_signature(
            uri,
            &parsed.raw_payload,
            &parsed.signature.to_ascii_uppercase(),
            key
        ));
        assert!(!verify_request_signature(
            uri,
            &parsed.raw_payload,
            "deadbeef",
            key
        ));

        let resp_wire = sign_response_raw(uri, "c18e802129e1e2f0", 0, r#"{"user_id":1}"#, key);
        assert!(resp_wire.starts_with('['));
        assert!(resp_wire.ends_with(']'));
        let resp_arr: Vec<serde_json::Value> = serde_json::from_str(&resp_wire).unwrap();
        assert_eq!(resp_arr.len(), 5);
        assert_eq!(resp_arr[1], "c18e802129e1e2f0");
        assert_eq!(resp_arr[2], 0);
    }
}
