//! The hub this machine has joined. The CLI writes the connection, the daemon
//! uses it and writes the status, so neither overwrites the other.
use super::address::Address;
use super::clients::Access;
use super::sha256_hex;
use crate::{paths, storage};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub hub_id: String,
    pub hub_name: String,
    /// The hub's certificate, for its own port.
    pub pin: String,
    pub addresses: Vec<Address>,
    pub token: String,
    /// What the hub calls this computer.
    pub name: String,
    pub access: BTreeSet<Access>,
    /// Joining again is a new connection, even with the same token.
    pub saved_at: DateTime<Utc>,
    /// Send a last report, then forget this connection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leaving: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    /// `Connection::id` of the connection this describes.
    pub connection: String,
    /// Of the last report sent. Must never go down, also across restarts.
    pub sequence: u64,
    #[serde(default)]
    pub last_success: Option<DateTime<Utc>>,
    /// The address that worked last.
    #[serde(default)]
    pub address: Option<String>,
    /// Since the last success. Fit to show; never holds the token.
    #[serde(default)]
    pub last_error: Option<String>,
}

fn path() -> Result<PathBuf, paths::PathError> {
    Ok(paths::private_state_dir()?.join("hub-connection.json"))
}

fn status_path() -> Result<PathBuf, paths::PathError> {
    Ok(paths::data_dir()?.join("hub-connection-status.json"))
}

fn load<T: serde::de::DeserializeOwned>(path: PathBuf) -> io::Result<Option<T>> {
    match storage::read_private(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Connection {
    pub fn file() -> io::Result<PathBuf> {
        path().map_err(io::Error::other)
    }

    pub fn load() -> io::Result<Option<Self>> {
        load(path().map_err(io::Error::other)?)
    }

    pub fn save(&self) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        storage::write_atomic(&path().map_err(io::Error::other)?, text.as_bytes())
    }

    /// Forget the connection, unless it has been replaced in the meantime.
    pub fn delete(&self) -> io::Result<()> {
        if Self::load()?.is_some_and(|saved| saved.id() == self.id()) {
            std::fs::remove_file(path().map_err(io::Error::other)?)?;
        }
        Ok(())
    }

    /// Names this connection without revealing its token.
    pub fn id(&self) -> String {
        sha256_hex(format!("{}\0{}", self.token, self.saved_at).as_bytes())[..16].to_string()
    }
}

impl ConnectionStatus {
    pub fn load() -> io::Result<Option<Self>> {
        load(status_path().map_err(io::Error::other)?)
    }

    pub fn save(&self) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        storage::write_atomic(&status_path().map_err(io::Error::other)?, text.as_bytes())
    }
}

/// The state of the hub's own port. The daemon writes it for `usagestat hub`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortStatus {
    /// Where the port is open.
    #[serde(default)]
    pub open: Option<std::net::SocketAddr>,
    /// Why it is closed although the hub is in use.
    #[serde(default)]
    pub problem: Option<String>,
}

impl PortStatus {
    fn file() -> io::Result<PathBuf> {
        Ok(paths::data_dir()
            .map_err(io::Error::other)?
            .join("hub-port-status.json"))
    }

    pub fn load() -> io::Result<Option<Self>> {
        load(Self::file()?)
    }

    pub fn save(&self) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        storage::write_atomic(&Self::file()?, text.as_bytes())
    }
}

/// The hub's address without a trailing slash, if a token may be sent to it:
/// HTTPS, or plain HTTP to this computer.
pub fn base_url(text: &str) -> Result<String, &'static str> {
    let url = text.trim().trim_end_matches('/');
    let url = url.strip_suffix("/v1/hub").unwrap_or(url);
    let rest = url
        .strip_prefix("https://")
        .map(|rest| (rest, false))
        .or_else(|| url.strip_prefix("http://").map(|rest| (rest, true)));
    let Some((rest, plain)) = rest else {
        return Err("the address must start with https://");
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || !url.bytes().all(|byte| byte.is_ascii_graphic())
        || url.contains(['@', '?', '#', '\\'])
    {
        return Err("the address must be a plain URL without a user name, query or fragment");
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    if host.is_empty() {
        return Err("the address has no host");
    }
    if plain && !matches!(host, "127.0.0.1" | "::1") {
        return Err("plain http:// is allowed only for 127.0.0.1 and [::1]; use https://");
    }
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_sent_only_over_https_or_to_this_computer() {
        for (given, kept) in [
            ("https://hub.example/", "https://hub.example"),
            (
                " https://hub.example:8443/usage ",
                "https://hub.example:8443/usage",
            ),
            ("https://hub.example/v1/hub/", "https://hub.example"),
            ("http://127.0.0.1:6736", "http://127.0.0.1:6736"),
            ("http://[::1]:6736/", "http://[::1]:6736"),
        ] {
            assert_eq!(base_url(given).as_deref(), Ok(kept));
        }
        for refused in [
            "hub.example",
            "ftp://hub.example",
            "https://",
            "https://:6738",
            "http://hub.example",
            "http://127.0.0.1.example",
            "http://127.0.0.1@hub.example",
            "https://user:secret@hub.example",
            "https://hub.example/?x=1",
            "https://hub.example/#x",
            "http://127.0.0.1\\@hub.example",
            "http://localhost:6736",
            "https://hub.example/a b",
        ] {
            assert!(base_url(refused).is_err(), "{refused}");
        }
    }
}
