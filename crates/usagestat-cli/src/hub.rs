//! `usagestat hub`: sharing usage between computers. The daemon does the work;
//! these commands pair computers and say how it goes.
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, Utc};
use clap::Subcommand;
use std::collections::BTreeSet;
use std::io::{BufRead, IsTerminal};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use usagestat_core::hub::{
    self, Access, Address, Clients, Connection, ConnectionStatus, HubConfig, Identity, Link,
    PairAnswer, PairRequest, PairingCode, PeerInfo, PeerKind, PortStatus, Trust,
};
use usagestat_core::sync::SyncConfig;
use usagestat_core::{AppConfig, paths, storage};

#[derive(Debug, Subcommand)]
pub(super) enum HubCommand {
    /// Make this computer a hub and print a code for another computer to join
    ///
    /// The code works once, for 10 minutes. The hub's port is open only while a
    /// computer is paired or a code is waiting.
    Pair {
        /// What to call the other computer, instead of its own name
        #[arg(long)]
        name: Option<String>,
        /// Let it see usage but not send its own
        #[arg(long)]
        view_only: bool,
        /// Another way to reach this hub, kept for later codes: a public address or
        /// host name for its port, or the https:// URL of a proxy
        #[arg(long, value_name = "ADDRESS")]
        address: Vec<String>,
    },
    /// Join a hub with a pairing code and send this computer's usage to it
    ///
    /// Reads the code from standard input.
    Join,
    /// List the computers paired with this hub
    List,
    /// Withdraw a computer's access and delete what it reported
    Remove { name: String },
    /// Show this computer's hub, as a hub and as a member of one
    Status,
    /// Send a last report and leave the hub, which keeps this computer's costs
    Leave,
}

pub(super) fn run(command: &HubCommand, config: Option<&Path>) -> Result<()> {
    match command {
        HubCommand::Pair {
            name,
            view_only,
            address,
        } => pair(&config_file(config)?, name.as_deref(), *view_only, address),
        HubCommand::Join => join(),
        HubCommand::List => list(),
        HubCommand::Remove { name } => remove(name),
        HubCommand::Status => status(&config_file(config)?),
        HubCommand::Leave => leave(),
    }
}

/// The config the daemon uses: the one named, the installed service's, or the usual one.
fn config_file(named: Option<&Path>) -> Result<PathBuf> {
    if let Some(named) = named {
        return Ok(named.to_path_buf());
    }
    match crate::daemon::installed_config()? {
        Some(config) => Ok(config),
        None => Ok(paths::config_file()?),
    }
}

/// The running daemon holds this lock for as long as it lives.
fn daemon_runs() -> Result<bool> {
    match storage::exclusive_lock(&paths::data_dir()?.join("daemon.lock")) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(true),
        Err(error) => Err(error).context("check whether the daemon runs"),
    }
}

/// Change the hub's clients, safely beside the daemon and other commands.
fn change<T>(change: impl FnOnce(&mut Clients) -> Result<T>) -> Result<T> {
    let path = paths::hub_clients_file()?;
    Clients::update(&path, change).with_context(|| format!("change {}", path.display()))?
}

fn clients() -> Result<Clients> {
    let path = paths::hub_clients_file()?;
    Clients::load(&path).with_context(|| format!("read {}", path.display()))
}

fn hub_config(path: &Path) -> Result<HubConfig> {
    let config = AppConfig::load_optional(path)
        .with_context(|| format!("load config {}", path.display()))?;
    HubConfig::parse(config.hub.as_ref()).map_err(anyhow::Error::msg)
}

