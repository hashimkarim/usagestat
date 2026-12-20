//! What makes this computer itself: its machine ID, and a hub's certificate.
use super::{is_machine_id, sha256_hex};
use crate::{paths, storage};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// Lower-case hexadecimal digits from a secure random source.
pub fn random_hex(bytes: usize) -> io::Result<String> {
    let mut random = vec![0_u8; bytes];
    getrandom::getrandom(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// This computer's permanent ID, created the first time it is needed. It is not
/// beside the settings, which people copy between computers.
pub fn machine_id() -> io::Result<String> {
    machine_id_in(
        &paths::data_dir()
            .map_err(io::Error::other)?
            .join("machine-id"),
    )
}

fn machine_id_in(path: &Path) -> io::Result<String> {
    if !path.exists() {
        storage::create_once(path, format!("{}\n", random_hex(16)?).as_bytes())?;
    }
    let id = storage::read_private(path)?.trim().to_string();
    if is_machine_id(&id) {
        Ok(id)
    } else {
        // Never replaced by itself: every hub knows this computer by it.
        Err(io::Error::other(format!(
            "{} does not hold a machine ID",
            path.display()
        )))
    }
}

/// The hub's certificate and key. Peers know the certificate by its `pin`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    certificate: String,
    key: String,
}

impl Identity {
    pub fn file() -> io::Result<PathBuf> {
        Ok(paths::private_state_dir()
            .map_err(io::Error::other)?
            .join("hub-certificate.json"))
    }

    pub fn new(certificate: &[u8], key: &[u8]) -> Self {
        Self {
            certificate: STANDARD.encode(certificate),
            key: STANDARD.encode(key),
        }
    }

    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match storage::read_private(path) {
            Ok(text) => {
                let damaged = || io::Error::other("the file is damaged");
                let identity: Self = serde_json::from_str(&text).map_err(|_| damaged())?;
                if identity.certificate().is_empty() || identity.key().is_empty() {
                    return Err(damaged());
                }
                Ok(Some(identity))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Save a new identity, unless there is one already. Returns the saved one.
    pub fn create(self, path: &Path) -> io::Result<Self> {
        let text = serde_json::to_string(&self).map_err(io::Error::other)?;
        storage::create_once(path, text.as_bytes())?;
        Self::load(path)?.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// DER. Empty if the file is damaged.
    pub fn certificate(&self) -> Vec<u8> {
        STANDARD.decode(&self.certificate).unwrap_or_default()
    }

    /// PKCS #8 DER. Empty if the file is damaged.
    pub fn key(&self) -> Vec<u8> {
        STANDARD.decode(&self.key).unwrap_or_default()
    }

    pub fn pin(&self) -> String {
        pin(&self.certificate())
    }
}

pub fn pin(certificate: &[u8]) -> String {
    sha256_hex(certificate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_id_and_certificate_stay_and_damage_is_not_repaired() {
        let dir = storage::temporary_directory().unwrap();
        let path = dir.path().join("machine-id");
        let id = machine_id_in(&path).unwrap();
        assert!(is_machine_id(&id));
        assert_eq!(machine_id_in(&path).unwrap(), id);
        std::fs::write(&path, "x").unwrap();
        assert!(machine_id_in(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");

        let path = dir.path().join("hub-certificate.json");
        assert!(Identity::load(&path).unwrap().is_none());
        let first = Identity::new(b"one", b"key").create(&path).unwrap();
        let second = Identity::new(b"two", b"key").create(&path).unwrap();
        assert_eq!(first.pin(), second.pin());
        for damage in ["", "{}", r#"{"certificate":"%","key":"a2V5"}"#] {
            std::fs::write(&path, damage).unwrap();
            assert!(Identity::load(&path).is_err(), "{damage}");
        }
    }
}
