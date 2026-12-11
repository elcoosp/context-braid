//! The `braid drop` subcommand (M136 T1/T3, `docs/milestones/M136.md`):
//! the scriptable surface over the session-upload seam — list outstanding
//! sessions, revoke them (A2: "Revoking from the UI invalidates
//! outstanding prompts within 1 minute") and relay one archive upload
//! through the configured transport with a session token.
//!
//! The session token is read from `BRAID_DROP_TOKEN` or `--token-stdin`
//! — never from argv, so it never appears on a process command line (the
//! M136 "Why this matters" finding). The vault credential stays inside
//! the process: the relay sink presents it on the wire, the session
//! secret never does.

use anyhow::{Context as _, Result, anyhow, bail};
use braid_daemon::drop_auth::{
    DropSessionRegistry, DropSessionScope, DropUploadSink, GitHubReleaseUploadSink, relay_upload,
};
use braid_daemon::drop_inbox::{load_settings_with_store, sanitize_zip_name};
use braid_daemon::drop_prompt::{
    DropCapability, DropPromptInputs, DropPromptManifest, manifest_key, record_manifest_use,
    render_prompt, verify_manifest,
};
use braid_daemon::drop_transport::{DropHttp, DropSettings, ReqwestDropHttp};
use braid_platform::secrets::SecretStore;
use clap::{Parser, Subcommand};
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// The `braid drop` argument surface (M136).
#[derive(Debug, Parser)]
#[command(
    name = "braid drop",
    about = "Manage Drop Inbox upload sessions (M136)"
)]
pub struct DropArgs {
    #[command(subcommand)]
    pub command: DropSubcommand,
}

/// The `braid drop` subcommands (M136/M137).
#[derive(Debug, Subcommand)]
pub enum DropSubcommand {
    /// List the outstanding session upload tokens (ids, scope, expiry).
    Sessions,
    /// Revoke outstanding sessions: all of them, or one by id.
    Revoke {
        /// The session id to revoke; omit to revoke everything.
        id: Option<String>,
    },
    /// Relay one archive upload through the configured transport with a
    /// session token (from `BRAID_DROP_TOKEN` or `--token-stdin`).
    Upload {
        /// The archive file to upload (its basename becomes the asset
        /// name and must be a sanitized `.zip` name).
        #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
        file: PathBuf,
        /// Read the session token from stdin's first line instead of the
        /// environment variable.
        #[arg(long)]
        token_stdin: bool,
        /// Override the asset name (default: the file's basename).
        #[arg(long, value_name = "NAME")]
        asset_name: Option<String>,
        /// The M137 prompt manifest blob the prompt delivered (hex JSON);
        /// verified and consumed exactly once (A2: prompts expire and
        /// cannot be replayed).
        #[arg(long, value_name = "BLOB")]
        manifest: Option<String>,
    },
    /// Generate the agent-facing Drop prompt (M137 T1–T3): the template
    /// for the platform capability, a fresh session credential and the
    /// signed manifest. The credential is concealed unless `--reveal`.
    Prompt {
        /// The capability the agent's platform has
        /// (`shell` | `python` | `no-network`).
        #[arg(long, value_enum, value_name = "CAP")]
        capability: CapabilityArg,
        /// The project display name (default: the drop repo's slug tail).
        #[arg(long, value_name = "NAME")]
        project: Option<String>,
        /// Show the session credential (concealed output is the default,
        /// T3).
        #[arg(long)]
        reveal: bool,
    },
    /// Mint a one-time relay upload URL (M138 T2): the signed grant an
    /// agent posts to once. Requires the relay transport configured and
    /// the relay secret in the vault (`relay/secret`).
    RelayMint {
        /// The archive display name (a sanitized `.zip` basename).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// The grant TTL in minutes (capped at 60).
        #[arg(long, value_name = "MINUTES", default_value_t = 30)]
        ttl_minutes: u64,
        /// Declare the payload encrypted client-side (recommended; the
        /// plaintext mode prints an explicit warning).
        #[arg(long)]
        encrypted: bool,
    },
}

