use application::auth::tokens;
use application::error::ApplicationError;
use clap::{Parser, Subcommand};
use shared::node_config::NodeConfig;
use std::{
    io::{BufRead, BufReader, Error, ErrorKind},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use uuid::Uuid;

#[derive(Parser)]
#[command(author, version, about)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Serve {
        #[arg(long = "port", short = 'p')]
        port: Option<u16>,
        #[arg(long = "node-port", short = 'n')]
        node_port: Option<u16>,
        #[arg(long = "skip-node-run", short = 's', default_value_t = false)]
        skip_node_run: bool,
    },
    Token {
        #[command(subcommand)]
        command: TokenCommands,
    },
}

#[derive(Subcommand)]
enum TokenCommands {
    Mint {
        #[arg(long)]
        email: String,
        #[arg(long)]
        label: Option<String>,
    },
    List {
        #[arg(long)]
        email: String,
    },
    Revoke {
        #[arg(long)]
        email: String,
        #[arg(long)]
        id: Uuid,
    },
}

fn describe_error(err: &ApplicationError) -> String {
    match err {
        ApplicationError::NotFound(message)
        | ApplicationError::BadRequest(message)
        | ApplicationError::Conflict(message)
        | ApplicationError::UnprocessableEntity(message)
        | ApplicationError::Internal(message) => message.clone(),
        ApplicationError::Forbidden => "Forbidden".to_string(),
        ApplicationError::Unauthorized => "Unauthorized".to_string(),
        ApplicationError::ServiceUnavailable => "Service unavailable".to_string(),
    }
}

fn optional_field(value: Option<&str>) -> &str {
    value.unwrap_or("-")
}

/// Token commands talk to the database directly, so their stdout carries only
/// the documented payload: no banner, no log path, no log file.
fn run_token_command(command: TokenCommands) {
    let result = match command {
        TokenCommands::Mint { email, label } => {
            tokens::mint_for_email(&email, label).map(|minted| {
                println!("id: {}", minted.id);
                println!("token: {}", minted.token);
                println!("expires_at: {}", minted.expires_at);
                if let Some(label) = minted.label.as_deref() {
                    println!("label: {}", label);
                }
            })
        }
        TokenCommands::List { email } => tokens::list_for_email(&email).map(|listed| {
            for token in listed {
                println!(
                    "{}  label={}  created_at={}  expires_at={}  last_used_at={}  revoked_at={}",
                    token.id,
                    optional_field(token.label.as_deref()),
                    token.created_at,
                    token.expires_at,
                    optional_field(token.last_used_at.map(|value| value.to_string()).as_deref()),
                    optional_field(token.revoked_at.map(|value| value.to_string()).as_deref()),
                );
            }
        }),
        TokenCommands::Revoke { email, id } => tokens::revoke_for_email(&email, id).map(|()| {
            println!("revoked {}", id);
        }),
    };

    if let Err(err) = result {
        eprintln!("{}", describe_error(&err));
        std::process::exit(1);
    }
}

fn resolve_node_build_dir() -> Result<PathBuf, Error> {
    let current_dir = std::env::current_dir()?;
    let node_build_dir = current_dir.join("node_build");

    if !node_build_dir.exists() {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!(
                "Node server directory was not found at {}",
                node_build_dir.display()
            ),
        ));
    }

    if !node_build_dir.is_dir() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!(
                "Node server path is not a directory: {}",
                node_build_dir.display()
            ),
        ));
    }

    for required_path in ["index.js", "handler.js", "server"] {
        let required_path = node_build_dir.join(required_path);
        if !required_path.exists() {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Node server build is missing required path: {}",
                    required_path.display()
                ),
            ));
        }
    }

    if !node_build_dir.join("server").is_dir() {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "Node server build path is not a directory: {}",
                node_build_dir.join("server").display()
            ),
        ));
    }

    Ok(node_build_dir)
}

fn log_node_server_warning_banner(message: &str) {
    let border = "=".repeat(88);
    log::warn!("{}", border);
    log::warn!("NODE SERVER WARNING");
    log::warn!("{}", message);
    log::warn!("{}", border);
}

