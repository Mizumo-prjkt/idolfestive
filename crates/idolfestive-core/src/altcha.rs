use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;

use crate::web_auth::{constant_time_eq, generate_random_token_hex};

type HmacSha256 = Hmac<Sha256>;

pub const ALTCHA_ALGORITHM_SHA256: &str = "SHA-256";
pub const DEFAULT_ALTCHA_MAX_NUMBER: u64 = 50_000;
pub const MIN_ALTCHA_MAX_NUMBER: u64 = 5_000;
pub const MAX_ALTCHA_MAX_NUMBER: u64 = 500_000;
pub const DEFAULT_ALTCHA_TTL_SECS: i64 = 300;
const MAX_ALTCHA_PAYLOAD_BYTES: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AltchaChallenge {
    pub algorithm: String,
    pub challenge: String,
    pub maxnumber: u64,
    pub salt: String,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AltchaPayload {
    pub algorithm: String,
    pub challenge: String,
    pub number: u64,
    pub salt: String,
    pub signature: String,
    #[serde(default)]
    pub took: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AltchaError {
    MissingPayload,
    InvalidEncoding,
    UnsupportedAlgorithm,
    Expired,
    InvalidSignature,
    InvalidSolution,
    AlreadyUsed,
}

impl fmt::Display for AltchaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPayload => {
                write!(f, "Please complete the ALTCHA verification before signing in.")
            }
            Self::InvalidEncoding => {
                write!(f, "Malformed ALTCHA verification payload. Please retry.")
            }
            Self::UnsupportedAlgorithm => {
                write!(f, "Unsupported ALTCHA algorithm.")
            }
            Self::Expired => {
                write!(f, "ALTCHA verification expired. Please verify again.")
            }
            Self::InvalidSignature => {
                write!(f, "Invalid ALTCHA challenge signature. Please refresh and retry.")
            }
            Self::InvalidSolution => {
                write!(f, "ALTCHA proof-of-work verification failed. Please retry.")
            }
            Self::AlreadyUsed => {
                write!(f, "This ALTCHA verification was already used. Please verify again.")
            }
        }
    }
}

impl std::error::Error for AltchaError {}

/// Self-hosted ALTCHA Proof-of-Work issuer and verifier with single-use replay protection.
pub struct AltchaService {
    hmac_key: Vec<u8>,
    /// Tracks consumed `challenge` hashes mapped to their Unix expiry timestamp.
    consumed: Mutex<HashMap<String, i64>>,
}

impl Default for AltchaService {
    fn default() -> Self {
        Self::new_random()
    }
}

impl AltchaService {
    pub fn new_random() -> Self {
        let key_hex = generate_random_token_hex(32);
        Self::with_key(key_hex.into_bytes())
    }

    pub fn with_key(hmac_key: Vec<u8>) -> Self {
        Self {
            hmac_key,
            consumed: Mutex::new(HashMap::new()),
        }
    }

    pub fn create_challenge(&self, max_number: u64, ttl_secs: i64) -> AltchaChallenge {
        let clamped_max = max_number.clamp(MIN_ALTCHA_MAX_NUMBER, MAX_ALTCHA_MAX_NUMBER);
        let ttl = ttl_secs.clamp(30, 3600);
        let expires = chrono::Utc::now().timestamp() + ttl;
        let salt = format!("{}?expires={}", generate_random_token_hex(12), expires);
        let secret_number: u64 = rand::thread_rng().gen_range(0..=clamped_max);
        let challenge = sha256_hex_salted(&salt, secret_number);
        let signature = self.sign_challenge(&challenge);

        AltchaChallenge {
            algorithm: ALTCHA_ALGORITHM_SHA256.to_string(),
            challenge,
            maxnumber: clamped_max,
            salt,
            signature,
        }
    }

    pub fn verify_payload_base64(&self, payload_b64: &str) -> Result<(), AltchaError> {
        let trimmed = payload_b64.trim();
        if trimmed.is_empty() {
            return Err(AltchaError::MissingPayload);
        }
        if trimmed.len() > MAX_ALTCHA_PAYLOAD_BYTES {
            return Err(AltchaError::InvalidEncoding);
        }
        let raw = BASE64
            .decode(trimmed)
            .map_err(|_| AltchaError::InvalidEncoding)?;
        let payload: AltchaPayload =
            serde_json::from_slice(&raw).map_err(|_| AltchaError::InvalidEncoding)?;
        self.verify_payload(&payload)
    }