/// The prompt capability argument (M137 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum CapabilityArg {
    /// A shell is available (zip/sha256sum and the `braid` CLI).
    Shell,
    /// Only Python is available.
    Python,
    /// No network: the watched folder receives the archive.
    NoNetwork,
}

impl CapabilityArg {
    /// The generator capability.
    #[must_use]
    pub fn drop_capability(self) -> DropCapability {
        match self {
            Self::Shell => DropCapability::Shell,
            Self::Python => DropCapability::Python,
            Self::NoNetwork => DropCapability::NoNetwork,
        }
    }
}

/// Everything the handler needs (M24 discipline: tests inject the fakes,
/// the production command wires the real store/HTTP seam).
pub struct DropContext {
    /// The secret store (session registry + vault credentials).
    pub store: Arc<dyn SecretStore>,
    /// The parsed `drop.json` settings (None: unconfigured).
    pub settings: Option<DropSettings>,
    /// The resolved vault bearer for GitHub transports.
    pub bearer: Option<String>,
    /// The transport HTTP seam (None: the production reqwest client).
    pub http: Option<Arc<dyn DropHttp>>,
}

impl DropContext {
    /// The production context: the real store, the real `drop.json`.
    ///
    /// # Errors
    ///
    /// Fails when the HTTP client cannot be built.
    pub fn production() -> Result<Self> {
        let store = braid_platform::secrets::default_secret_store();
        let (settings, bearer) = load_settings_with_store(store.as_ref())
            .map_or((None, None), |(settings, token)| (Some(settings), token));
        let http = Arc::new(ReqwestDropHttp::new(
            reqwest::Client::builder()
                .user_agent("contextbraid-cli")
                .build()
                .context("failed to build the drop relay HTTP client")
                .map_err(|err| anyhow!("{err}"))?,
        ));
        Ok(Self {
            store,
            settings,
            bearer,
            http: Some(http),
        })
    }
}

/// Runs the `braid drop` invocation against the production context.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any registry/relay failure.
pub fn run_drop_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("drop".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = DropArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let context = DropContext::production()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| anyhow!("drop relay runtime: {err}"))?
        .block_on(run_drop(&args, &context))
}

/// The wall-clock now in epoch milliseconds (the registry's timestamps).
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u64, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The injectable handler (tests drive it against fakes).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any registry/relay failure.
pub async fn run_drop(args: &DropArgs, context: &DropContext) -> Result<()> {
    let registry = DropSessionRegistry::new(context.store.clone());
    match &args.command {
        DropSubcommand::Sessions => {
            let sessions = registry.outstanding(now_ms())?;
            if sessions.is_empty() {
                println!("no outstanding drop upload sessions (M136)");
                return Ok(());
            }
            println!("outstanding drop upload sessions (M136):");
            for record in sessions {
                println!(
                    "  {} — {} release {}, expires in {} ms",
                    record.id,
                    record.repo,
                    record.release_id,
                    record.expires_at_ms.saturating_sub(now_ms())
                );
            }
            println!("revoke with `braid drop revoke [id]`");
            Ok(())
        }
        DropSubcommand::Revoke { id } => {
            if let Some(id) = id {
                if registry.revoke(id)? {
                    println!("revoked {id} — outstanding prompts stop validating immediately (A2)");
                } else {
                    println!("{id} was not an outstanding session");
                }
            } else {
                let count = registry.revoke_all()?;
                println!(
                    "revoked {count} outstanding session(s) — every outstanding prompt stops validating immediately (A2)"
                );
            }
            Ok(())
        }
        DropSubcommand::Upload {
            file,
            token_stdin,
            asset_name,
            manifest,
        } => {
            let sink = relay_sink(context)?;
            let manifest_doc = match manifest {
                Some(blob) => Some(verified_manifest(context, blob)?),
                None => None,
            };
            let asset = match asset_name.clone() {
                Some(name) => sanitize_zip_name(&name)
                    .ok_or_else(|| anyhow!("the asset name must be a sanitized `.zip` basename"))?,
                None => sanitize_zip_name(
                    file.file_name()
                        .and_then(|name| name.to_str())
                        .ok_or_else(|| anyhow!("the upload file carries no usable basename"))?,
                )
                .ok_or_else(|| anyhow!("the upload file must be a sanitized `.zip` name"))?,
            };
            let secret = read_session_secret(*token_stdin)?;
            let body = std::fs::read(file)
                .map_err(|err| anyhow!("cannot read {}: {err}", file.display()))?;
            let uploaded = relay_upload(
                &registry,
                sink.as_ref(),
                &session_id(&secret)?,
                &secret,
                now_ms(),
                &asset,
                body,
            )
            .await?;
            if let Some(doc) = &manifest_doc {
                record_manifest_use(context.store.as_ref(), doc, now_ms())?;
            }
            println!(
                "uploaded {asset} (asset id {}) — the session is consumed (INV-14){}",
                uploaded.asset_id,
                manifest_doc.map_or_else(String::new, |doc| format!(
                    " and manifest {} recorded (A2: prompts cannot be replayed)",
                    doc.prompt_id
                ))
            );
            Ok(())
        }
        DropSubcommand::Prompt {
            capability,
            project,
            reveal,
        } => {
            let output =
                render_prompt_command(context, capability.drop_capability(), project.as_deref())?;
            println!(
                "{}",
                if *reveal {
                    output.revealed()
                } else {
                    output.concealed()
                }
            );
            Ok(())
        }
        DropSubcommand::RelayMint {
            name,
            ttl_minutes,
            encrypted,
        } => relay_mint_command(context, name.as_deref(), *ttl_minutes, *encrypted),
    }
}

