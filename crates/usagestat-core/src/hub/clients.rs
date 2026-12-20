//! Who may use this hub: its peers, and the codes that let new ones in. The CLI
//! and the daemon both write this file, always through `Clients::update`.
use super::pairing::{PairError, PairRequest, PeerKind};
use super::{sha256_hex, unique_name};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

const CODE_LIFETIME: Duration = Duration::minutes(10);
/// An old code is named as expired for this long, then it is unknown.
const CODE_MEMORY: Duration = Duration::days(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// May read the combined snapshot.
    Read,
    /// May report its own machine's usage.
    Report,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    /// Its machine ID.
    pub id: String,
    pub name: String,
    pub kind: PeerKind,
    pub access: BTreeSet<Access>,
    pub added_at: DateTime<Utc>,
    /// SHA-256 of the token. Only the peer has the token itself.
    token_hash: String,
}

impl Peer {
    /// Tells a replaced token from the one before it.
    pub fn token_id(&self) -> &str {
        &self.token_hash[..self.token_hash.len().min(16)]
    }

    pub fn may(&self, access: Access) -> bool {
        self.access.contains(&access)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Code {
    secret_hash: String,
    expires_at: DateTime<Utc>,
    access: BTreeSet<Access>,
    /// The owner's choice, instead of the name the peer proposes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used_by: Option<UsedBy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsedBy {
    id: String,
    token_hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Clients {
    pub peers: Vec<Peer>,
    #[serde(default)]
    codes: Vec<Code>,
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

    /// Change what the file holds now, not what a caller read earlier: another
    /// process may have removed a peer since. Saves only if `change` succeeds.
    pub fn update<T, E>(
        path: &Path,
        change: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> io::Result<Result<T, E>> {
        let _lock = crate::storage::wait_for_lock(
            &path.with_extension("lock"),
            std::time::Duration::from_secs(5),
        )?;
        let mut clients = Self::load(path)?;
        let changed = change(&mut clients);
        if changed.is_ok() {
            let now = Utc::now();
            clients.codes.retain(|code| code.known(now));
            let text = serde_json::to_string_pretty(&clients).map_err(io::Error::other)?;
            crate::storage::write_atomic(path, format!("{text}\n").as_bytes())?;
        }
        Ok(changed)
    }

    pub fn add_code(
        &mut self,
        secret: &str,
        access: BTreeSet<Access>,
        name: Option<String>,
        now: DateTime<Utc>,
    ) {
        self.codes.push(Code {
            secret_hash: sha256_hex(secret.as_bytes()),
            expires_at: now + CODE_LIFETIME,
            access,
            name,
            used_by: None,
        });
    }

    pub fn withdraw_code(&mut self, secret: &str) {
        let hash = sha256_hex(secret.as_bytes());
        self.codes.retain(|code| code.secret_hash != hash);
    }

    /// Whether the hub's own port is open: someone may connect, or may join.
    pub fn wanted(&self, now: DateTime<Utc>) -> bool {
        !self.peers.is_empty()
            || self
                .codes
                .iter()
                .any(|code| code.used_by.is_none() && now < code.expires_at)
    }

    /// Whether this is a hub at all. Longer than `wanted`, to explain old codes.
    pub fn in_use(&self, now: DateTime<Utc>) -> bool {
        !self.peers.is_empty() || self.codes.iter().any(|code| code.known(now))
    }

    /// Let a computer in with a code, or say why not. Nothing changes then.
    pub fn pair(
        &mut self,
        request: &PairRequest,
        hub_id: &str,
        hub_name: &str,
        now: DateTime<Utc>,
    ) -> Result<Peer, PairError> {
        let secret = sha256_hex(request.secret.as_bytes());
        let token_hash = sha256_hex(request.token.as_bytes());
        let code = self
            .codes
            .iter_mut()
            .find(|code| code.known(now) && same(&code.secret_hash, &secret))
            .ok_or(PairError::UnknownCode)?;
        let by = UsedBy {
            id: request.peer.id.clone(),
            token_hash: token_hash.clone(),
        };
        if let Some(used_by) = &code.used_by {
            // The answer to the first request was lost. A peer removed since
            // then stays removed.
            return self
                .peers
                .iter()
                .find(|peer| peer.id == by.id && same(&peer.token_hash, &by.token_hash))
                .filter(|_| *used_by == by && now < code.expires_at)
                .cloned()
                .ok_or(PairError::CodeUsed);
        }
        if now >= code.expires_at {
            return Err(PairError::CodeExpired);
        }
        if request.peer.id == hub_id {
            return Err(PairError::SameMachine);
        }
        let access: BTreeSet<Access> = request.access.intersection(&code.access).copied().collect();
        if access.is_empty() {
            return Err(PairError::AccessDenied);
        }
        let known = self.peers.iter().position(|peer| peer.id == by.id);
        let earlier = known.map(|index| self.peers.remove(index));
        let wanted = code
            .name
            .clone()
            .or_else(|| earlier.as_ref().map(|peer| peer.name.clone()))
            .unwrap_or_else(|| request.peer.name.clone());
        let name = unique_name(&wanted, |name| {
            name == hub_name || self.peers.iter().any(|peer| peer.name == name)
        });
        code.used_by = Some(by);
        let peer = Peer {
            id: request.peer.id.clone(),
            name,
            kind: request.peer.kind,
            access,
            added_at: now,
            token_hash,
        };
        self.peers.push(peer.clone());
        Ok(peer)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.peers.len();
        self.peers.retain(|peer| peer.name != name);
        self.peers.len() != before
    }

    /// The peer holding this token. Takes the same time whichever one it is.
    pub fn authenticate(&self, token: &str) -> Option<&Peer> {
        let hash = sha256_hex(token.as_bytes());
        let mut found = None;
        for peer in &self.peers {
            if same(&peer.token_hash, &hash) {
                found = Some(peer);
            }
        }
        found
    }
}

impl Code {
    fn known(&self, now: DateTime<Utc>) -> bool {
        now < self.expires_at + CODE_MEMORY
    }
}

/// Compare two hashes without showing by the time taken where they differ.
fn same(a: &str, b: &str) -> bool {
    let mut difference = usize::from(a.len() != b.len());
    for (a, b) in a.bytes().zip(b.bytes()) {
        difference |= usize::from(a ^ b);
    }
    std::hint::black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::pairing::PeerInfo;

    const HUB: &str = "ffffffffffffffffffffffffffffffff";

    fn request(secret: &str, token: &str, id: &str, name: &str) -> PairRequest {
        PairRequest::new(
            secret.into(),
            token.into(),
            PeerInfo {
                id: id.repeat(32),
                name: name.into(),
                kind: PeerKind::Backend,
            },
            BTreeSet::from([Access::Read, Access::Report]),
        )
    }

    fn both() -> BTreeSet<Access> {
        BTreeSet::from([Access::Read, Access::Report])
    }

    #[test]
    fn a_code_lets_one_computer_in_once() {
        let now = Utc::now();
        let mut clients = Clients::default();
        assert!(!clients.wanted(now) && !clients.in_use(now));
        clients.add_code("s1", both(), None, now);
        assert!(clients.wanted(now));
        let laptop = request("s1", "t1", "a", "laptop");
        let mut pair = |request: &PairRequest, now| clients.pair(request, HUB, "desktop", now);

        assert_eq!(
            pair(&request("s2", "t1", "a", "laptop"), now),
            Err(PairError::UnknownCode)
        );
        assert_eq!(
            pair(&request("s1", "t1", "f", "copy"), now),
            Err(PairError::SameMachine)
        );
        let peer = pair(&laptop, now).unwrap();
        assert_eq!(peer.name, "laptop");
        // A lost answer: the same request again. Anyone else is too late.
        assert_eq!(pair(&laptop, now), Ok(peer));
        assert_eq!(
            pair(&request("s1", "t2", "a", "laptop"), now),
            Err(PairError::CodeUsed)
        );
        assert_eq!(
            pair(&request("s1", "t1", "b", "other"), now),
            Err(PairError::CodeUsed)
        );
        let later = now + CODE_LIFETIME;
        assert_eq!(pair(&laptop, later), Err(PairError::CodeUsed));

        assert!(clients.remove("laptop") && !clients.remove("laptop"));
        assert_eq!(
            clients.pair(&laptop, HUB, "desktop", now),
            Err(PairError::CodeUsed),
            "a repeat does not bring a removed computer back"
        );
        assert!(clients.authenticate("t1").is_none());
        assert!(!clients.wanted(now) && clients.in_use(now));
        assert!(!clients.in_use(now + CODE_LIFETIME + CODE_MEMORY));
    }

    #[test]
    fn an_old_code_is_named_as_such_for_a_day() {
        let now = Utc::now();
        let mut clients = Clients::default();
        clients.add_code("s1", both(), None, now);
        let laptop = request("s1", "t1", "a", "laptop");
        let mut at = |now| clients.pair(&laptop, HUB, "desktop", now).unwrap_err();
        assert_eq!(at(now + CODE_LIFETIME), PairError::CodeExpired);
        assert_eq!(
            at(now + CODE_LIFETIME + CODE_MEMORY),
            PairError::UnknownCode
        );
        assert!(!clients.wanted(now + CODE_LIFETIME));
    }

    #[test]
    fn pairing_again_replaces_the_token_and_keeps_the_name() {
        let now = Utc::now();
        let mut clients = Clients::default();
        for secret in ["s1", "s2", "s3", "s4", "s5"] {
            let name = (secret == "s5").then(|| "chosen".to_string());
            clients.add_code(secret, both(), name, now);
        }
        let mut pair = |secret, token, id, name| {
            clients
                .pair(&request(secret, token, id, name), HUB, "desktop", now)
                .unwrap()
                .name
        };
        assert_eq!(pair("s1", "t1", "a", "laptop"), "laptop");
        assert_eq!(pair("s2", "t2", "b", "laptop"), "laptop-2");
        assert_eq!(pair("s3", "t3", "c", "desktop"), "desktop-2");
        assert_eq!(pair("s4", "t4", "b", "renamed"), "laptop-2");
        assert_eq!(pair("s5", "t5", "a", "laptop"), "chosen");
        assert_eq!(clients.peers.len(), 3);
        assert!(clients.authenticate("t1").is_none() && clients.authenticate("t2").is_none());
        assert_eq!(clients.authenticate("t4").unwrap().name, "laptop-2");
    }

    #[test]
    fn a_code_grants_no_more_than_it_allows() {
        let now = Utc::now();
        let mut clients = Clients::default();
        clients.add_code("s1", BTreeSet::from([Access::Read]), None, now);
        let mut wants = request("s1", "t1", "a", "agent");
        wants.access = BTreeSet::from([Access::Report]);
        assert_eq!(
            clients.pair(&wants, HUB, "desktop", now),
            Err(PairError::AccessDenied)
        );
        wants.access = both();
        let peer = clients.pair(&wants, HUB, "desktop", now).unwrap();
        assert!(peer.may(Access::Read) && !peer.may(Access::Report));
    }

    #[test]
    fn writers_at_the_same_time_keep_each_others_changes_and_one_wins_a_code() {
        let dir = crate::storage::temporary_directory().unwrap();
        let path = dir.path().join("hub-clients.json");
        let now = Utc::now();
        Clients::update(&path, |clients| {
            clients.add_code("s1", both(), None, now);
            clients.add_code("old", both(), None, now);
            clients.pair(&request("old", "t0", "e", "old"), HUB, "desktop", now)
        })
        .unwrap()
        .unwrap();
        let winners: usize = std::thread::scope(|scope| {
            let removal = scope.spawn(|| {
                Clients::update(&path, |clients| {
                    clients.remove("old").then_some(()).ok_or(())
                })
            });
            let pairs: Vec<_> = ["a", "b", "c", "d"]
                .into_iter()
                .map(|id| {
                    let path = &path;
                    scope.spawn(move || {
                        let request = request("s1", id, id, "laptop");
                        Clients::update(path, |c| c.pair(&request, HUB, "desktop", now)).unwrap()
                    })
                })
                .collect();
            removal.join().unwrap().unwrap().unwrap();
            pairs
                .into_iter()
                .map(|thread| usize::from(thread.join().unwrap().is_ok()))
                .sum()
        });
        assert_eq!(winners, 1);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("s1") && !text.contains("\"t0\""));
        let clients = Clients::load(&path).unwrap();
        assert_eq!(clients.peers.len(), 1);
        assert_eq!(clients.peers[0].name, "laptop");
    }
}
