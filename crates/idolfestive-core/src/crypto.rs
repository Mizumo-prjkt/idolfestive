use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use rand::RngCore;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::pss::BlindedSigningKey;
use rsa::signature::{RandomizedSigner, SignatureEncoding};
use rsa::traits::PublicKeyParts;
use rsa::{Oaep, Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey};
use serde::Serialize;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::SERVER_EVENT_RECEIVER_KEY_HEX;

type HmacSha1 = Hmac<Sha1>;
type HmacSha256 = Hmac<Sha256>;

pub fn hmac_sha1_hex(plain: &[u8], key: &[u8]) -> String {
    let mut mac = HmacSha1::new_from_slice(key).expect("HMAC-SHA1 accepts any key length");
    mac.update(plain);
    hex::encode(mac.finalize().into_bytes())
}

pub fn hmac_sha256_hex(plain: &[u8], key: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 accepts any key length");
    mac.update(plain);
    hex::encode(mac.finalize().into_bytes())
}

pub fn xor_bytes(a: &[u8], b: &[u8]) -> Vec<u8> {
    a.iter().zip(b.iter()).map(|(x, y)| x ^ y).collect()
}

pub fn random_key_32() -> Vec<u8> {
    let mut key = vec![0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    key
}

/// 3-LCG stream XOR cipher compatible with KLab / gohwdecrypt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HwdKeyset {
    pub key1: u32,
    pub key2: u32,
    pub key3: u32,
}

impl HwdKeyset {
    pub const CLIENT_DB_SPEC: Self = Self {
        key1: 0x49e6_6da3,
        key2: 0x59e1_e89a,
        key3: 0x24eb_b207,
    };

    pub fn derive_from_sha1_hex(&self, sha1_hex: &str) -> Result<Self> {
        if sha1_hex.len() < 24 {
            bail!("sha1 hex too short for keyset derivation: '{}'", sha1_hex);
        }
        let k1 = u32::from_str_radix(&sha1_hex[0..8], 16)?;
        let k2 = u32::from_str_radix(&sha1_hex[8..16], 16)?;
        let k3 = u32::from_str_radix(&sha1_hex[16..24], 16)?;
        Ok(Self {
            key1: self.key1 ^ k1,
            key2: self.key2 ^ k2,
            key3: self.key3 ^ k3,
        })
    }

    pub fn apply_buffer(&mut self, buf: &mut [u8]) {
        let mut mul1 = self.key1;
        let mut mul2 = self.key2;
        let mut mul_static = self.key3;

        for byte in buf.iter_mut() {
            let k1 = mul1 >> 24;
            let k2 = mul2 >> 24;
            let k3 = mul_static >> 24;
            *byte ^= (k1 ^ k2 ^ k3) as u8;

            mul1 = mul1.wrapping_mul(0x343FD).wrapping_add(0x269EC3);
            mul2 = mul2.wrapping_mul(0x343FD).wrapping_add(0x269EC3);
            mul_static = mul_static.wrapping_mul(0x343FD).wrapping_add(0x269EC3);
        }

        self.key1 = mul1;
        self.key2 = mul2;
        self.key3 = mul_static;
    }
}

/// Summary returned when generating a fresh user-owned RSA keypair.
#[derive(Debug, Clone, Serialize)]
pub struct RsaKeyPairGenerationReport {
    pub private_key_path: PathBuf,
    pub public_key_path: PathBuf,
    pub private_key_backup: Option<PathBuf>,
    pub public_key_backup: Option<PathBuf>,
    pub bits: usize,
    pub public_key_xml_sha1: String,
    pub public_key_xml_len: usize,
}

/// Pre-parsed RSA keypair loaded once at startup so login requests avoid per-request PEM I/O.
#[derive(Debug, Clone)]
pub struct RsaKeys {
    private_key: RsaPrivateKey,
    public_key: RsaPublicKey,
}