/// The relay-mint path (M138 T2): resolves the relay endpoint and the
/// vault-held shared secret, mints the one-time upload grant and prints
/// the agent-facing snippet (plaintext mode carries the explicit
/// warning, T1).
fn relay_mint_command(
    context: &DropContext,
    name: Option<&str>,
    ttl_minutes: u64,
    encrypted: bool,
) -> Result<()> {
    let endpoint = braid_daemon::drop_relay::relay_endpoint(context.settings.as_ref())?;
    let ttl_ms = ttl_minutes
        .checked_mul(60_000)
        .ok_or_else(|| anyhow!("the ttl in minutes overflows"))?;
    if ttl_ms == 0 || ttl_ms > braid_daemon::drop_relay::MAX_GRANT_TTL_MS {
        bail!(
            "the grant TTL must be within {} minutes (T2)",
            braid_daemon::drop_relay::MAX_GRANT_TTL_MS / 60_000
        );
    }
    let name = name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("the grant needs --name (a sanitized `.zip` basename)"))?;
    let secret = braid_daemon::drop_relay::relay_secret(context.store.as_ref())?;
    let minter = braid_daemon::drop_relay::RelayUploadMinter::new(secret)?;
    let grant = minter.mint(
        &endpoint,
        name,
        braid_daemon::drop_relay::MAX_GRANT_BYTES,
        ttl_ms,
        encrypted,
        now_ms(),
    )?;
    println!(
        "minted a one-time relay upload grant for {endpoint} (expires in {} ms, cap {} bytes)",
        grant.expires_at_ms.saturating_sub(now_ms()),
        grant.max_bytes
    );
    print!("{}", braid_daemon::drop_relay::relay_upload_snippet(&grant));
    Ok(())
}

/// Verifies the presented manifest (M137 T2/A2): the signature must match
/// the store key, the manifest must be live and it must name the same
/// drop destination as the configured transport.
fn verified_manifest(context: &DropContext, blob: &str) -> Result<DropPromptManifest> {
    let key = manifest_key(context.store.as_ref())?;
    let doc = DropPromptManifest::from_blob(blob)?;
    let now = now_ms();
    verify_manifest(&doc, &key, now)?;
    let Some(DropSettings::GitHubRelease { repo, release_id }) = &context.settings else {
        bail!("no github_release transport configured for the manifest scope");
    };
    if doc.repo != *repo || doc.release_id != *release_id {
        bail!(
            "the manifest names {} release {}, but the transport is {} release {release_id} (T2: unknown uploads are rejected)",
            doc.repo,
            doc.release_id,
            repo
        );
    }
    Ok(doc)
}

