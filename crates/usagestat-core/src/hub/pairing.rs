//! Joining a hub: the code a person pastes, and the request and answer behind it.
//! No type that holds a secret or token can be printed with `{:?}`.
use super::address::Address;
use super::{Access, is_lower_hex, is_machine_id, is_machine_name};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const PAIR_SCHEMA: &str = "usagestat.hub-pair.v1";
pub const PAIRED_SCHEMA: &str = "usagestat.hub-paired.v1";
const MAX_ADDRESSES: usize = 16;

#[derive(Serialize, Deserialize)]
pub struct PairingCode {
    v: u64,
    pub secret: String,
    pub pin: String,
    pub addresses: Vec<Address>,
}

impl PairingCode {
    pub const PREFIX: &str = "usagestat-pair:";

    pub fn new(secret: String, pin: String, addresses: Vec<Address>) -> Self {
        Self {
            v: 1,
            secret,
            pin,
            addresses,
        }
    }

    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).expect("a code is plain JSON");
        format!("{}{}", Self::PREFIX, URL_SAFE_NO_PAD.encode(json))
    }

    /// Read a pasted code. An error never repeats what was pasted.
    pub fn decode(text: &str) -> Result<Self, &'static str> {
        let text: String = text.split_whitespace().collect();
        let invalid = "this is not a complete pairing code; copy all of it, from `usagestat-pair:` to the end";
        let json = text
            .strip_prefix(Self::PREFIX)
            .and_then(|body| URL_SAFE_NO_PAD.decode(body.trim_end_matches('=')).ok())
            .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
            .ok_or(invalid)?;
        if json["v"].as_u64().is_some_and(|version| version != 1) {
            return Err("this code is from a newer usagestat; update usagestat on this computer");
        }
        let code: Self = serde_json::from_value(json).map_err(|_| invalid)?;
        if code.secret.len() != 32
            || !is_lower_hex(&code.secret)
            || !is_pin(&code.pin)
            || !valid_addresses(&code.addresses)
        {
            return Err(invalid);
        }
        Ok(code)
    }
}

pub fn is_pin(pin: &str) -> bool {
    pin.len() == 64 && is_lower_hex(pin)
}

/// Addresses from another computer, before any token is sent to one.
pub fn valid_addresses(addresses: &[Address]) -> bool {
    (1..=MAX_ADDRESSES).contains(&addresses.len()) && addresses.iter().all(Address::is_valid)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerKind {
    Backend,
    Bar,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInfo {
    pub id: String,
    pub name: String,
    pub kind: PeerKind,
}

#[derive(Serialize, Deserialize)]
pub struct PairRequest {
    schema: String,
    pub secret: String,
    pub token: String,
    pub peer: PeerInfo,
    pub access: BTreeSet<Access>,
}

impl PairRequest {
    pub fn new(secret: String, token: String, peer: PeerInfo, access: BTreeSet<Access>) -> Self {
        Self {
            schema: PAIR_SCHEMA.into(),
            secret,
            token,
            peer,
            access,
        }
    }

    pub fn parse(body: &[u8]) -> Result<Self, PairError> {
        // The parser's own message can quote the secret, so it is dropped here.
        serde_json::from_slice::<Self>(body)
            .ok()
            .filter(|request| {
                request.schema == PAIR_SCHEMA
                    && request.secret.len() == 32
                    && is_lower_hex(&request.secret)
                    && request.token.len() == 64
                    && is_lower_hex(&request.token)
                    && is_machine_id(&request.peer.id)
                    && is_machine_name(&request.peer.name)
            })
            .ok_or(PairError::Invalid)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub addresses: Vec<Address>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairAnswer {
    schema: String,
    pub hub: HubInfo,
    /// What the hub calls this computer.
    pub name: String,
    pub access: BTreeSet<Access>,
}

impl PairAnswer {
    pub fn new(hub: HubInfo, name: String, access: BTreeSet<Access>) -> Self {
        Self {
            schema: PAIRED_SCHEMA.into(),
            hub,
            name,
            access,
        }
    }

    pub fn parse(body: serde_json::Value) -> Result<Self, &'static str> {
        serde_json::from_value::<Self>(body)
            .ok()
            .filter(|answer| {
                answer.schema == PAIRED_SCHEMA
                    && is_machine_id(&answer.hub.id)
                    && valid_addresses(&answer.hub.addresses)
            })
            .ok_or("the hub's answer was not understood; update the older of the two usagestat versions")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairError {
    Invalid,
    UnknownCode,
    CodeUsed,
    CodeExpired,
    AccessDenied,
    SameMachine,
}

impl PairError {
    pub fn answer(self) -> (u16, &'static str) {
        match self {
            Self::Invalid => (400, "invalid_pairing"),
            Self::UnknownCode => (401, "invalid_code"),
            Self::CodeUsed => (409, "code_used"),
            Self::CodeExpired => (410, "code_expired"),
            Self::AccessDenied => (403, "access_denied"),
            Self::SameMachine => (409, "same_machine"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../specs/remote-hub/fixtures/pairing.json"
        ))
        .unwrap()
    }

    #[test]
    fn the_fixture_is_what_this_version_reads_and_writes() {
        let fixture = fixture();
        let text = fixture["code"].as_str().unwrap();
        let code = PairingCode::decode(text).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(json!(code), fixture["content"]);
        assert_eq!(code.encode(), text);
        let wrapped = format!("  {}\r\n  {}\n", &text[..40], &text[40..]);
        assert!(PairingCode::decode(&wrapped).is_ok());
        let request = PairRequest::parse(fixture["request"].to_string().as_bytes());
        assert_eq!(json!(request.ok().unwrap()), fixture["request"]);
        let answer = PairAnswer::parse(fixture["answer"].clone()).unwrap();
        assert_eq!(json!(answer), fixture["answer"]);
    }

    #[test]
    fn bad_codes_are_refused_without_repeating_them() {
        let code = |change: &dyn Fn(&mut Value)| {
            let mut content = fixture()["content"].clone();
            change(&mut content);
            format!(
                "{}{}",
                PairingCode::PREFIX,
                URL_SAFE_NO_PAD.encode(content.to_string())
            )
        };
        for text in [
            String::new(),
            "hello".into(),
            fixture()["code"].as_str().unwrap()[..90].into(),
            code(&|c| c["secret"] = "short".into()),
            code(&|c| c["pin"] = "X".repeat(64).into()),
            code(&|c| c["addresses"] = json!([])),
            code(&|c| c["addresses"][0]["url"] = "http://192.168.1.20:6738".into()),
            code(&|c| c["addresses"][0]["url"] = "https://a@b".into()),
        ] {
            let error = PairingCode::decode(&text).err().expect("refused");
            assert!(error.contains("not a complete"), "{error}");
        }
        let newer = PairingCode::decode(&code(&|c| *c = json!({"v": 2}))).err();
        assert!(newer.unwrap().contains("update usagestat on this computer"));
    }

    #[test]
    fn malformed_pairing_requests_are_refused() {
        for (field, value) in [
            ("schema", json!("usagestat.hub-pair.v2")),
            ("secret", json!("x")),
            ("token", json!("AB".repeat(32))),
            ("access", json!(["admin"])),
            ("peer", json!({"id": "../x", "name": "a", "kind": "bar"})),
            (
                "peer",
                json!({"id": "a".repeat(32), "name": "A b", "kind": "bar"}),
            ),
        ] {
            let mut request = fixture()["request"].clone();
            request[field] = value;
            assert_eq!(
                PairRequest::parse(request.to_string().as_bytes()).err(),
                Some(PairError::Invalid),
                "{field}"
            );
        }
    }
}