fn pair(config: &Path, name: Option<&str>, view_only: bool, added: &[String]) -> Result<()> {
    if let Some(name) = name
        && !hub::is_machine_name(name)
    {
        bail!(
            "a name has 1 to 64 lower-case letters, digits, '-' or '_', and starts with a letter or digit"
        );
    }
    if !daemon_runs()? {
        bail!(
            "the daemon is not running, so nothing could join; start it with `usagestat daemon enable`"
        );
    }
    // Checks the config first, so that a mistake there is not mixed with a change.
    hub_config(config)?;
    for address in added {
        add_address(config, address)?;
    }
    let settings = hub_config(config)?;
    let addresses = settings.addresses();
    if addresses.is_empty() {
        bail!(
            "this hub has no address: {}. Name one with `--address`",
            if settings.listen.is_none() {
                "its own port is off in config.toml"
            } else {
                "this computer has no network"
            }
        );
    }
    let path = Identity::file()?;
    let identity = match Identity::load(&path).with_context(|| {
        format!(
            "read the hub's certificate from {}. It is never replaced by itself. Restore it, or delete it and pair every computer again",
            path.display()
        )
    })? {
        Some(identity) => identity,
        None => {
            let identity = new_identity()?.create(&path)?;
            if !clients()?.peers.is_empty() {
                eprintln!(
                    "The hub's certificate was missing and is new now, so computers paired earlier must pair again."
                );
            }
            identity
        }
    };
    hub::machine_id().context("create this computer's machine ID")?;

    let secret = hub::random_hex(16)?;
    let mut access = BTreeSet::from([Access::Read]);
    if !view_only {
        access.insert(Access::Report);
    }
    change(|clients| {
        clients.add_code(&secret, access, name.map(str::to_owned), Utc::now());
        Ok(())
    })?;
    let pin = identity.pin();
    if let Some(listen) = settings.listen
        && let Err(problem) = wait_for_port(listen, &pin)
    {
        change(|clients| {
            clients.withdraw_code(&secret);
            Ok(())
        })?;
        return Err(problem);
    }
    eprintln!("Paste this on the other computer within 10 minutes. It works once.\n");
    println!(
        "{}",
        PairingCode::new(secret, pin, addresses.clone()).encode()
    );
    eprintln!(
        "\nIn UsageStat Bar, choose a hub as the source and paste it there, or run `usagestat hub join`.\nThis hub is at {}.",
        urls(&addresses)
    );
    Ok(())
}

fn urls(addresses: &[Address]) -> String {
    let urls: Vec<_> = addresses.iter().map(|a| a.url.as_str()).collect();
    urls.join(", ")
}

fn new_identity() -> Result<Identity> {
    // Peers check only the pin. The name is for people who look at the certificate.
    let key = rcgen::KeyPair::generate().context("create the hub's key")?;
    let mut certificate = rcgen::CertificateParams::default();
    certificate.distinguished_name = rcgen::DistinguishedName::new();
    certificate
        .distinguished_name
        .push(rcgen::DnType::CommonName, "usagestat hub");
    let certificate = certificate
        .self_signed(&key)
        .context("create the hub's certificate")?;
    Ok(Identity::new(certificate.der(), &key.serialize_der()))
}

/// Wait until the daemon answers on the hub's port, with this certificate.
fn wait_for_port(listen: SocketAddr, pin: &str) -> Result<()> {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    let local = Address {
        url: format!("https://{}", SocketAddr::new(ip, listen.port())),
        trust: Trust::Pin,
    };
    let link = Link::new(pin).map_err(anyhow::Error::msg)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let reply = link.send(
            std::slice::from_ref(&local),
            None,
            "/v1/hub/snapshot",
            |client, url| client.get(url),
        );
        let Err(error) = reply else { return Ok(()) };
        if Instant::now() < deadline {
            continue;
        }
        match PortStatus::load()?.and_then(|status| status.problem) {
            Some(problem) => bail!("the hub's port is closed: {problem}"),
            None => bail!(
                "the daemon did not open the hub's port: {}. An older daemon may still be running; restart it",
                error.message
            ),
        }
    }
}

/// Add an address under `[hub]` in the config, keeping the rest as it is.
fn add_address(config: &Path, address: &str) -> Result<()> {
    let address = address.trim();
    Address::parse(address, 6738).map_err(anyhow::Error::msg)?;
    let text = match std::fs::read_to_string(config) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", config.display())),
    };
    let mut document: toml_edit::DocumentMut = text.parse()?;
    let hub = document
        .entry("hub")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("[hub] in config.toml is not a table")?;
    let addresses = hub
        .entry("addresses")
        .or_insert_with(|| toml_edit::value(toml_edit::Array::new()))
        .as_array_mut()
        .context("`addresses` under [hub] in config.toml is not a list")?;
    if addresses
        .iter()
        .any(|known| known.as_str() == Some(address))
    {
        return Ok(());
    }
    addresses.push(address);
    storage::write_atomic(config, document.to_string().as_bytes())
        .with_context(|| format!("save {}", config.display()))
}