/// The prompt generation path (M137): resolves the scope from the
/// configured transport, mints a fresh session credential and renders the
/// capability template.
fn render_prompt_command(
    context: &DropContext,
    capability: DropCapability,
    project: Option<&str>,
) -> Result<braid_daemon::drop_prompt::DropPromptOutput> {
    let now = now_ms();
    let scope = match (&context.settings, capability) {
        (Some(DropSettings::GitHubRelease { repo, release_id }), _) => DropSessionScope {
            repo: repo.clone(),
            release_id: *release_id,
        },
        (Some(DropSettings::Folder { root, .. }), DropCapability::NoNetwork) => DropSessionScope {
            repo: root.display().to_string(),
            release_id: 0,
        },
        (Some(DropSettings::Folder { .. }), _) => bail!(
            "the {cap} capability uploads through the github_release transport — configure drop.json (or use no-network)",
            cap = capability.name()
        ),
        _ => bail!(
            "no drop transport configured — the {cap} prompt needs drop.json (or use no-network with a folder)",
            cap = capability.name()
        ),
    };
    let registry = DropSessionRegistry::new(context.store.clone());
    let token = braid_daemon::drop_auth::prompt_credential(&registry, scope.clone(), now)?;
    let key = manifest_key(context.store.as_ref())?;
    let manifest = DropPromptManifest::sign(
        &scope,
        now,
        braid_daemon::drop_auth::MAX_SESSION_TTL_MS,
        &key,
    )?;
    let folder_hint = match (&context.settings, capability) {
        (Some(DropSettings::Folder { root, .. }), DropCapability::NoNetwork) => Some(root.clone()),
        _ => None,
    };
    let project = project.map_or_else(
        || {
            scope
                .repo
                .split('/')
                .next_back()
                .unwrap_or("project")
                .to_string()
        },
        str::to_string,
    );
    let inputs = DropPromptInputs {
        project,
        scope,
        token_id: token.id.clone(),
        token_secret: token.secret.clone(),
        manifest,
        folder_hint,
    };
    Ok(render_prompt(capability, &inputs))
}

/// The sink the relay presents: only the audited GitHub-release transport
/// accepts relayed uploads today; every other transport is an honest
/// refusal, not a silent guess (INV-15).
fn relay_sink(context: &DropContext) -> Result<Arc<dyn DropUploadSink>> {
    let Some(DropSettings::GitHubRelease { repo, release_id }) = &context.settings else {
        bail!(
            "the upload relay currently supports the github_release transport (configure drop.json)"
        );
    };
    let bearer = context
        .bearer
        .clone()
        .ok_or_else(|| anyhow!("the github_release transport requires a vault credential (M74)"))?;
    let http = context
        .http
        .clone()
        .ok_or_else(|| anyhow!("no transport HTTP seam configured"))?;
    Ok(Arc::new(GitHubReleaseUploadSink::new(
        http,
        repo.as_str(),
        *release_id,
        bearer,
    )))
}

/// The session secret comes from `BRAID_DROP_TOKEN` or stdin's first
/// line — never argv (the M136 "Why this matters" finding).
fn read_session_secret(token_stdin: bool) -> Result<String> {
    if token_stdin {
        let line = std::io::stdin()
            .lock()
            .lines()
            .next()
            .transpose()
            .map_err(|err| anyhow!("reading the session token from stdin failed: {err}"))?;
        let secret = line.unwrap_or_default();
        if secret.trim().is_empty() {
            bail!("stdin carried no session token");
        }
        return Ok(secret.trim().to_string());
    }
    let secret = std::env::var("BRAID_DROP_TOKEN").unwrap_or_default();
    if secret.trim().is_empty() {
        bail!(
            "no session token: set BRAID_DROP_TOKEN (or pass --token-stdin) — tokens are never accepted on the command line"
        );
    }
    Ok(secret.trim().to_string())
}

/// The session id rides the token string as `<id>:<secret>` — the prompt
/// template (M137) renders exactly that contract.
fn session_id(secret: &str) -> Result<String> {
    let (id, _) = secret
        .split_once(':')
        .ok_or_else(|| anyhow!("the session credential must be <id>:<secret>"))?;
    Ok(id.to_string())
}
