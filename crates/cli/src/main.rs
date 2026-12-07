//! `o2man` command-line entry point.
//!
//! `OpenObserve` credentials come from the environment. Run with
//! `sops exec-env "$HOME/secrets/secrets.env" 'cargo run -p o2man-cli -- ping'`.

use std::io::BufRead;
use std::process::ExitCode;
use std::str::FromStr;

use clap::{CommandFactory, Parser, Subcommand};
use o2man_shared::openobserve::tokens::RumToken;
use o2man_shared::openobserve::users::{NewUser, Role};
use o2man_shared::openobserve::{Client, Config};

/// The agent skill, embedded at build time so `--skill` and the installable
/// skill in `skills/o2man` always match.
const SKILL: &str = include_str!("../../../skills/o2man/SKILL.md");

/// Command-line interface for o2man.
#[derive(Debug, Parser)]
#[command(
    name = "o2man",
    version,
    about,
    after_help = "For AI agents: run `o2man --skill` to print the agent skill \
                  (a usage guide with rules for safe use) before using this CLI."
)]
struct Cli {
    /// Print the agent skill (a usage guide for AI agents) and exit.
    #[arg(long)]
    skill: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print a greeting.
    Greet {
        /// Name to greet.
        #[arg(default_value = "world")]
        name: String,
    },
    /// Check the `OpenObserve` connection and login, then list streams.
    Ping,
    /// Manage user accounts.
    Users {
        #[command(subcommand)]
        action: UsersAction,
    },
    /// List the built-in roles that can be assigned to users.
    Roles,
    /// Show or reset ingestion and RUM tokens.
    Tokens {
        #[command(subcommand)]
        kind: TokenKind,
    },
}

