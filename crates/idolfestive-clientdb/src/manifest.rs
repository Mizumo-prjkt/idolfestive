use anyhow::{Context, Result, bail};
use idolfestive_core::HwdKeyset;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileReference {
    pub version: String,
    pub name: String,
    pub sha: String,
    pub encrypted_sha: String,
    pub size: usize,
}

impl FileReference {
    pub fn derive_keyset(&self, base: HwdKeyset) -> Result<HwdKeyset> {
        base.derive_from_sha1_hex(&self.sha)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub header_sha1: [u8; 20],
    pub version: String,
    pub lang: String,
    pub files: Vec<FileReference>,
}

/// KLab's custom 4-byte integer encoding (bits 0..7 in b[0], bit 7 shifts b[1] by 7, etc.).
pub fn decode_klab_uint(b: [u8; 4]) -> usize {
    let mut f = (b[3] as usize) << 8;
    f = (f + b[2] as usize) << 8;
    f = (f + b[1] as usize) << 7;
    f + b[0] as usize
}

pub fn encode_klab_uint(mut i: usize) -> [u8; 4] {
    let mut b = [0u8; 4];
    b[0] = ((i & 0xff) as u8) | 0x80;
    i = i.saturating_sub(b[0] as usize);
    b[1] = ((i >> 7) & 0xff) as u8;
    i = (i >> 7).saturating_sub(b[1] as usize);
    b[2] = ((i >> 8) & 0xff) as u8;
    b[3] = ((i >> 16) & 0xff) as u8;
    b
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            bail!(
                "manifest truncated at offset {} (needed {} bytes, len {})",
                self.pos,
                n,
                self.data.len()
            );
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_prefix_string(&mut self) -> Result<String> {
        let len = self.read_u8()? as usize;
        let bytes = self.read_exact(len)?;
        String::from_utf8(bytes.to_vec()).context("non-UTF8 string in manifest")
    }
}

impl Manifest {
    pub fn from_file(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)
            .with_context(|| format!("failed to read manifest {}", path.display()))?;
        Self::parse(&bytes)
            .with_context(|| format!("failed to parse manifest {}", path.display()))
    }

    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 21 {
            bail!("manifest too short: {} bytes", data.len());
        }
        let mut cur = Cursor::new(data);
        let mut header_sha1 = [0u8; 20];
        header_sha1.copy_from_slice(cur.read_exact(20)?);

        let version = cur.read_prefix_string()?;
        let lang = cur.read_prefix_string()?;
        let file_count = cur.read_u8()? as usize;

        let mut files = Vec::with_capacity(file_count);
        for _ in 0..file_count {
            let name = cur.read_prefix_string()?;
            let sha = cur.read_prefix_string()?;
            files.push(FileReference {
                version: version.clone(),
                name,
                sha,
                encrypted_sha: String::new(),
                size: 0,
            });
        }

        for file in &mut files {
            let enc_sha = cur.read_exact(20)?;
            let sz_bytes = cur.read_exact(4)?;
            file.encrypted_sha = hex::encode(enc_sha);
            file.size = decode_klab_uint([sz_bytes[0], sz_bytes[1], sz_bytes[2], sz_bytes[3]]);
        }

        Ok(Self {
            header_sha1,
            version,
            lang,
            files,
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut body = Vec::with_capacity(1024);
        write_prefix_string(&mut body, &self.version)?;
        write_prefix_string(&mut body, &self.lang)?;
        body.push(u8::try_from(self.files.len()).context("too many files in manifest")?);

        for f in &self.files {
            write_prefix_string(&mut body, &f.name)?;
            write_prefix_string(&mut body, &f.sha)?;
        }

        for f in &self.files {
            let sha_bytes = hex::decode(&f.encrypted_sha)
                .with_context(|| format!("invalid encrypted_sha hex '{}'", f.encrypted_sha))?;
            if sha_bytes.len() != 20 {
                bail!("encrypted_sha must be 20 bytes, got {}", sha_bytes.len());
            }
            body.extend_from_slice(&sha_bytes);
            body.extend_from_slice(&encode_klab_uint(f.size));
        }

        let digest = Sha1::digest(&body);
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(&digest);
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn read_version_fast(path: &Path) -> Result<String> {
        let bytes = fs::read(path)
            .with_context(|| format!("failed to read manifest {}", path.display()))?;
        if bytes.len() < 21 {
            bail!("manifest {} too short ({} bytes)", path.display(), bytes.len());
        }
        let len = bytes[20] as usize;
        if bytes.len() < 21 + len {
            bail!("manifest {} version truncated", path.display());
        }
        Ok(String::from_utf8(bytes[21..21 + len].to_vec())?)
    }
}

fn write_prefix_string(buf: &mut Vec<u8>, s: &str) -> Result<()> {
    let len = u8::try_from(s.len()).context("manifest string exceeds 255 bytes")?;
    buf.push(len);
    buf.extend_from_slice(s.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn real_gl_manifest_roundtrips_bit_for_bit() {
        let path = std::env::var_os("IDOLFESTIVE_TEST_DATA_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .join("assets/db/gl/masterdata_a_en");
        if !path.exists() {
            return;
        }
        let raw = fs::read(&path).unwrap();
        let parsed = Manifest::parse(&raw).unwrap();
        assert_eq!(parsed.lang, "en");
        assert!(!parsed.files.is_empty());
        assert_eq!(parsed.version, Manifest::read_version_fast(&path).unwrap());

        let reserialized = parsed.to_bytes().unwrap();
        assert_eq!(
            reserialized, raw,
            "manifest binary serialization must match real masterdata_a_en byte-for-byte"
        );
    }
}
