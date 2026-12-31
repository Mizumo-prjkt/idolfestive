use anyhow::{Result, anyhow, bail};
use argon2::password_hash::{SaltString, rand_core::{OsRng, RngCore}};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use std::fs;
use std::path::Path;

pub const DEFAULT_ADMIN_USERNAME: &str = "admin";
pub const MIN_ADMIN_PASSWORD_LEN: usize = 8;
pub const LOCAL_IPC_TOKEN_FILE: &str = "runtime_ipc.token";

fn argon2id_instance() -> Result<Argon2<'static>> {
    // OWASP-aligned Argon2id v0x13 parameters: 19 MiB memory, 2 iterations, 1 lane.
    let params = Params::new(19 * 1024, 2, 1, None)
        .map_err(|e| anyhow!("invalid Argon2id parameters: {}", e))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hashes a password with Argon2id (v0x13) and a cryptographically random OS salt,
/// returning a standard PHC string (`$argon2id$v=19$...`).
pub fn hash_password_argon2id(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = argon2id_instance()?;
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("Argon2id hashing failed: {}", e))?;
    Ok(hash.to_string())
}

/// Returns true only if `stored` is a well-formed Argon2id PHC hash.
/// Plaintext strings and legacy bcrypt hashes return false.
pub fn is_argon2id_hash(stored: &str) -> bool {
    let trimmed = stored.trim();
    trimmed.starts_with("$argon2id$") && PasswordHash::new(trimmed).is_ok()
}

/// Verifies `password` against an Argon2id PHC hash in constant time.
pub fn verify_argon2id_password(password: &str, stored_hash: &str) -> bool {
    let trimmed = stored_hash.trim();
    if !trimmed.starts_with("$argon2id$") {
        return false;
    }
    let Ok(parsed) = PasswordHash::new(trimmed) else {
        return false;
    };
    let Ok(argon2) = argon2id_instance() else {
        return false;
    };
    argon2.verify_password(password.as_bytes(), &parsed).is_ok()
}

/// Validates Web Admin username and password policy before hashing.
pub fn validate_web_admin_credentials(username: &str, password: &str) -> Result<String> {
    let clean_user = username.trim();
    if clean_user.is_empty() {
        bail!("Admin username cannot be empty");
    }
    if clean_user.len() > 64 {
        bail!("Admin username must be 64 characters or fewer");
    }
    if clean_user.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("Admin username cannot contain spaces or control characters");
    }
    if password.len() < MIN_ADMIN_PASSWORD_LEN {
        bail!(
            "Admin password must be at least {} characters long",
            MIN_ADMIN_PASSWORD_LEN
        );
    }
    Ok(clean_user.to_string())
}

/// Generates a cryptographically random hex token of `byte_len` bytes (`byte_len * 2` hex chars).
pub fn generate_random_token_hex(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Constant-time byte comparison for session tokens and IPC headers.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Writes an ephemeral per-boot loopback IPC token for the local desktop GUI (`0600` on Unix).
pub fn write_local_ipc_token(workspace_root: &Path, token: &str) -> Result<()> {
    let path = workspace_root.join(LOCAL_IPC_TOKEN_FILE);
    fs::write(&path, token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Reads the local desktop GUI IPC token written by the running `idolfestive` process.
pub fn read_local_ipc_token(workspace_root: &Path) -> Option<String> {
    let path = workspace_root.join(LOCAL_IPC_TOKEN_FILE);
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_hash_and_verify_roundtrip() {
        let hash = hash_password_argon2id("SifasAdmin!2026").expect("hash");
        assert!(hash.starts_with("$argon2id$v=19$"));
        assert!(is_argon2id_hash(&hash));
        assert!(verify_argon2id_password("SifasAdmin!2026", &hash));
        assert!(!verify_argon2id_password("wrong-password", &hash));
        assert!(!is_argon2id_hash("plaintext-password"));
        assert!(!is_argon2id_hash("$2b$10$legacybcrypthashvaluehere"));
    }

    #[test]
    fn validates_admin_credentials_policy() {
        assert!(validate_web_admin_credentials("", "longpassword").is_err());
        assert!(validate_web_admin_credentials("bad user", "longpassword").is_err());
        assert!(validate_web_admin_credentials("admin", "short").is_err());
        assert_eq!(
            validate_web_admin_credentials("  admin  ", "strong-pass-123").unwrap(),
            "admin"
        );
    }

    #[test]
    fn constant_time_eq_checks_exact_bytes() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }
}
