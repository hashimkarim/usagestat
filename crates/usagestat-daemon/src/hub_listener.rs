//! The hub's own HTTPS port, for other computers. Strangers can reach it, so it
//! is open only while someone may connect, and it knows no route but the hub's.
use crate::{
    AppState,
    http_request::{self, Body},
    hub::{self, HubApi, Via},
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::cell::Cell;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use usagestat_core::hub::{Identity, PortStatus};

const MAX_CONNECTIONS: usize = 64;
/// One network behind a router has one address, so this leaves room for several.
const MAX_FROM_ONE_ADDRESS: usize = 16;
/// For everything from the handshake to the answer.
const DEADLINE: Duration = Duration::from_secs(10);
/// The same for a report, which can be large, from a machine with a valid token.
const REPORT_DEADLINE: Duration = Duration::from_secs(60);
/// How long to leave a port that could not be opened, unless something changed.
const RETRY: Duration = Duration::from_secs(5);
const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

struct Port {
    asked: SocketAddr,
    /// When the certificate file was written.
    certificate: Option<SystemTime>,
    listener: TcpListener,
    tls: Arc<ServerConfig>,
}

pub fn start(state: Arc<Mutex<AppState>>, shutdown: Arc<AtomicBool>) {
    let Some(hub) = state.lock().expect("app state poisoned").hub.clone() else {
        return;
    };
    std::thread::spawn(move || {
        let active = Arc::new(Mutex::new(Vec::new()));
        let mut port: Option<Port> = None;
        let mut status = None;
        let mut checked: Option<Instant> = None;
        let mut failed = None;
        while !shutdown.load(Ordering::SeqCst) {
            if checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                checked = Some(Instant::now());
                hub.tidy();
                let problem = update(&hub, &mut port, &mut failed).err();
                let now = PortStatus {
                    open: port.as_ref().and_then(|p| p.listener.local_addr().ok()),
                    problem,
                };
                if status.as_ref() != Some(&now) {
                    report(&now);
                    status = Some(now);
                }
            }
            let Some(open) = &port else {
                std::thread::sleep(Duration::from_millis(250));
                continue;
            };
            match open.listener.accept() {
                Ok((stream, from)) => {
                    let Some(lease) = Lease::take(&active, from.ip()) else {
                        continue;
                    };
                    let (hub, state) = (Arc::clone(&hub), Arc::clone(&state));
                    let tls = Arc::clone(&open.tls);
                    std::thread::spawn(move || {
                        let _lease = lease;
                        if let Err(error) = answer(stream, from.ip(), tls, &hub, &state) {
                            log::debug!("hub connection from {} ended: {error}", from.ip());
                        }
                    });
                }
                // Also after an error such as too many open files, which would
                // otherwise repeat at full speed.
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    });
}

fn report(status: &PortStatus) {
    match (&status.problem, status.open) {
        (Some(problem), _) => log::warn!("the hub's port is closed: {problem}"),
        (None, Some(address)) => log::info!("the hub listens on https://{address}"),
        (None, None) => log::debug!("the hub's port is closed"),
    }
    if let Err(error) = status.save() {
        log::warn!("the state of the hub's port could not be saved: {error}");
    }
}

/// A failed try to open the port, with the settings it was made with.
type Failed = (Instant, (SocketAddr, Option<SystemTime>), String);

/// Open or close the port to match the settings and whoever may connect.
fn update(
    hub: &HubApi,
    port: &mut Option<Port>,
    failed: &mut Option<Failed>,
) -> Result<(), String> {
    if !hub.wanted() {
        *port = None;
        return Ok(());
    }
    let listen = hub.config().map(|config| config.listen);
    let Ok(Some(listen)) = listen else {
        *port = None;
        return listen.map(|_| ());
    };
    let certificate = Identity::file().ok().and_then(|path| hub::modified(&path));
    if port
        .as_ref()
        .is_some_and(|port| port.asked == listen && port.certificate == certificate)
    {
        return Ok(());
    }
    // Closed before the new one opens: both may want the same port.
    *port = None;
    if let Some((at, tried, problem)) = failed
        && *tried == (listen, certificate)
        && at.elapsed() < RETRY
    {
        return Err(problem.clone());
    }
    match open(listen, certificate) {
        Ok(opened) => {
            *failed = None;
            *port = Some(opened);
            Ok(())
        }
        Err(problem) => {
            *failed = Some((Instant::now(), (listen, certificate), problem.clone()));
            Err(problem)
        }
    }
}

fn open(listen: SocketAddr, certificate: Option<SystemTime>) -> Result<Port, String> {
    let tls = tls()?;
    let listener = TcpListener::bind(listen)
        .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
        .map_err(|error| format!("{listen} cannot be opened: {error}. `listen` under [hub] in config.toml chooses another port"))?;
    Ok(Port {
        asked: listen,
        certificate,
        listener,
        tls,
    })
}

fn tls() -> Result<Arc<ServerConfig>, String> {
    let path = Identity::file().map_err(|error| error.to_string())?;
    let again = "Delete it and pair every computer again, or restore it from a backup";
    let identity = Identity::load(&path)
        .map_err(|error| format!("{} cannot be read: {error}. {again}", path.display()))?
        .ok_or_else(|| {
            format!(
                "{} is missing. Restore it, or run `usagestat hub pair` and pair every computer again",
                path.display()
            )
        })?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let certificate = CertificateDer::from(identity.certificate());
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(identity.key()));
    ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|builder| {
            builder
                .with_no_client_auth()
                .with_single_cert(vec![certificate], key)
        })
        .map(Arc::new)
        .map_err(|error| format!("{} is damaged: {error}. {again}", path.display()))
}

