//! Who may talk to the hub. Only the CLI writes this file, so a running daemon
//! can never bring back a token that was removed.
use super::{is_machine_name, sha256_hex};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// May read the combined snapshot.
    Read,
    /// May report its own machine's usage.
    Report,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    pub name: String,
    pub role: Role,
    pub added_at: DateTime<Utc>,
    /// SHA-256 of the token. The token itself is shown once and not kept.
    pub(super) token_hash: String,
}

impl Client {
    /// Tells a replaced token from the one before it.
    pub fn token_id(&self) -> &str {
        &self.token_hash[..self.token_hash.len().min(16)]
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Clients {
    pub clients: Vec<Client>,
}

impl Clients {
    /// A missing file means nobody has been added.
    pub fn load(path: &Path) -> io::Result<Self> {
        match crate::storage::read_private(path) {
            Ok(text) => serde_json::from_str(&text).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        crate::storage::write_atomic(path, format!("{text}\n").as_bytes())
    }

    /// Add a client for this new token.
    pub fn add(&mut self, name: &str, role: Role, token: &str) -> Result<(), &'static str> {
        if !is_machine_name(name) {
            return Err(
                "a name has 1 to 64 lower-case letters, digits, '-' or '_', starts with a letter or digit, and is not 'hub'",
            );
        }
        if self.clients.iter().any(|client| client.name == name) {
            return Err("that name already has a token; remove it first");
        }
        self.clients.push(Client {
            name: name.to_string(),
            role,
            added_at: Utc::now(),
            token_hash: sha256_hex(token.as_bytes()),
        });
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.clients.len();
        self.clients.retain(|client| client.name != name);
        self.clients.len() != before
    }

    /// The client holding this token. Takes the same time whichever one it is.
    pub fn authenticate(&self, token: &str) -> Option<&Client> {
        let hash = sha256_hex(token.as_bytes());
        let mut found = None;
        for client in &self.clients {
            let mut difference = usize::from(client.token_hash.len() != hash.len());
            for (a, b) in client.token_hash.bytes().zip(hash.bytes()) {
                difference |= usize::from(a ^ b);
            }
            if std::hint::black_box(difference) == 0 {
                found = Some(client);
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_kept_only_as_hashes_and_stop_working_when_removed() {
        let dir = crate::storage::temporary_directory().unwrap();
        let path = dir.path().join("hub-clients.json");
        let mut clients = Clients::load(&path).unwrap();
        assert!(clients.authenticate("secret-1").is_none());
        clients.add("laptop", Role::Read, "secret-1").unwrap();
        clients.add("agent-1", Role::Report, "secret-2").unwrap();
        assert!(clients.add("laptop", Role::Report, "secret-3").is_err());
        assert!(clients.add("../x", Role::Read, "secret-3").is_err());
        clients.save(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("secret"));

        let mut clients = Clients::load(&path).unwrap();
        assert_eq!(clients.authenticate("secret-1").unwrap().role, Role::Read);
        assert_eq!(clients.authenticate("secret-2").unwrap().name, "agent-1");
        assert!(clients.authenticate("secret-").is_none());
        assert!(clients.authenticate("").is_none());
        assert!(clients.remove("laptop") && !clients.remove("laptop"));
        assert!(clients.authenticate("secret-1").is_none());
    }
}
