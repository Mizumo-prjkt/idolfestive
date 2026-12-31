use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

pub const BRIDGE_ALTCHA_ALGORITHM_SHA256: &str = "SHA-256";
pub const DEFAULT_BRIDGE_ALTCHA_MAX_NUMBER: u64 = 25_000;
pub const MIN_BRIDGE_ALTCHA_MAX_NUMBER: u64 = 5_000;
pub const MAX_BRIDGE_ALTCHA_MAX_NUMBER: u64 = 500_000;
pub const DEFAULT_BRIDGE_ALTCHA_TTL_SECS: i64 = 300;
const MAX_ALTCHA_PAYLOAD_BYTES: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeAltchaChallenge {
    pub algorithm: String,
    pub challenge: String,
    pub maxnumber: u64,
    pub salt: String,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeAltchaPayload {
    pub algorithm: String,
    pub challenge: String,
    pub number: u64,
    pub salt: String,
    pub signature: String,
    #[serde(default)]
    pub took: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeAltchaError {
    MissingPayload,
    InvalidEncoding,
    UnsupportedAlgorithm,
    Expired,
    InvalidSignature,
    InvalidSolution,
    AlreadyUsed,
}

impl fmt::Display for BridgeAltchaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPayload => {
                write!(f, "Complete the ALTCHA verification in /_bridge/ first.")
            }
            Self::InvalidEncoding => {
                write!(f, "Malformed ALTCHA payload. Reload /_bridge/ and retry.")
            }
            Self::UnsupportedAlgorithm => write!(f, "Unsupported ALTCHA algorithm."),
            Self::Expired => write!(f, "ALTCHA verification expired. Please verify again."),
            Self::InvalidSignature => {
                write!(f, "Invalid ALTCHA challenge signature. Please retry.")
            }
            Self::InvalidSolution => {
                write!(f, "ALTCHA proof-of-work verification failed. Please retry.")
            }
            Self::AlreadyUsed => {
                write!(f, "ALTCHA verification was already used. Please retry.")
            }
        }
    }
}

impl std::error::Error for BridgeAltchaError {}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    rand::thread_rng().fill(buf.as_mut_slice());
    hex::encode(buf)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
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

/// Self-hosted ALTCHA Proof-of-Work issuer and single-use verifier for the local Bridge Switcher.
pub struct BridgeAltchaService {
    hmac_key: Vec<u8>,
    consumed: Mutex<HashMap<String, i64>>,
}

impl Default for BridgeAltchaService {
    fn default() -> Self {
        Self::new_random()
    }
}

impl BridgeAltchaService {
    pub fn new_random() -> Self {
        Self::with_key(random_hex(32).into_bytes())
    }

    pub fn with_key(hmac_key: Vec<u8>) -> Self {
        Self {
            hmac_key,
            consumed: Mutex::new(HashMap::new()),
        }
    }

    pub fn create_challenge(&self, max_number: u64, ttl_secs: i64) -> BridgeAltchaChallenge {
        let clamped_max = max_number.clamp(
            MIN_BRIDGE_ALTCHA_MAX_NUMBER,
            MAX_BRIDGE_ALTCHA_MAX_NUMBER,
        );
        let ttl = ttl_secs.clamp(30, 3600);
        let expires = unix_now_secs() + ttl;
        let salt = format!("{}?expires={}", random_hex(12), expires);
        let secret_number: u64 = rand::thread_rng().gen_range(0..=clamped_max);
        let challenge = sha256_hex_salted(&salt, secret_number);
        let signature = self.sign_challenge(&challenge);

        BridgeAltchaChallenge {
            algorithm: BRIDGE_ALTCHA_ALGORITHM_SHA256.to_string(),
            challenge,
            maxnumber: clamped_max,
            salt,
            signature,
        }
    }

    pub fn verify_payload_base64(&self, payload_b64: &str) -> Result<(), BridgeAltchaError> {
        let trimmed = payload_b64.trim();
        if trimmed.is_empty() {
            return Err(BridgeAltchaError::MissingPayload);
        }
        if trimmed.len() > MAX_ALTCHA_PAYLOAD_BYTES {
            return Err(BridgeAltchaError::InvalidEncoding);
        }
        let raw = BASE64
            .decode(trimmed)
            .map_err(|_| BridgeAltchaError::InvalidEncoding)?;
        let payload: BridgeAltchaPayload =
            serde_json::from_slice(&raw).map_err(|_| BridgeAltchaError::InvalidEncoding)?;
        self.verify_payload(&payload)
    }

    pub fn verify_payload(&self, payload: &BridgeAltchaPayload) -> Result<(), BridgeAltchaError> {
        if !payload
            .algorithm
            .eq_ignore_ascii_case(BRIDGE_ALTCHA_ALGORITHM_SHA256)
        {
            return Err(BridgeAltchaError::UnsupportedAlgorithm);
        }

        let now = unix_now_secs();
        let expires = parse_salt_expires(&payload.salt).ok_or(BridgeAltchaError::Expired)?;
        if expires < now {
            return Err(BridgeAltchaError::Expired);
        }

        // Security best practice: verify HMAC-SHA256 signature and PoW hash in constant time.
        let expected_sig = self.sign_challenge(&payload.challenge);
        if !constant_time_eq(expected_sig.as_bytes(), payload.signature.as_bytes()) {
            return Err(BridgeAltchaError::InvalidSignature);
        }

        let expected_challenge = sha256_hex_salted(&payload.salt, payload.number);
        if !constant_time_eq(expected_challenge.as_bytes(), payload.challenge.as_bytes()) {
            return Err(BridgeAltchaError::InvalidSolution);
        }

        // Single-use replay protection: reject previously consumed challenges.
        let mut consumed = self.consumed.lock();
        consumed.retain(|_, exp| *exp >= now);
        if consumed.contains_key(&payload.challenge) {
            return Err(BridgeAltchaError::AlreadyUsed);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(ch: &BridgeAltchaChallenge) -> BridgeAltchaPayload {
        for n in 0..=ch.maxnumber {
            if sha256_hex_salted(&ch.salt, n) == ch.challenge {
                return BridgeAltchaPayload {
                    algorithm: ch.algorithm.clone(),
                    challenge: ch.challenge.clone(),
                    number: n,
                    salt: ch.salt.clone(),
                    signature: ch.signature.clone(),
                    took: Some(1),
                };
            }
        }
        panic!("expected valid solution within maxnumber");
    }

    #[test]
    fn bridge_altcha_solves_verifies_and_blocks_replay() {
        let svc = BridgeAltchaService::with_key(b"bridge-test-key".to_vec());
        let ch = svc.create_challenge(MIN_BRIDGE_ALTCHA_MAX_NUMBER, 120);
        let solved = solve(&ch);
        let b64 = BASE64.encode(serde_json::to_vec(&solved).unwrap());

        assert_eq!(svc.verify_payload_base64(&b64), Ok(()));
        assert_eq!(
            svc.verify_payload_base64(&b64),
            Err(BridgeAltchaError::AlreadyUsed)
        );
    }
}