fn answer(
    stream: TcpStream,
    from: IpAddr,
    tls: Arc<ServerConfig>,
    hub: &HubApi,
    state: &Arc<Mutex<AppState>>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    let deadline = Rc::new(Cell::new(Instant::now() + DEADLINE));
    let connection = ServerConnection::new(tls).map_err(io::Error::other)?;
    let timed = Timed {
        stream,
        deadline: Rc::clone(&deadline),
    };
    let mut stream = StreamOwned::new(connection, timed);
    let body = |request: &http_request::Request| {
        if !HubApi::handles(&request.path) {
            return Body::Discard(http_request::MAX_BODY_BYTES);
        }
        let body = hub.body(request);
        if matches!(body, Body::Keep(_)) && request.path != hub::PAIR {
            deadline.set(Instant::now() + REPORT_DEADLINE);
        }
        body
    };
    let response = match http_request::read_request_with(&mut stream, body) {
        Ok(request) if HubApi::handles(&request.path) => {
            hub.route(&request, state, Via::Own, Some(from))
        }
        Err(rejected) if rejected.path.as_deref().is_some_and(HubApi::handles) => {
            hub::unreadable(rejected.path.as_deref())
        }
        _ => NOT_FOUND.to_string(),
    };
    stream.write_all(response.as_bytes())?;
    stream.conn.send_close_notify();
    stream.flush()?;
    stream.sock.stream.shutdown(std::net::Shutdown::Write)?;
    http_request::linger(&stream.sock.stream);
    Ok(())
}

/// A connection that ends at one moment, however slowly the other side talks.
struct Timed {
    stream: TcpStream,
    deadline: Rc<Cell<Instant>>,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self
            .deadline
            .get()
            .saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        self.stream.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// A place among the open connections.
struct Lease {
    active: Arc<Mutex<Vec<IpAddr>>>,
    from: IpAddr,
}

impl Lease {
    fn take(active: &Arc<Mutex<Vec<IpAddr>>>, from: IpAddr) -> Option<Self> {
        let mut open = active.lock().unwrap_or_else(|e| e.into_inner());
        let same = open.iter().filter(|other| **other == from).count();
        if open.len() >= MAX_CONNECTIONS || same >= MAX_FROM_ONE_ADDRESS {
            return None;
        }
        open.push(from);
        Some(Self {
            active: Arc::clone(active),
            from,
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut open = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = open.iter().position(|other| *other == self.from) {
            open.swap_remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_cannot_take_every_connection() {
        let active = Arc::new(Mutex::new(Vec::new()));
        let from = |n: u8| IpAddr::from([10, 0, 0, n]);
        let mut held: Vec<_> = (0..MAX_FROM_ONE_ADDRESS)
            .map(|_| Lease::take(&active, from(1)).unwrap())
            .collect();
        assert!(Lease::take(&active, from(1)).is_none());
        held.pop();
        assert!(Lease::take(&active, from(1)).is_some());
        for n in 2..60 {
            held.extend(Lease::take(&active, from(n)));
        }
        assert_eq!(held.len(), MAX_CONNECTIONS);
    }
}
