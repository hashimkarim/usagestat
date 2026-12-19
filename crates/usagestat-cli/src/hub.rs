//! `usagestat hub`: sharing usage between computers. The daemon does the work;
//! these commands only change who may connect and where this machine reports.
use crate::daemon;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::{Subcommand, ValueEnum};
use std::io::IsTerminal;
use std::time::{Duration, Instant};
use usagestat_core::hub::{Clients, Connection, ConnectionStatus, Role, base_url};
use usagestat_core::{paths, storage};

#[derive(Debug, Subcommand)]
pub(super) enum HubCommand {
    /// Manage access tokens; changes apply at once, without a restart
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Report this machine's usage to a hub
    ///
    /// Reads the token from standard input. The daemon then reports every five
    /// minutes.
    Connect {
        /// The hub's HTTPS address
        url: String,
    },
    /// Show the hub this machine reports to and whether it works
    Status,
    /// Send a last report and stop; the hub keeps this machine's costs
    Disconnect,
}

#[derive(Debug, Subcommand)]
pub(super) enum TokenCommand {
    /// Create a token and print it once
    Add {
        /// Name of the computer that will use it, such as laptop
        name: String,
        #[arg(long)]
        role: RoleArg,
    },
    /// List names and roles, never tokens
    List,
    /// Withdraw a token and delete what its machine reported
    Remove { name: String },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum RoleArg {
    /// See the combined usage
    Read,
    /// Send one machine's usage
    Report,
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Read => "read",
        Role::Report => "report",
    }
}

pub(super) fn run(command: &HubCommand) -> Result<()> {
    match command {
        HubCommand::Token { command } => token(command),
        HubCommand::Connect { url } => connect(url),
        HubCommand::Status => status(),
        HubCommand::Disconnect => disconnect(),
    }
}

/// The daemon is given this long to answer before the command returns.
const WAIT: Duration = Duration::from_secs(60);

fn connect(url: &str) -> Result<()> {
    let url = base_url(url).map_err(anyhow::Error::msg)?;
    if std::io::stdin().is_terminal() {
        eprint!("Token from `usagestat hub token add <name> --role report` on the hub: ");
    }
    let mut token = String::new();
    std::io::stdin().read_line(&mut token)?;
    let token = token.trim().to_string();
    if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        bail!("no token was given");
    }
    let connection = Connection {
        url,
        token,
        saved_at: Utc::now(),
        leaving: false,
    };
    connection.save()?;
    eprintln!("Saved. Waiting for the daemon's first report…");
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        let Some(status) = current_status(&connection)? else {
            continue;
        };
        if let Some(error) = status.last_error {
            bail!("{error}\nThe daemon keeps trying. `usagestat hub disconnect` stops it.");
        }
        if status.last_success.is_some() {
            println!("Connected to {}.", connection.url);
            return Ok(());
        }
    }
    println!(
        "The connection is saved, but the daemon has not reported yet. It first reads every provider and log, and it must be running. Check `usagestat hub status` later."
    );
    Ok(())
}

fn current_status(connection: &Connection) -> Result<Option<ConnectionStatus>> {
    Ok(ConnectionStatus::load()?.filter(|status| status.connection == connection.id()))
}

fn status() -> Result<()> {
    let Some(connection) = Connection::load()? else {
        println!("This machine does not report to a hub.");
        return Ok(());
    };
    println!("Hub: {}", connection.url);
    let status = current_status(&connection)?.unwrap_or_default();
    match status.last_success {
        Some(at) => println!(
            "Last report: {} ({} minutes ago)",
            at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"),
            (Utc::now() - at).num_minutes()
        ),
        None => println!("Last report: none yet"),
    }
    if let Some(error) = status.last_error {
        println!("Problem: {error}");
    }
    Ok(())
}

fn disconnect() -> Result<()> {
    let Some(connection) = Connection::load()? else {
        println!("This machine does not report to a hub.");
        return Ok(());
    };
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
            println!("Disconnected. The hub keeps this machine's costs for 30 days.");
            return Ok(());
        }
    }
    let reason = current_status(&connection)?
        .and_then(|status| status.last_error)
        .unwrap_or_else(|| "the daemon is not running".into());
    connection.delete()?;
    println!(
        "Disconnected, but the hub was not told: {reason}\nRemove this machine's token on the hub to delete its usage there."
    );
    Ok(())
}

fn token(command: &TokenCommand) -> Result<()> {
    let path = paths::hub_clients_file()?;
    // Two commands at once must not lose one's change.
    let _lock = storage::exclusive_lock(&path.with_extension("lock"))?;
    let mut clients = Clients::load(&path)
        .with_context(|| format!("read hub clients from {}", path.display()))?;
    match command {
        TokenCommand::Add { name, role } => {
            let mut random = [0_u8; 32];
            getrandom::getrandom(&mut random)
                .map_err(|error| anyhow::anyhow!("generate token: {error}"))?;
            let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
            let role = match role {
                RoleArg::Read => Role::Read,
                RoleArg::Report => Role::Report,
            };
            if let Err(error) = clients.add(name, role, &token) {
                bail!("{error}");
            }
            clients.save(&path)?;
            eprintln!(
                "Token for {name} ({}). It is shown only now; store it on that computer:",
                role_name(role)
            );
            println!("{token}");
            let bind = daemon::installed_bind()?;
            if let Some(bind) = bind.filter(|bind| !bind.ip().is_loopback()) {
                eprintln!(
                    "\nThe hub stays off: the daemon listens on {bind}, and the hub needs a loopback address such as 127.0.0.1:6736 behind an HTTPS proxy."
                );
            } else if bind.is_none() {
                eprintln!(
                    "\nNo daemon service is installed here. The hub answers only while usagestatd runs."
                );
            }
        }
        TokenCommand::List => {
            if clients.clients.is_empty() {
                println!("No tokens. The hub is off.");
            }
            for client in &clients.clients {
                println!(
                    "{}\t{}\tadded {}",
                    client.name,
                    role_name(client.role),
                    client.added_at.format("%Y-%m-%d")
                );
            }
        }
        TokenCommand::Remove { name } => {
            if !clients.remove(name) {
                bail!("no token is named {name}");
            }
            clients.save(&path)?;
            println!("Removed {name}.");
        }
    }
    Ok(())
}
