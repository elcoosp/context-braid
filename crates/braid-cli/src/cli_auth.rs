//! The `braid auth` implementation (M74 T4, `docs/milestones/M74.md`):
//! "Settings UI/CLI: connect/disconnect accounts, test connection." The
//! connect arm drives the GitHub device flow against the credential vault;
//! `status` and `test` answer from the resolved credential chain with the
//! M74 redaction guarantees (no token value ever reaches the terminal).

use clap::Subcommand;

/// The `braid auth` subcommands (M74 T4): connect/disconnect accounts,
/// show the stored credential, and test the connection.
#[derive(Subcommand)]
pub enum AuthCommand {
    /// Sign in via the GitHub device flow: prints the one-time code and the
    /// verification URL, then polls until the user finishes in the browser.
    Connect {
        /// The GitHub App client id (falls back to
        /// `BRAID_GITHUB_CLIENT_ID`; the app is user-configured, INV-08).
        #[arg(long, value_name = "CLIENT_ID")]
        client_id: Option<String>,
    },
    /// Remove the stored forge credential from the vault.
    Disconnect,
    /// Show the resolved credential's source, shape and scopes (redacted).
    Status,
    /// Verify the resolved credential against `GET /user` (network).
    Test {
        /// The API root to verify against (github.com by default).
        #[arg(long, value_name = "API_ROOT")]
        api_root: Option<String>,
    },
}

use anyhow::{Result, anyhow};
use braid_git::device_flow::DeviceFlowClient;
use braid_git::vault::{ForgeVault, verify_github_token};
use braid_platform::secrets::default_secret_store;

/// The GitHub App client id environment variable: the app is
/// user-configured and local-first (INV-08 — the CLI never ships a
/// built-in OAuth client), so the id comes from the operator.
const CLIENT_ID_ENV: &str = "BRAID_GITHUB_CLIENT_ID";
/// The default GitHub API root.
const GITHUB_API_ROOT: &str = "https://api.github.com";

/// Runs one `braid auth` subcommand (M74 T4).
///
/// # Errors
///
/// Operation failures surface as CLI errors; every token-shaped value is
/// rendered through the vault's redaction helpers (M74 A3).
pub fn run_auth_command(command: &AuthCommand) -> Result<()> {
    let vault = ForgeVault::new(default_secret_store());
    match command {
        AuthCommand::Connect { client_id } => {
            let client_id = client_id
                .clone()
                .or_else(|| std::env::var(CLIENT_ID_ENV).ok())
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| {
                    anyhow!(
                        "no GitHub App client id: pass --client-id or set {CLIENT_ID_ENV} (the device flow needs your own GitHub App, see docs/milestones/M74.md)"
                    )
                })?;
            connect(&vault, &client_id)
        }
        AuthCommand::Disconnect => {
            vault.clear_github_token().map_err(|e| anyhow!("{e}"))?;
            println!("forge credential removed from the vault");
            Ok(())
        }
        AuthCommand::Status => {
            status(&vault);
            Ok(())
        }
        AuthCommand::Test { api_root } => {
            let root = api_root
                .clone()
                .unwrap_or_else(|| GITHUB_API_ROOT.to_string());
            test_connection(&vault, &root)
        }
    }
}

fn connect(vault: &ForgeVault, client_id: &str) -> Result<()> {
    let client = DeviceFlowClient::new(client_id).map_err(|e| anyhow!("{e}"))?;
    let start = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(client.start())
        .map_err(|e| anyhow!("{e}"))?;
    println!("1. open {}", start.verification_uri);
    println!("2. enter the code: {}", start.user_code);
    println!("waiting for authorization (Ctrl-C to abort)…");
    let mut interval = start.interval;
    let granted = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            // the loop breaks with Result<GrantedToken, anyhow::Error>
            loop {
                tokio::time::sleep(interval).await;
                match client.poll(&start.device_code).await {
                    // Pending and slow-down keep looping; the sleep at the
                    // top applies the interval each iteration.
                    Ok(braid_git::device_flow::PollOutcome::Pending) => {}
                    Ok(braid_git::device_flow::PollOutcome::SlowDown { interval: slower }) => {
                        interval = slower;
                    }
                    Ok(braid_git::device_flow::PollOutcome::Denied) => {
                        break Err(anyhow!("sign-in declined — nothing was stored"));
                    }
                    Ok(braid_git::device_flow::PollOutcome::Authorized(granted)) => {
                        break Ok(granted);
                    }
                    Err(e) => break Err(anyhow!("{e}")),
                }
            }
        });
    let granted = granted?;
    let stored = braid_git::vault::StoredGithubToken {
        access_token: granted.access_token,
        refresh_token: granted.refresh_token,
        expires_at_ms: granted.expires_at_ms,
        scopes: granted.scopes,
    };
    vault
        .store_github_token(&stored)
        .map_err(|e| anyhow!("{e}"))?;
    println!(
        "forge credential stored in the vault ({})",
        stored.summary()
    );
    Ok(())
}

fn status(vault: &ForgeVault) {
    match vault.github_token() {
        Ok(Some(stored)) => {
            println!("vault: holds a forge credential — {}", stored.summary());
            println!("store persistent: {}", vault.store_is_persistent());
        }
        Ok(None) => {
            println!("vault: empty (the credential chain falls back to GH_TOKEN / gh hosts.yml)");
            println!("store persistent: {}", vault.store_is_persistent());
        }
        Err(e) => println!("vault: unavailable ({e})"),
    }
    let resolved = braid_git::vault::resolve_credential_chain(Some(vault));
    match resolved {
        Some(cred) => println!("active credential source: {:?}", cred.source),
        None => println!("active credential source: none"),
    }
}

fn test_connection(vault: &ForgeVault, api_root: &str) -> Result<()> {
    let resolved = braid_git::vault::resolve_credential_chain(Some(vault))
        .ok_or_else(|| anyhow!("no credential to test: connect first (`braid auth connect`)"))?;
    let verified = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(verify_github_token(api_root, &resolved.token));
    match verified {
        Ok(account) => {
            println!(
                "connection verified as {} (source: {:?})",
                account.login, resolved.source
            );
            if !account.scopes.is_empty() {
                println!("granted scopes: {}", account.scopes.join(", "));
            }
            Ok(())
        }
        Err(braid_git::ForgeError::Auth) => Err(anyhow!(
            "credential rejected (401) — reconnect with `braid auth connect`"
        )),
        Err(other) => Err(anyhow!("connection test failed: {other}")),
    }
}