impl RsaKeys {
    /// Generates a new user-owned RSA keypair (1024-bit default matches KLab's exact XML size
    /// for in-place `global-metadata.dat` patching; 2048-bit is also supported) and saves
    /// PKCS#8 `privatekey.pem` (0600 on Unix) + SPKI `publickey.pem` atomically.
    /// Existing regular files are backed up with a timestamp suffix; existing symlinks are
    /// replaced without modifying their target (keeping read-only reference keys untouched).
    pub fn generate_and_save(
        private_pem_path: &Path,
        public_pem_path: &Path,
        bits: usize,
    ) -> Result<RsaKeyPairGenerationReport> {
        if bits != 1024 && bits != 2048 {
            bail!(
                "unsupported RSA key size {} bits (supported: 1024 for exact KLab in-place parity, or 2048)",
                bits
            );
        }

        let mut rng = rand::thread_rng();
        let private_key = RsaPrivateKey::new(&mut rng, bits)
            .with_context(|| format!("failed to generate {}-bit RSA private key", bits))?;
        let public_key = RsaPublicKey::from(&private_key);

        let priv_pem = private_key
            .to_pkcs8_pem(LineEnding::LF)
            .context("failed to encode RSA private key as PKCS#8 PEM")?;
        let pub_pem = public_key
            .to_public_key_pem(LineEnding::LF)
            .context("failed to encode RSA public key as SPKI PEM")?;

        let private_key_backup = backup_or_unlink_existing(private_pem_path)?;
        let public_key_backup = backup_or_unlink_existing(public_pem_path)?;

        write_pem_atomic(private_pem_path, priv_pem.as_bytes(), true)?;
        write_pem_atomic(public_pem_path, pub_pem.as_bytes(), false)?;

        let xml = format_rsa_public_key_xml(&public_key);
        let public_key_xml_sha1 = hex::encode(Sha1::digest(xml.as_bytes()));

        Ok(RsaKeyPairGenerationReport {
            private_key_path: private_pem_path.to_path_buf(),
            public_key_path: public_pem_path.to_path_buf(),
            private_key_backup,
            public_key_backup,
            bits,
            public_key_xml_sha1,
            public_key_xml_len: xml.len(),
        })
    }

    pub fn load(private_pem_path: &Path, public_pem_path: &Path) -> Result<Self> {
        let priv_pem = fs::read_to_string(private_pem_path).with_context(|| {
            format!("failed to read private key {}", private_pem_path.display())
        })?;
        let pub_pem = fs::read_to_string(public_pem_path).with_context(|| {
            format!("failed to read public key {}", public_pem_path.display())
        })?;

        let private_key = RsaPrivateKey::from_pkcs8_pem(&priv_pem)
            .with_context(|| format!("failed to parse PKCS#8 PEM {}", private_pem_path.display()))?;
        let public_key = RsaPublicKey::from_public_key_pem(&pub_pem)
            .with_context(|| format!("failed to parse SPKI PEM {}", public_pem_path.display()))?;

        Ok(Self {
            private_key,
            public_key,
        })
    }

    pub fn public_key_xml(&self) -> String {
        format_rsa_public_key_xml(&self.public_key)
    }

    pub fn public_key_xml_sha1(&self) -> String {
        let xml = self.public_key_xml();
        hex::encode(Sha1::digest(xml.as_bytes()))
    }

    pub fn public_key_xml_from_pem(public_pem_path: &Path) -> Result<String> {
        let pub_pem = fs::read_to_string(public_pem_path).with_context(|| {
            format!("failed to read public key {}", public_pem_path.display())
        })?;
        let public_key = RsaPublicKey::from_public_key_pem(&pub_pem)
            .with_context(|| format!("failed to parse SPKI PEM {}", public_pem_path.display()))?;
        Ok(format_rsa_public_key_xml(&public_key))
    }

    pub fn public_key_xml_sha1_from_pem(public_pem_path: &Path) -> Result<String> {
        let xml = Self::public_key_xml_from_pem(public_pem_path)?;
        Ok(hex::encode(Sha1::digest(xml.as_bytes())))
    }