#[rocket::main]
async fn main() -> Result<(), Error> {
    let cli = Cli::parse();

    // The serve path initializes logging before migrations so a migration
    // failure reaches the log file; token commands stay silent so their
    // stdout carries only the documented payload.
    if matches!(&cli.command, Commands::Serve { .. }) {
        api::init_logging();
    }

    infrastructure::run_migrations_once()
        .inspect_err(|e| log::error!("Failed to run database migrations: {}", e))?;

    match cli.command {
        Commands::Serve {
            port,
            node_port,
            skip_node_run,
        } => {
            // Print version on startup
            println!(
                "Rust Profile Management Backend v{}",
                env!("CARGO_PKG_VERSION")
            );

            let rocket_port_env = std::env::var("ROCKET_PORT")
                .ok()
                .and_then(|p| p.parse::<u16>().ok());
            let server_port = port.or(rocket_port_env).unwrap_or(8000);

            let node_port = node_port.unwrap_or_else(|| {
                loop {
                    let port = rand::random::<u16>() % (65535 - 1024) + 1024;
                    if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                        break port;
                    }
                }
            });

            let mut stdout_thread = None;
            let mut stderr_thread = None;

            if !skip_node_run {
                let node_build_dir = resolve_node_build_dir().map_err(|err| {
                    log_node_server_warning_banner(&format!(
                        "The Rust server could not load the Node server under 'node_build'. {}",
                        err
                    ));
                    err
                })?;
                let port_env = format!("PORT={}", node_port);
                let node_build_dir_arg = node_build_dir.to_string_lossy().into_owned();
                let node_child = Command::new("env")
                    .args([port_env.as_str(), "node", node_build_dir_arg.as_str()])
                    .stderr(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(|err| {
                        log_node_server_warning_banner(&format!(
                            "The Rust server could not load the Node server under '{}'. {}",
                            node_build_dir.display(),
                            err
                        ));
                        err
                    })?;

                let node_stdout = node_child
                    .stdout
                    .ok_or_else(|| Error::other("Could not capture standard output."))?;
                let mut stdout_reader = BufReader::new(node_stdout);

                let node_stderr = node_child
                    .stderr
                    .ok_or_else(|| Error::other("Could not capture standard error."))?;
                let mut stderr_reader = BufReader::new(node_stderr);

                let (node_ready_sender, node_ready_receiver) = mpsc::channel();

                // TODO: Should panic on error?
                stderr_thread = Some(thread::spawn(move || {
                    let mut line = String::new();

                    loop {
                        let stderr_result = stderr_reader.read_line(&mut line);
                        match stderr_result {
                            Ok(0) => break,
                            Ok(_) => {
                                print!("[NODE SERVER STDERR] {}", line);
                                line.clear();
                            }
                            Err(e) => {
                                eprintln!("[NODE SERVER STDERR] Error reading stderr: {}", e);
                                break;
                            }
                        }
                    }
                }));

                stdout_thread = Some(thread::spawn(move || {
                    let mut line = String::new();
                    let mut node_ready_sender = Some(node_ready_sender);

                    loop {
                        let stdout_result = stdout_reader.read_line(&mut line);
                        match stdout_result {
                            Ok(0) => break,
                            Ok(_) => {
                                if line.contains("Listening on ") {
                                    let _ = node_ready_sender.take().map(|sender| sender.send(()));
                                }
                                print!("[NODE SERVER STDOUT] {}", line);
                                line.clear();
                            }
                            Err(e) => {
                                eprintln!("[NODE SERVER STDOUT] Error reading stdout: {}", e);
                                break;
                            }
                        }
                    }
                }));

                match node_ready_receiver.recv_timeout(Duration::from_secs(30)) {
                    Ok(()) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        log_node_server_warning_banner(
                            "The Rust server could not load the Node server under 'node_build'. Timed out waiting for Node server readiness.",
                        );
                        return Err(Error::new(
                            ErrorKind::TimedOut,
                            "Timed out waiting for Node server readiness.",
                        ));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        log_node_server_warning_banner(
                            "The Rust server could not load the Node server under 'node_build'. Node server exited before signaling readiness.",
                        );
                        return Err(Error::new(
                            ErrorKind::BrokenPipe,
                            "Node server exited before signaling readiness.",
                        ));
                    }
                }
            }

            let api_key = std::env::var("GEMINI_API_KEY").ok();
            let model =
                std::env::var("GEMINI_MODEL").unwrap_or_else(|_| "gemini-3.5-flash".to_string());
            let llm_client: Arc<dyn api::llm::LlmClient + Send + Sync> =
                Arc::new(api::llm::GeminiClient::new(api_key, model));

            let _ = api::build_rocket_with_llm_client(
                api::realtime::Hub::new(),
                NodeConfig { port: node_port },
                llm_client,
            )
            .configure(rocket::Config::figment().merge(("port", server_port)))
            .launch()
            .await;

            if let Some(stdout_thread) = stdout_thread {
                stdout_thread.join().unwrap();
            }

            if let Some(stderr_thread) = stderr_thread {
                stderr_thread.join().unwrap();
            }
        }
        Commands::Token { command } => run_token_command(command),
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    mod token_cli {
        use super::*;

        #[test]
        fn mint_parses_email_and_label() {
            let cli = Cli::try_parse_from([
                "app",
                "token",
                "mint",
                "--email",
                "owner@example.com",
                "--label",
                "agent",
            ])
            .unwrap_or_else(|err| panic!("mint parse failed: {}", err));

            match cli.command {
                Commands::Token {
                    command: TokenCommands::Mint { email, label },
                } => {
                    assert_eq!(email, "owner@example.com");
                    assert_eq!(label.as_deref(), Some("agent"));
                }
                _ => panic!("expected token mint"),
            }
        }

        #[test]
        fn list_and_revoke_parse() {
            let cli = Cli::try_parse_from(["app", "token", "list", "--email", "owner@example.com"])
                .unwrap_or_else(|err| panic!("list parse failed: {}", err));
            assert!(matches!(
                cli.command,
                Commands::Token {
                    command: TokenCommands::List { .. }
                }
            ));

            let id = "0190b7e2-6c1f-7a3b-9d55-1f4c2a8b7e90";
            let cli = Cli::try_parse_from([
                "app",
                "token",
                "revoke",
                "--email",
                "owner@example.com",
                "--id",
                id,
            ])
            .unwrap_or_else(|err| panic!("revoke parse failed: {}", err));
            match cli.command {
                Commands::Token {
                    command: TokenCommands::Revoke { email, id: parsed },
                } => {
                    assert_eq!(email, "owner@example.com");
                    assert_eq!(parsed.to_string(), id);
                }
                _ => panic!("expected token revoke"),
            }
        }

        #[test]
        fn mint_requires_an_email() {
            let err = Cli::try_parse_from(["app", "token", "mint"])
                .err()
                .expect("email required");
            assert!(matches!(
                err.kind(),
                clap::error::ErrorKind::MissingRequiredArgument
            ));
        }

        #[test]
        fn revoke_rejects_a_non_uuid_id() {
            let err = Cli::try_parse_from([
                "app",
                "token",
                "revoke",
                "--email",
                "owner@example.com",
                "--id",
                "nope",
            ])
            .err()
            .expect("uuid required");
            assert!(matches!(
                err.kind(),
                clap::error::ErrorKind::ValueValidation
            ));
        }
    }

    #[test]
    fn verify_cli() {
        Cli::command().debug_assert();
    }

    #[test]
    fn test_version_from_cargo() {
        let version = env!("CARGO_PKG_VERSION");
        assert!(!version.is_empty());
        assert_eq!(version, "0.5.0");
    }

    #[test]
    fn test_cli_version_flag_exists() {
        // This test verifies that the Cli struct has version enabled
        // The actual --version functionality is handled by clap
        use clap::error::ErrorKind;
        let cli_result = Cli::try_parse_from(["test", "--version"]);
        match cli_result {
            Err(err) => {
                // --version should cause clap to display version and exit
                assert!(matches!(err.kind(), ErrorKind::DisplayVersion));
            }
            Ok(_) => panic!("--version should cause clap to exit with DisplayVersion error"),
        }
    }
}