/// The daemon is given this long to answer before the command returns.
const WAIT: Duration = Duration::from_secs(60);

fn join() -> Result<()> {
    let code = read_code()?;
    if let Some(known) = Connection::load()?
        && known.pin != code.pin
    {
        bail!(
            "this computer already belongs to {}; run `usagestat hub leave` first",
            known.hub_name
        );
    }
    let name = hub::machine_name(&SyncConfig::default().machine_name());
    let token = hub::random_hex(32)?;
    let request = PairRequest::new(
        code.secret,
        token.clone(),
        PeerInfo {
            id: hub::machine_id()?,
            name,
            kind: PeerKind::Backend,
        },
        BTreeSet::from([Access::Read, Access::Report]),
    );
    let link = Link::new(&code.pin).map_err(anyhow::Error::msg)?;
    let reply = link
        .send(&code.addresses, None, "/v1/hub/pair", |client, url| {
            client.post(url).json(&request)
        })
        .map_err(|error| {
            anyhow::anyhow!(
                "{}.\n{}",
                error.message,
                if error.silent {
                    "The hub may be off, in another network or behind a firewall, or the code is older than 10 minutes."
                } else {
                    "Check the hub's proxy: it must pass /v1/hub/ on."
                }
            )
        })?;
    if reply.status != 200 {
        bail!("{}", refusal(reply.status, reply.error()));
    }
    let answer = PairAnswer::parse(reply.body).map_err(anyhow::Error::msg)?;
    let connection = Connection {
        hub_id: answer.hub.id,
        hub_name: answer.hub.name,
        pin: code.pin,
        addresses: answer.hub.addresses,
        token,
        name: answer.name,
        access: answer.access,
        saved_at: Utc::now(),
        leaving: false,
    };
    connection.save()?;
    println!("Joined {} as {}.", connection.hub_name, connection.name);
    if connection.access.contains(&Access::Report) {
        first_report(&connection)
    } else {
        println!("This computer may only view; it sends no usage.");
        Ok(())
    }
}

/// A terminal or message may have broken the code into lines, so read on until
/// it is complete.
fn read_code() -> Result<PairingCode> {
    if std::io::stdin().is_terminal() {
        eprint!("Pairing code: ");
    }
    let mut text = String::new();
    loop {
        let more = std::io::stdin().lock().read_line(&mut text)?;
        match PairingCode::decode(&text) {
            Ok(code) => return Ok(code),
            Err(error)
                if more == 0
                    || text.len() > 16 * 1024
                    || text.ends_with("\n\n")
                    || !text.trim_start().starts_with(PairingCode::PREFIX) =>
            {
                bail!(error)
            }
            Err(_) => {}
        }
    }
}

fn refusal(status: u16, error: &str) -> String {
    match error {
        "invalid_code" => "the hub does not know this code; run `usagestat hub pair` there for a new one".into(),
        "code_used" => "this code was used already; run `usagestat hub pair` on the hub for a new one".into(),
        "code_expired" => "this code is older than 10 minutes; run `usagestat hub pair` on the hub for a new one".into(),
        "same_machine" => "this is the hub itself, or a copy of it. On a copied computer, delete the file `machine-id` in usagestat's data folder and try again".into(),
        "too_many_attempts" => "too many wrong codes; wait a minute and try again".into(),
        "access_denied" => "the code does not allow this".into(),
        "invalid_pairing" => "the hub did not understand the request; update usagestat on the older of the two computers".into(),
        _ => format!("the hub could not pair (HTTP {status}); try again, or check its daemon's log"),
    }
}