    pub fn decrypt_oaep_sha1(&self, cipher_text: &[u8]) -> Result<Vec<u8>> {
        let padding = Oaep::new::<Sha1>();
        self.private_key
            .decrypt(padding, cipher_text)
            .context("RSA OAEP-SHA1 decryption failed")
    }

    pub fn encrypt_oaep_sha1(&self, plain_text: &[u8]) -> Result<Vec<u8>> {
        let padding = Oaep::new::<Sha1>();
        let mut rng = rand::thread_rng();
        self.public_key
            .encrypt(&mut rng, padding, plain_text)
            .context("RSA OAEP-SHA1 encryption failed")
    }

    pub fn encrypt_pkcs1v15(&self, plain_text: &[u8]) -> Result<Vec<u8>> {
        let mut rng = rand::thread_rng();
        self.public_key
            .encrypt(&mut rng, Pkcs1v15Encrypt, plain_text)
            .context("RSA PKCS1v15 encryption failed")
    }

    pub fn decrypt_pkcs1v15(&self, cipher_text: &[u8]) -> Result<Vec<u8>> {
        self.private_key
            .decrypt(Pkcs1v15Encrypt, cipher_text)
            .context("RSA PKCS1v15 decryption failed")
    }

    pub fn sign_pss_sha1(&self, data: &[u8]) -> Vec<u8> {
        let signing_key = BlindedSigningKey::<Sha1>::new(self.private_key.clone());
        let mut rng = rand::thread_rng();
        signing_key.sign_with_rng(&mut rng, data).to_vec()
    }

    /// Derives a deterministic 256-bit HMAC key bound to this server's private RSA key
    /// for authenticating local Private Exchange receipts and client billing sessions.
    pub fn derive_billing_hmac_key(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(b"idolfestive-private-billing-v1:");
        if let Ok(der) = self.private_key.to_pkcs8_der() {
            hasher.update(der.as_bytes());
        } else {
            hasher.update(self.public_key.n().to_bytes_be());
            hasher.update(self.public_key.e().to_bytes_be());
        }
        let digest = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        out
    }

    pub fn encode_authorization_key(&self, mask_b64: &str, auth_key: &[u8]) -> Result<String> {
        let mask = BASE64
            .decode(mask_b64)
            .context("invalid base64 mask in startup request")?;
        let random_bytes = self.decrypt_oaep_sha1(&mask)?;
        let xored = xor_bytes(&random_bytes, auth_key);
        Ok(BASE64.encode(xored))
    }

    pub fn encode_session_key(&self, mask_b64: &str, session_key: &[u8]) -> Result<String> {
        let mask = BASE64
            .decode(mask_b64)
            .context("invalid base64 mask in login request")?;
        let random_bytes = self.decrypt_oaep_sha1(&mask)?;
        let receiver_key = hex::decode(SERVER_EVENT_RECEIVER_KEY_HEX)?;
        let step1 = xor_bytes(&random_bytes, session_key);
        let step2 = xor_bytes(&step1, &receiver_key);
        Ok(BASE64.encode(step2))
    }
}

fn backup_or_unlink_existing(path: &Path) -> Result<Option<PathBuf>> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if meta.file_type().is_symlink() {
        fs::remove_file(path)
            .with_context(|| format!("failed to replace symlink {}", path.display()))?;
        return Ok(None);
    }
    let ts = chrono::Utc::now().timestamp();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("key.pem");
    let backup_path = path.with_file_name(format!("{}.bak.{}", file_name, ts));
    fs::copy(path, &backup_path).with_context(|| {
        format!(
            "failed to back up {} to {}",
            path.display(),
            backup_path.display()
        )
    })?;
    Ok(Some(backup_path))
}

fn write_pem_atomic(path: &Path, bytes: &[u8], owner_only: bool) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = path.with_extension(format!("pem.tmp.{}", std::process::id()));
    fs::write(&tmp_path, bytes)
        .with_context(|| format!("failed to write temporary key file {}", tmp_path.display()))?;
    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = owner_only;
    fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

