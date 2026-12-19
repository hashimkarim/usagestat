//! `usagestat hub`: who may read this machine's usage from elsewhere.
use crate::daemon;
use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use usagestat_core::hub::{Clients, Role};
use usagestat_core::{paths, storage};

#[derive(Debug, Subcommand)]
pub(super) enum HubCommand {
    /// Manage access tokens; changes apply at once, without a restart
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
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
    let HubCommand::Token { command } = command;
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