fn first_report(connection: &Connection) -> Result<()> {
    eprintln!("Waiting for the daemon's first report…");
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        let Some(status) = current_status(connection)? else {
            continue;
        };
        if let Some(error) = status.last_error {
            bail!("{error}\nThe daemon keeps trying. `usagestat hub leave` stops it.");
        }
        if status.last_success.is_some() {
            println!("The first report has arrived.");
            return Ok(());
        }
    }
    println!(
        "The daemon has not reported yet. It first reads every provider and log, and it must be running. Check `usagestat hub status` later."
    );
    Ok(())
}

fn current_status(connection: &Connection) -> Result<Option<ConnectionStatus>> {
    Ok(ConnectionStatus::load()?.filter(|status| status.connection == connection.id()))
}

fn list() -> Result<()> {
    let clients = clients()?;
    if clients.peers.is_empty() {
        println!("No computer is paired. `usagestat hub pair` adds one.");
    }
    for peer in &clients.peers {
        println!(
            "{}\t{}\tadded {}",
            peer.name,
            if peer.may(Access::Report) {
                "sends and views"
            } else {
                "views"
            },
            peer.added_at.with_timezone(&Local).format("%Y-%m-%d")
        );
    }
    Ok(())
}

fn remove(name: &str) -> Result<()> {
    change(|clients| {
        if clients.remove(name) {
            Ok(())
        } else {
            bail!("no computer is called {name}; see `usagestat hub list`")
        }
    })?;
    println!("Removed {name}.");
    Ok(())
}

fn status(config: &Path) -> Result<()> {
    let clients = clients()?;
    let connection = Connection::load()?;
    if clients.in_use(Utc::now()) {
        println!(
            "This computer is a hub. Paired computers: {}",
            clients.peers.len()
        );
        match hub_config(config) {
            Ok(settings) => println!("Addresses: {}", urls(&settings.addresses())),
            Err(error) => println!("Problem: {error}"),
        }
        let port = PortStatus::load()?.unwrap_or_default();
        if !daemon_runs()? {
            println!("Problem: the daemon is not running");
        } else if let Some(problem) = port.problem {
            println!("Problem: the hub's port is closed: {problem}");
        } else if let Some(open) = port.open {
            println!("Port: open on {open}");
        } else {
            println!("Port: closed");
        }
    } else if connection.is_none() {
        println!("This computer is not a hub and has not joined one.");
    }
    let Some(connection) = connection else {
        return Ok(());
    };
    println!("Joined: {} as {}", connection.hub_name, connection.name);
    if !connection.access.contains(&Access::Report) {
        println!("It may only view; it sends no usage.");
        return Ok(());
    }
    let status = current_status(&connection)?.unwrap_or_default();
    match status.last_success {
        Some(at) => println!("Last report: {}", ago(at)),
        None => println!("Last report: none yet"),
    }
    if let Some(address) = status.address {
        println!("Address in use: {address}");
    }
    if let Some(error) = status.last_error {
        println!("Problem: {error}");
    }
    Ok(())
}

fn ago(at: DateTime<Utc>) -> String {
    format!(
        "{} ({} minutes ago)",
        at.with_timezone(&Local).format("%Y-%m-%d %H:%M"),
        (Utc::now() - at).num_minutes()
    )
}

fn leave() -> Result<()> {
    let Some(connection) = Connection::load()? else {
        println!("This computer has not joined a hub.");
        return Ok(());
    };
    let removal = format!(
        "Run `usagestat hub remove {}` on {} to withdraw its access and delete its usage there.",
        connection.name, connection.hub_name
    );
    if !connection.access.contains(&Access::Report) {
        connection.delete()?;
        println!("Left {}. {removal}", connection.hub_name);
        return Ok(());
    }
    // The daemon signs off, because it holds the latest usage, then deletes the file.
    Connection {
        leaving: true,
        ..connection.clone()
    }
    .save()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        if Connection::load()?.is_none() {
            println!(
                "Left {}. It keeps this computer's costs for 30 days.",
                connection.hub_name
            );
            return Ok(());
        }
    }
    let reason = current_status(&connection)?
        .and_then(|status| status.last_error)
        .unwrap_or_else(|| "the daemon is not running".into());
    connection.delete()?;
    println!(
        "Left {}, but it was not told: {reason}\n{removal}",
        connection.hub_name
    );
    Ok(())
}