    pub fn verify_payload(&self, payload: &AltchaPayload) -> Result<(), AltchaError> {
        if !payload.algorithm.eq_ignore_ascii_case(ALTCHA_ALGORITHM_SHA256) {
            return Err(AltchaError::UnsupportedAlgorithm);
        }

        let now = chrono::Utc::now().timestamp();
        let expires = parse_salt_expires(&payload.salt).ok_or(AltchaError::Expired)?;
        if expires < now {
            return Err(AltchaError::Expired);
        }

        // Verify HMAC-SHA256 signature over the challenge hash first.
        let expected_sig = self.sign_challenge(&payload.challenge);
        if !constant_time_eq(expected_sig.as_bytes(), payload.signature.as_bytes()) {
            return Err(AltchaError::InvalidSignature);
        }

        // Verify SHA-256(salt + number) == challenge.
        let expected_challenge = sha256_hex_salted(&payload.salt, payload.number);
        if !constant_time_eq(expected_challenge.as_bytes(), payload.challenge.as_bytes()) {
            return Err(AltchaError::InvalidSolution);
        }

        // Single-use replay protection: reject previously consumed challenges.
        let mut consumed = self.consumed.lock();
        consumed.retain(|_, exp| *exp >= now);
        if consumed.contains_key(&payload.challenge) {
            return Err(AltchaError::AlreadyUsed);
        }
        consumed.insert(payload.challenge.clone(), expires);
        Ok(())
    }

    fn sign_challenge(&self, challenge: &str) -> String {
        let mut mac =
            HmacSha256::new_from_slice(&self.hmac_key).expect("HMAC-SHA256 accepts any key size");
        mac.update(challenge.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }
}

pub fn sha256_hex_salted(salt: &str, number: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(number.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

fn parse_salt_expires(salt: &str) -> Option<i64> {
    let (_, query) = salt.split_once('?')?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "expires"
        {
            return v.parse::<i64>().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve_challenge(ch: &AltchaChallenge) -> Option<AltchaPayload> {
        for n in 0..=ch.maxnumber {
            if sha256_hex_salted(&ch.salt, n) == ch.challenge {
                return Some(AltchaPayload {
                    algorithm: ch.algorithm.clone(),
                    challenge: ch.challenge.clone(),
                    number: n,
                    salt: ch.salt.clone(),
                    signature: ch.signature.clone(),
                    took: Some(1),
                });
            }
        }
        None
    }

    #[test]
    fn altcha_challenge_solves_verifies_and_blocks_replay() {
        let svc = AltchaService::with_key(b"test-secret-key".to_vec());
        let ch = svc.create_challenge(MIN_ALTCHA_MAX_NUMBER, 120);
        let solved = solve_challenge(&ch).expect("solution within maxnumber");
        let b64 = BASE64.encode(serde_json::to_vec(&solved).unwrap());

        assert_eq!(svc.verify_payload_base64(&b64), Ok(()));
        // Second use of the exact same solved payload must be blocked.
        assert_eq!(svc.verify_payload_base64(&b64), Err(AltchaError::AlreadyUsed));
    }

    #[test]
    fn altcha_rejects_wrong_solution_tampered_sig_and_expired_salt() {
        let svc = AltchaService::with_key(b"test-secret-key".to_vec());
        let ch = svc.create_challenge(MIN_ALTCHA_MAX_NUMBER, 120);
        let mut solved = solve_challenge(&ch).unwrap();

        let mut bad_num = solved.clone();
        bad_num.number = bad_num.number.wrapping_add(1);
        assert_eq!(svc.verify_payload(&bad_num), Err(AltchaError::InvalidSolution));

        let mut bad_sig = solved.clone();
        bad_sig.signature = "0".repeat(64);
        assert_eq!(svc.verify_payload(&bad_sig), Err(AltchaError::InvalidSignature));

        let expired_salt = format!("deadbeef?expires={}", chrono::Utc::now().timestamp() - 10);
        let exp_challenge = sha256_hex_salted(&expired_salt, 42);
        let exp_payload = AltchaPayload {
            algorithm: ALTCHA_ALGORITHM_SHA256.to_string(),
            challenge: exp_challenge.clone(),
            number: 42,
            salt: expired_salt,
            signature: svc.sign_challenge(&exp_challenge),
            took: Some(1),
        };
        assert_eq!(svc.verify_payload(&exp_payload), Err(AltchaError::Expired));

        // Original valid solution still passes once.
        solved.took = Some(5);
        assert_eq!(svc.verify_payload(&solved), Ok(()));
    }
}
