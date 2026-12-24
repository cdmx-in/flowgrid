//! Secrets at rest: AES-256-GCM under a master key, with what the value is for bound in.

use anyhow::{Context, ensure};
use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use aws_lc_rs::hmac;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// The master key: for sealing secrets, and, derived from it, for the keyed hashes of
/// [`Key::tag`].
pub struct Key(RandomizedNonceKey, hmac::Key);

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
        // Its own key, so that no hash says anything about what seals.
        let master = hmac::Key::new(hmac::HMAC_SHA256, bytes);
        let tags = hmac::sign(&master, b"flowgrid keyed hashes");
        Ok(Self(
            RandomizedNonceKey::new(&AES_256_GCM, bytes)
                .map_err(|_| anyhow::anyhow!("unusable master key"))?,
            hmac::Key::new(hmac::HMAC_SHA256, tags.as_ref()),
        ))
    }

    /// A keyed hash of `data`, 64 hex characters: tells equal things apart from unequal ones
    /// in the database, and says nothing about them to whoever has no key.
    pub fn tag(&self, data: &[u8]) -> String {
        let tag = hmac::sign(&self.1, data);
        tag.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Stops the start of a data directory that has a database but no master key. `load` would
    /// make a new key without a word, and every sealed secret in the database (webhook secrets,
    /// SSO and Jenkins credentials, the GitHub App key) could never be opened again. Whoever
    /// restored a database without its key is told, instead of finding out one feature at a time.
    pub fn check_not_lost(data_dir: &Path, file: Option<&Path>) -> anyhow::Result<()> {
        // ponytail: the database file name is also in `db::Db::open`.
        ensure!(
            file.is_some()
                || data_dir.join("master.key").exists()
                || !data_dir.join("flowgrid.db").exists(),
            "{} has a database but no master.key: the secrets sealed in it cannot be opened without \
             the key. Restore master.key from the backup, or point FLOWGRID_MASTER_KEY_FILE at it. \
             To start with new secrets on purpose, make a key first: `openssl rand -hex 32 > master.key`, mode 0600",
            data_dir.display()
        );
        Ok(())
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
    fn a_database_without_its_key_is_not_started_with_a_new_one() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(format!("key-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let check = |file: Option<&std::path::Path>| super::Key::check_not_lost(&dir, file);
        // A first start: nothing yet, and the key is made.
        check(None)?;
        // A database and no key: a restore that forgot it.
        std::fs::write(dir.join("flowgrid.db"), b"")?;
        let error = check(None).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("no master.key"), "{error}");
        // The key named on purpose is read, or its absence is the error of `load`.
        check(Some(&dir.join("elsewhere.key")))?;
        // The key is there: an ordinary restart.
        std::fs::write(dir.join("master.key"), b"")?;
        check(None)?;
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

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