#[derive(Debug, Subcommand)]
enum UsersAction {
    /// List users in the organization.
    List,
    /// Create a user. The password is read from stdin, not the command line.
    Create {
        /// Login email for the new user.
        email: String,
        /// Built-in role, such as `viewer` or `editor`. See `o2man roles`.
        #[arg(long)]
        role: String,
        #[arg(long)]
        first_name: Option<String>,
        #[arg(long)]
        last_name: Option<String>,
        /// Read the password from the first line of stdin.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Change a user's role.
    Role {
        email: String,
        /// Built-in role to assign. See `o2man roles`.
        role: String,
    },
    /// Remove a user from the organization.
    Remove {
        email: String,
        /// Confirm the removal. Required.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum TokenKind {
    /// The ingestion passcode used to send data to `OpenObserve`.
    Ingestion {
        #[command(subcommand)]
        action: IngestionAction,
    },
    /// The RUM (browser monitoring) ingestion token.
    Rum {
        #[command(subcommand)]
        action: RumAction,
    },
}

#[derive(Debug, Subcommand)]
enum IngestionAction {
    /// Print the current ingestion passcode.
    Show,
    /// Replace the ingestion passcode. Anything using the old one stops working.
    Reset {
        /// Confirm the reset. Required.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum RumAction {
    /// Print the current RUM token.
    Show,
    /// Create a RUM token for this user.
    Create,
    /// Replace the RUM token. Anything using the old one stops working.
    Reset {
        /// Confirm the reset. Required.
        #[arg(long)]
        yes: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.skill {
        print!("{SKILL}");
        return ExitCode::SUCCESS;
    }

    let Some(command) = cli.command else {
        // Clap's own usage-error convention is exit status 2.
        let _ = Cli::command().print_help();
        return ExitCode::from(2);
    };

    let result = match command {
        Command::Greet { name } => greet(&name),
        Command::Ping => ping(),
        Command::Users { action } => users(action),
        Command::Roles => {
            print_roles();
            Ok(())
        }
        Command::Tokens { kind } => tokens(kind),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Builds an authenticated client from the environment.
fn client() -> Result<Client, String> {
    let config = Config::from_env().map_err(|err| err.to_string())?;
    Ok(Client::new(config))
}

fn greet(name: &str) -> Result<(), String> {
    let message = o2man_shared::greeting(name).map_err(|err| err.to_string())?;
    println!("{message}");
    Ok(())
}

fn ping() -> Result<(), String> {
    let client = client()?;
    let config = client.config();
    println!("Connecting to {} (org: {})", config.url(), config.org());

    let streams = client.list_streams().map_err(|err| err.to_string())?;

    println!("Connected. {} stream(s) visible:", streams.len());
    for stream in streams {
        println!("  {stream}");
    }
    Ok(())
}

fn print_roles() {
    println!("Built-in roles:");
    for role in Role::ALL {
        println!("  {role}");
    }
    println!();
    println!("Custom roles and per-resource permissions are not supported by this server.");
}

fn users(action: UsersAction) -> Result<(), String> {
    let client = client()?;
    match action {
        UsersAction::List => {
            let users = client.list_users().map_err(|err| err.to_string())?;
            if users.is_empty() {
                println!("No users.");
            }
            for user in users {
                println!("{}\t{}", user.email, user.role);
            }
            Ok(())
        }
        UsersAction::Create {
            email,
            role,
            first_name,
            last_name,
            password_stdin,
        } => {
            let role = parse_role(&role)?;
            if !password_stdin {
                return Err("pass --password-stdin and pipe the password in".to_owned());
            }
            let password = read_password_stdin()?;
            let new_user = NewUser {
                email: &email,
                password: &password,
                role,
                first_name: first_name.as_deref(),
                last_name: last_name.as_deref(),
            };
            client
                .create_user(&new_user)
                .map_err(|err| err.to_string())?;
            println!("Created {email} with role {role}.");
            Ok(())
        }
        UsersAction::Role { email, role } => {
            let role = parse_role(&role)?;
            client
                .set_user_role(&email, role)
                .map_err(|err| err.to_string())?;
            println!("Set {email} to role {role}.");
            Ok(())
        }
        UsersAction::Remove { email, yes } => {
            require_yes(yes, &format!("remove {email}"))?;
            client.remove_user(&email).map_err(|err| err.to_string())?;
            println!("Removed {email}.");
            Ok(())
        }
    }
}

fn tokens(kind: TokenKind) -> Result<(), String> {
    let client = client()?;
    match kind {
        TokenKind::Ingestion { action } => match action {
            IngestionAction::Show => {
                let token = client.ingestion_token().map_err(|err| err.to_string())?;
                println!("user:     {}", token.user);
                println!("passcode: {}", token.passcode);
                Ok(())
            }
            IngestionAction::Reset { yes } => {
                require_yes(yes, "reset the ingestion passcode")?;
                let token = client
                    .reset_ingestion_token()
                    .map_err(|err| err.to_string())?;
                println!("user:     {}", token.user);
                println!("passcode: {}", token.passcode);
                Ok(())
            }
        },
        TokenKind::Rum { action } => match action {
            RumAction::Show => client
                .rum_token()
                .map_err(|err| err.to_string())
                .map(|token| print_rum(&token)),
            RumAction::Create => client
                .create_rum_token()
                .map_err(|err| err.to_string())
                .map(|token| print_rum(&token)),
            RumAction::Reset { yes } => {
                require_yes(yes, "reset the RUM token")?;
                client
                    .reset_rum_token()
                    .map_err(|err| err.to_string())
                    .map(|token| print_rum(&token))
            }
        },
    }
}

fn print_rum(token: &RumToken) {
    println!("user:      {}", token.user);
    match &token.rum_token {
        Some(value) => println!("rum_token: {value}"),
        None => println!("rum_token: (none; run `o2man tokens rum create`)"),
    }
}

fn parse_role(name: &str) -> Result<Role, String> {
    Role::from_str(name).map_err(|err| err.to_string())
}

fn require_yes(yes: bool, action: &str) -> Result<(), String> {
    if yes {
        Ok(())
    } else {
        Err(format!("refusing to {action} without --yes"))
    }
}

/// Reads the first line of stdin, without the line ending.
fn read_password_stdin() -> Result<String, String> {
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|err| format!("could not read password from stdin: {err}"))?;
    let password = line.trim_end_matches(['\r', '\n']).to_owned();
    if password.is_empty() {
        return Err("empty password on stdin".to_owned());
    }
    Ok(password)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greet_name_defaults_to_world() {
        let cli = Cli::parse_from(["o2man", "greet"]);
        assert!(matches!(
            cli.command,
            Some(Command::Greet { ref name }) if name == "world"
        ));
    }

    #[test]
    fn ping_subcommand_parses() {
        let cli = Cli::parse_from(["o2man", "ping"]);
        assert!(matches!(cli.command, Some(Command::Ping)));
    }

    #[test]
    fn skill_flag_works_without_a_subcommand() {
        let cli = Cli::parse_from(["o2man", "--skill"]);
        assert!(cli.skill);
        assert!(cli.command.is_none());
    }

    #[test]
    fn users_create_parses_flags() {
        let cli = Cli::parse_from([
            "o2man",
            "users",
            "create",
            "a@b.io",
            "--role",
            "viewer",
            "--password-stdin",
        ]);
        assert!(matches!(
            cli.command,
            Some(Command::Users {
                action: UsersAction::Create {
                    password_stdin: true,
                    ref role,
                    ..
                }
            }) if role == "viewer"
        ));
    }

    #[test]
    fn remove_defaults_to_not_confirmed() {
        let cli = Cli::parse_from(["o2man", "users", "remove", "a@b.io"]);
        assert!(matches!(
            cli.command,
            Some(Command::Users {
                action: UsersAction::Remove { yes: false, .. }
            })
        ));
    }

    #[test]
    fn token_reset_requires_explicit_yes_flag_to_run() {
        assert!(require_yes(false, "reset").is_err());
        assert!(require_yes(true, "reset").is_ok());
    }

    #[test]
    fn rum_create_parses() {
        let cli = Cli::parse_from(["o2man", "tokens", "rum", "create"]);
        assert!(matches!(
            cli.command,
            Some(Command::Tokens {
                kind: TokenKind::Rum {
                    action: RumAction::Create
                }
            })
        ));
    }

    #[test]
    fn embedded_skill_has_frontmatter_name() {
        assert!(SKILL.starts_with("---\nname: o2man\n"));
    }

    #[test]
    fn help_points_agents_at_skill_flag() {
        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("o2man --skill"));
        assert!(help.contains("--skill"));
    }
}
