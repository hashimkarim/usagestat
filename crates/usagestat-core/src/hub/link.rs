//! A peer's way to its hub: try its addresses, and trust only the hub itself.
use super::address::{Address, Trust};
use super::identity::pin;
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::redirect::Policy;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(3);
const REQUEST: Duration = Duration::from_secs(60);

/// What the hub said.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    /// Null for an answer without content.
    pub body: Value,
    /// The address that worked.
    pub address: String,
}

impl Reply {
    pub fn error(&self) -> &str {
        self.body["error"].as_str().unwrap_or_default()
    }
}

/// Why no address led to the hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreachable {
    /// Names every address and what went wrong there.
    pub message: String,
    /// Nothing that could be the hub answered at all.
    pub silent: bool,
}

pub struct Link {
    pinned: Client,
    system: Client,
}

impl Link {
    pub fn new(pin: &str) -> Result<Self, String> {
        let build = |pin: Option<&str>| -> Result<Client, String> {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let _ = provider.as_ref().clone().install_default();
            let mut client = Client::builder()
                .redirect(Policy::none())
                .connect_timeout(CONNECT)
                .timeout(REQUEST)
                .user_agent(concat!("usagestat/", env!("CARGO_PKG_VERSION")));
            if let Some(pin) = pin {
                let tls = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
                    .with_safe_default_protocol_versions()
                    .map_err(|error| error.to_string())?
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(Pinned {
                        pin: pin.to_string(),
                        provider,
                    }))
                    .with_no_client_auth();
                // Straight to the hub: these are mostly addresses a proxy cannot reach.
                client = client.tls_backend_preconfigured(tls).no_proxy();
            }
            client.build().map_err(|error| error.to_string())
        };
        Ok(Self {
            pinned: build(Some(pin))?,
            system: build(None)?,
        })
    }

    /// Send a request to the first address that leads to the hub. `last` worked
    /// before and is tried first. The request may arrive twice.
    pub fn send(
        &self,
        addresses: &[Address],
        last: Option<&str>,
        path: &str,
        request: impl Fn(&Client, String) -> RequestBuilder,
    ) -> Result<Reply, Unreachable> {
        let mut order: Vec<&Address> = addresses.iter().filter(|a| a.is_valid()).collect();
        order.sort_by_key(|address| Some(address.url.as_str()) != last);
        let mut problems = Vec::new();
        let mut silent = true;
        for address in order {
            let client = match address.trust {
                Trust::Pin => &self.pinned,
                Trust::Ca => &self.system,
            };
            let request = request(client, format!("{}{path}", address.url));
            let problem = match attempt(address, request) {
                Ok(reply) => return Ok(reply),
                Err(Problem::Silent(problem)) => problem,
                Err(Problem::Other(problem)) => {
                    silent = false;
                    problem
                }
            };
            problems.push(format!("{}: {problem}", address.url));
        }
        Err(Unreachable {
            message: format!("the hub was not reached ({})", problems.join("; ")),
            silent,
        })
    }
}

enum Problem {
    Silent(String),
    /// Something answered, but not the hub.
    Other(String),
}

fn attempt(address: &Address, request: RequestBuilder) -> Result<Reply, Problem> {
    let reply = request.send().map_err(|error| {
        Problem::Silent(if error.is_timeout() {
            "no answer in time".into()
        } else {
            // Without the URL: the address is named already.
            cause(&error.without_url())
        })
    })?;
    let status = reply.status().as_u16();
    let body: Option<Value> = reply.json().ok();
    let from_hub = match status {
        204 => true,
        200 => body.is_some(),
        _ => body.as_ref().is_some_and(|body| body["error"].is_string()),
    };
    if matches!(status, 502..=504) && !from_hub {
        return Err(Problem::Other(format!(
            "temporarily unavailable (HTTP {status})"
        )));
    }
    // Only the hub has the pinned certificate, whatever it says.
    if !from_hub && address.trust == Trust::Ca {
        return Err(Problem::Other(format!(
            "no usagestat hub at this address (HTTP {status})"
        )));
    }
    Ok(Reply {
        status,
        body: body.unwrap_or_default(),
        address: address.url.clone(),
    })
}

/// The innermost reason, such as "connection refused" or a certificate error.
fn cause(error: &dyn std::error::Error) -> String {
    let mut error = error;
    while let Some(source) = error.source() {
        error = source;
    }
    error.to_string()
}

/// Accepts one certificate and nothing else, also not one the system trusts.
#[derive(Debug)]
struct Pinned {
    pin: String,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if pin(certificate) == self.pin {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "another device or a new certificate, not the hub that was paired".into(),
            ))
        }
    }

    // The certificate is public. Only these prove that the server has its key.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests;