fn format_rsa_public_key_xml(public_key: &RsaPublicKey) -> String {
    let mod_b64 = BASE64.encode(public_key.n().to_bytes_be());
    let exp_b64 = BASE64.encode(public_key.e().to_bytes_be());
    format!(
        "<RSAKeyValue><Modulus>{}</Modulus><Exponent>{}</Exponent></RSAKeyValue>",
        mod_b64, exp_b64
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn rsa_keys_generate_and_save_roundtrip_and_permissions() {
        let dir = std::env::temp_dir().join(format!(
            "idolfestive_rsa_gen_test_{}_{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let priv_path = dir.join("privatekey.pem");
        let pub_path = dir.join("publickey.pem");

        let report = RsaKeys::generate_and_save(&priv_path, &pub_path, 1024)
            .expect("generate 1024-bit keypair");
        assert_eq!(report.bits, 1024);
        assert_eq!(report.public_key_xml_sha1.len(), 40);
        assert!(report.private_key_backup.is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&priv_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = RsaKeys::load(&priv_path, &pub_path).expect("reload generated keys");
        assert_eq!(loaded.public_key_xml_sha1(), report.public_key_xml_sha1);
        let client_random = [0x5Au8; 32];
        let mask_b64 = BASE64.encode(loaded.encrypt_oaep_sha1(&client_random).unwrap());
        let auth_key = [0x33u8; 32];
        let encoded = loaded
            .encode_authorization_key(&mask_b64, &auth_key)
            .unwrap();
        let recovered = xor_bytes(&BASE64.decode(encoded).unwrap(), &client_random);
        assert_eq!(recovered, auth_key);

        // Second generation backs up existing regular files cleanly.
        let report2 = RsaKeys::generate_and_save(&priv_path, &pub_path, 1024)
            .expect("regenerate keypair with backup");
        assert!(report2.private_key_backup.as_ref().is_some_and(|p| p.exists()));
        assert!(report2.public_key_backup.as_ref().is_some_and(|p| p.exists()));
        assert_ne!(report2.public_key_xml_sha1, report.public_key_xml_sha1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hwd_keyset_roundtrip_is_involutive() {
        let base = HwdKeyset::CLIENT_DB_SPEC;
        let mut enc_ks = base
            .derive_from_sha1_hex("e46fcaf6e74f2f50aa0e65858650e6497b469386")
            .unwrap();
        let mut dec_ks = enc_ks;

        let original = b"SQLite format 3\0idolfestive-rust-test-payload";
        let mut buf = original.to_vec();
        enc_ks.apply_buffer(&mut buf);
        assert_ne!(&buf[..], &original[..]);
        dec_ks.apply_buffer(&mut buf);
        assert_eq!(&buf[..], &original[..]);
    }

    #[test]
    fn rsa_keys_load_real_reference_pem_and_roundtrip_mask() {
        let ref_root = std::env::var_os("IDOLFESTIVE_TEST_DATA_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let priv_path = ref_root.join("privatekey.pem");
        let pub_path = ref_root.join("publickey.pem");
        if !priv_path.exists() {
            return;
        }
        let keys = RsaKeys::load(&priv_path, &pub_path).expect("load real PEM keys");
        let client_random = [0x42u8; 32];
        let mask_bytes = keys.encrypt_oaep_sha1(&client_random).unwrap();
        let mask_b64 = BASE64.encode(mask_bytes);

        let session_key = [0x11u8; 32];
        let encoded = keys.encode_session_key(&mask_b64, &session_key).unwrap();
        let decoded = BASE64.decode(encoded).unwrap();
        let receiver_key = hex::decode(SERVER_EVENT_RECEIVER_KEY_HEX).unwrap();
        let recovered = xor_bytes(&xor_bytes(&decoded, &client_random), &receiver_key);
        assert_eq!(recovered, session_key);
    }
}
