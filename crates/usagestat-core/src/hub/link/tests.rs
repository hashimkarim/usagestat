use super::*;
use crate::hub::{Identity, Trust};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

fn identity() -> Identity {
    let made = rcgen::generate_simple_self_signed(["hub".to_string()]).unwrap();
    Identity::new(made.cert.der(), &made.signing_key.serialize_der())
}

#[derive(Debug)]
struct Always(Arc<CertifiedKey>);

impl ResolvesServerCert for Always {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

/// Serves `certificate` while signing with `key`. Sends on what each client said
/// after its handshake; nothing if it gave up.
fn server(certificate: &Identity, key: &Identity) -> (Address, Receiver<String>) {
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.key()));
    let key = rustls::crypto::ring::sign::any_supported_type(&key).unwrap();
    let chain = vec![CertificateDer::from(certificate.certificate())];
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Always(Arc::new(CertifiedKey::new(chain, key)))));
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = Address {
        url: format!("https://{}", listener.local_addr().unwrap()),
        trust: Trust::Pin,
    };
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let connection = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut stream = rustls::StreamOwned::new(connection, stream.unwrap());
            let mut heard = [0; 4096];
            let length = stream.read(&mut heard).unwrap_or(0);
            let _ = sender.send(String::from_utf8_lossy(&heard[..length]).into_owned());
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 25\r\nConnection: close\r\n\r\n{\"error\":\"invalid_token\"}",
            );
            stream.conn.send_close_notify();
            let _ = stream.flush();
        }
    });
    (address, receiver)
}

fn ask(link: &Link, addresses: &[Address]) -> Result<Reply, Unreachable> {
    link.send(addresses, None, "/v1/hub/snapshot", |client, url| {
        client.get(url).bearer_auth("fixture-token")
    })
}

#[test]
fn only_the_paired_hub_with_its_own_key_receives_a_request() {
    let (hub, stranger) = (identity(), identity());
    let link = Link::new(&hub.pin()).unwrap();

    let (address, heard) = server(&hub, &hub);
    let reply = ask(&link, std::slice::from_ref(&address)).unwrap();
    assert_eq!((reply.status, reply.error()), (401, "invalid_token"));
    assert!(heard.recv().unwrap().contains("fixture-token"));

    // Another certificate, and the hub's public certificate without its key.
    for (certificate, key) in [(&stranger, &stranger), (&hub, &stranger)] {
        let (address, heard) = server(certificate, key);
        let error = ask(&link, std::slice::from_ref(&address)).unwrap_err();
        assert!(error.message.contains(&address.url), "{error:?}");
        assert!(!error.message.contains("fixture-token"));
        assert!(!error.silent, "something else answered: {error:?}");
        assert_eq!(heard.recv().unwrap(), "", "nothing was sent");
    }

    // An address behind a proxy needs a certificate the system trusts.
    let proxy = Address {
        trust: Trust::Ca,
        ..address
    };
    assert!(ask(&link, &[proxy]).is_err());
}

#[test]
fn a_dead_address_costs_three_seconds_and_the_one_that_worked_comes_first() {
    let hub = identity();
    let link = Link::new(&hub.pin()).unwrap();
    let (alive, _heard) = server(&hub, &hub);
    // Accepts connections but never says anything.
    let mute = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = Address {
        url: format!("https://{}", mute.local_addr().unwrap()),
        trust: Trust::Pin,
    };
    let addresses = [dead, alive.clone()];
    let start = Instant::now();
    assert_eq!(ask(&link, &addresses).unwrap().address, alive.url);
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_millis(2500) && waited < Duration::from_secs(5),
        "{waited:?}"
    );
    let start = Instant::now();
    link.send(&addresses, Some(&alive.url), "/", |client, url| {
        client.get(url)
    })
    .unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn an_answer_that_is_not_from_a_hub_is_told_apart() {
    let at = |trust| Address {
        url: "https://hub.example".into(),
        trust,
    };
    let error = Some(serde_json::json!({"error": "invalid_token"}));
    for (status, body, says) in [
        (404, None, "no usagestat hub at this address (HTTP 404)"),
        (302, None, "no usagestat hub at this address (HTTP 302)"),
        (200, None, "no usagestat hub at this address (HTTP 200)"),
        (502, None, "temporarily unavailable (HTTP 502)"),
        (504, Some(Value::Null), "temporarily unavailable (HTTP 504)"),
    ] {
        let judged = judge(&at(Trust::Ca), status, body.clone());
        assert_eq!(judged.err(), Some(Problem::Other(says.into())));
        assert!(judge(&at(Trust::Pin), status, body).is_ok());
    }
    for (status, body) in [(401, error.clone()), (503, error.clone()), (204, None)] {
        assert_eq!(judge(&at(Trust::Ca), status, body).unwrap().status, status);
    }
}
