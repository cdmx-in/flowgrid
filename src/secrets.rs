//! Secrets at rest: AES-256-GCM under a master key, with what the value is for bound in.

use anyhow::{Context, ensure};
use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub struct Key(RandomizedNonceKey);

/// 64 hexadecimal characters.
fn decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

impl Key {
    fn new(bytes: &[u8]) -> anyhow::Result<Self> {
        Ok(Self(
            RandomizedNonceKey::new(&AES_256_GCM, bytes)
                .map_err(|_| anyhow::anyhow!("unusable master key"))?,
        ))
    }

    /// From `file`, or from `master.key` in the data directory, created on first use.
    pub fn load(data_dir: &Path, file: Option<&Path>) -> anyhow::Result<Self> {
        let path = file.map_or_else(|| data_dir.join("master.key"), Path::to_path_buf);
        if file.is_none() && !path.exists() {
            let mut bytes = [0u8; 32];
            aws_lc_rs::rand::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?
                .write_all(hex.as_bytes())?;
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read the master key {}", path.display()))?;
        let bytes = decode(&text)
            .with_context(|| format!("{}: the master key is 64 hex characters", path.display()))?;
        Self::new(&bytes)
    }

    /// Nonce, ciphertext and tag. `purpose` must be the same to open it again.
    pub fn seal(&self, purpose: &str, plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        let mut data = plain.to_vec();
        let nonce = self
            .0
            .seal_in_place_append_tag(Aad::from(purpose.as_bytes()), &mut data)
            .map_err(|_| anyhow::anyhow!("cannot encrypt"))?;
        let mut out = nonce.as_ref().to_vec();
        out.append(&mut data);
        Ok(out)
    }

    pub fn open(&self, purpose: &str, sealed: &[u8]) -> anyhow::Result<Vec<u8>> {
        ensure!(sealed.len() > NONCE_LEN, "sealed value is too short");
        let (nonce, data) = sealed.split_at(NONCE_LEN);
        let nonce =
            Nonce::try_assume_unique_for_key(nonce).map_err(|_| anyhow::anyhow!("bad nonce"))?;
        let mut data = data.to_vec();
        let plain = self
            .0
            .open_in_place(nonce, Aad::from(purpose.as_bytes()), &mut data)
            .map_err(|_| anyhow::anyhow!("cannot decrypt: wrong master key or altered value"))?;
        Ok(plain.to_vec())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sealed_values_open_only_with_their_key_and_purpose() -> anyhow::Result<()> {
        let key = super::Key::new(&[1; 32])?;
        let sealed = key.seal("a", b"secret")?;
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(key.open("a", &sealed)?, b"secret");
        assert!(key.open("b", &sealed).is_err());
        assert!(super::Key::new(&[2; 32])?.open("a", &sealed).is_err());
        assert_ne!(sealed, key.seal("a", b"secret")?);
        Ok(())
    }
}
