//! Where a hub can be reached, and where its own port listens.
use super::base_url;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

const DEFAULT_LISTEN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 6738);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trust {
    /// The hub's own certificate, which the client knows.
    Pin,
    /// One that the client's system trusts, at a proxy in front of the hub.
    Ca,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub url: String,
    pub trust: Trust,
}

impl Address {
    /// Whether a token may be sent here.
    pub fn is_valid(&self) -> bool {
        base_url(&self.url).is_ok_and(|url| url == self.url)
            && (self.trust == Trust::Ca || self.url.starts_with("https://"))
    }

    /// An address the owner added: `host` or `host:port` leads to the hub's own
    /// port, an `https://` URL to a proxy.
    pub fn parse(text: &str, default_port: u16) -> Result<Self, &'static str> {
        let text = text.trim();
        if text.contains("://") {
            return Ok(Self {
                url: base_url(text)?,
                trust: Trust::Ca,
            });
        }
        let host = match text.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
            _ => text.to_string(),
        };
        let has_port = host
            .rsplit_once(':')
            .is_some_and(|(_, port)| !port.contains(']'));
        let url = if has_port {
            format!("https://{host}")
        } else {
            format!("https://{host}:{default_port}")
        };
        let port = url.rsplit_once(':').map(|(_, port)| port.parse::<u16>());
        if host.contains('/') || !matches!(port, Some(Ok(1..))) {
            return Err("an address is a host, a host:port or an https:// URL");
        }
        Ok(Self {
            url: base_url(&url)?,
            trust: Trust::Pin,
        })
    }
}

/// `[hub]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubConfig {
    /// `None` if the owner turned the hub's own port off.
    pub listen: Option<SocketAddr>,
    added: Vec<Address>,
}

impl HubConfig {
    /// A mistake is an error, never the default: that would open a port on every
    /// interface when the owner asked for something else.
    pub fn parse(table: Option<&toml::Value>) -> Result<Self, String> {
        #[derive(Default, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Table {
            listen: Option<String>,
            #[serde(default)]
            addresses: Vec<String>,
        }
        let table: Table = table
            .map(|table| table.clone().try_into())
            .transpose()
            .map_err(|_| "[hub] in config.toml may hold only `listen` (text) and `addresses` (a list of texts)")?
            .unwrap_or_default();
        let listen = match table.listen.as_deref().map(str::trim) {
            None => Some(DEFAULT_LISTEN),
            Some("off") => None,
            Some(text) => Some(text.parse().map_err(|_| {
                "`listen` under [hub] in config.toml must be an address and port such as \"0.0.0.0:6738\", or \"off\""
            })?),
        };
        let port = listen.unwrap_or(DEFAULT_LISTEN).port();
        let added = table
            .addresses
            .iter()
            .map(|text| {
                Address::parse(text, port)
                    .map_err(|error| format!("`addresses` under [hub] in config.toml: {error}"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { listen, added })
    }

    /// Every address peers may try, the likeliest first.
    pub fn addresses(&self) -> Vec<Address> {
        let mut hosts = Vec::new();
        if let Some(listen) = self.listen {
            if listen.ip().is_unspecified() {
                // Any public address will do: nothing is sent to it.
                hosts.extend(local_address_towards([1, 1, 1, 1]));
                hosts.extend(local_address_towards([100, 100, 100, 100]).filter(is_tailscale));
            } else {
                hosts.push(listen.ip());
            }
        }
        let port = self.listen.map_or(0, |listen| listen.port());
        let mut addresses: Vec<Address> = Vec::new();
        let found = hosts.into_iter().map(|host| Address {
            url: format!("https://{}", SocketAddr::new(host, port)),
            trust: Trust::Pin,
        });
        for address in found.chain(self.added.iter().cloned()) {
            if !addresses.contains(&address) && (port != 0 || address.trust == Trust::Ca) {
                addresses.push(address);
            }
        }
        addresses
    }
}

/// This computer's address on the route to `destination`. Connecting a UDP socket
/// sends nothing. Unlike a list of interfaces, this never finds a container bridge.
fn local_address_towards(destination: [u8; 4]) -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::from(destination), 53)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() => {
            Some(IpAddr::V4(ip))
        }
        _ => None,
    }
}

fn is_tailscale(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owner_adds_a_host_for_the_hubs_port_or_a_url_for_a_proxy() {
        for (text, url, trust) in [
            ("203.0.113.5", "https://203.0.113.5:6738", Trust::Pin),
            ("hub.example:443", "https://hub.example:443", Trust::Pin),
            ("2001:db8::5", "https://[2001:db8::5]:6738", Trust::Pin),
            ("[2001:db8::5]:9", "https://[2001:db8::5]:9", Trust::Pin),
            ("https://hub.example/u/", "https://hub.example/u", Trust::Ca),
        ] {
            let address = Address::parse(text, 6738).unwrap();
            assert_eq!((address.url.as_str(), address.trust), (url, trust));
            assert!(address.is_valid());
        }
        for text in ["", "a b", "a/b", "a:x", "a:0", "u@a", "http://hub.example"] {
            assert!(Address::parse(text, 6738).is_err(), "{text}");
        }
    }

    #[test]
    fn a_mistake_in_the_config_never_opens_the_default_port() {
        let parse = |text: &str| {
            let config: crate::AppConfig = toml::from_str(text).unwrap();
            HubConfig::parse(config.hub.as_ref())
        };
        assert_eq!(parse("").unwrap().listen, Some(DEFAULT_LISTEN));
        assert_eq!(parse("[hub]\nlisten = \"off\"").unwrap().listen, None);
        for bad in [
            "hub = 5",
            "[hub]\nlisten = \"of\"",
            "[hub]\nlisten = 6738",
            "[hub]\nlisten = \"0.0.0.0\"",
            "[hub]\nlistn = \"off\"",
            "[hub]\naddresses = [\"http://hub.example\"]",
        ] {
            assert!(parse(bad).unwrap_err().contains("config.toml"), "{bad}");
        }
        let one = parse("[hub]\nlisten = \"10.0.0.4:7000\"\naddresses = [\"hub.example\", \"https://p.example\"]").unwrap();
        let urls: Vec<_> = one.addresses().into_iter().map(|a| a.url).collect();
        assert_eq!(
            urls,
            [
                "https://10.0.0.4:7000",
                "https://hub.example:7000",
                "https://p.example"
            ]
        );
        let off =
            parse("[hub]\nlisten = \"off\"\naddresses = [\"hub.example\", \"https://p.example\"]");
        assert_eq!(
            off.unwrap().addresses().len(),
            1,
            "nothing answers on the port"
        );
    }

    #[test]
    fn only_the_tailscale_range_counts_as_tailscale() {
        for (ip, yes) in [
            ("100.64.0.1", true),
            ("100.127.9.9", true),
            ("100.128.0.1", false),
            ("192.168.1.2", false),
        ] {
            assert_eq!(is_tailscale(&ip.parse().unwrap()), yes, "{ip}");
        }
    }
}
