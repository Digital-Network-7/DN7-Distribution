//! Local authenticated encryption for private session and login material.
use crate::store::{BAD, INTERNAL, Result, existing_file};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub(super) struct Vault(LessSafeKey);
impl Vault {
    pub fn load(root: &Path, occupied: bool) -> Result<Self> {
        let path = root.join("session.key");
        let mut bytes = Zeroizing::new([0u8; 32]);
        if !path.try_exists()? {
            if occupied {
                return Err(BAD);
            }
            getrandom::fill(bytes.as_mut()).map_err(|_| INTERNAL)?;
            let mut file = tempfile::NamedTempFile::new_in(root)?;
            file.write_all(bytes.as_ref())?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&path).map_err(|_| INTERNAL)?;
            #[cfg(unix)]
            File::open(root)?.sync_all()?;
        }
        let mut file = existing_file(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if file.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(BAD);
            }
        }
        if file.metadata()?.len() != 32 {
            return Err(BAD);
        }
        file.read_exact(bytes.as_mut())?;
        let key = UnboundKey::new(&AES_256_GCM, bytes.as_ref()).map_err(|_| INTERNAL)?;
        Ok(Self(LessSafeKey::new(key)))
    }

    pub fn seal(&self, context: &str, data: &impl Serialize) -> Result<Vec<u8>> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|_| INTERNAL)?;
        let mut buf = serde_json::to_vec(data).map_err(|_| INTERNAL)?;
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(context.as_bytes()),
                &mut buf,
            )
            .map_err(|_| INTERNAL)?;
        buf.extend(nonce);
        Ok(buf)
    }

    pub fn open<T: DeserializeOwned>(&self, context: &str, buf: Vec<u8>) -> Result<T> {
        let mut buf = Zeroizing::new(buf);
        let n = buf.len().checked_sub(12).ok_or(INTERNAL)?;
        let (body, nonce) = buf.split_at_mut(n);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| INTERNAL)?;
        let raw = self
            .0
            .open_in_place(nonce, Aad::from(context.as_bytes()), body)
            .map_err(|_| INTERNAL)?;
        serde_json::from_slice(raw).map_err(|_| INTERNAL)
    }
}
