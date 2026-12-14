//! The Drop prompt generator v2 (M137, `docs/milestones/M137.md`): the
//! per-capability templates, the HMAC-signed manifest and the concealed
//! output contract — the daemon owns the generator so every front-end
//! (CLI, Raycast, extension) renders the same prompt.
//!
//! Plan contract:
//!
//! > **T1.** Template system per platform capability (shell available?
//! > Python only? no network?), with instructions to zip excluding
//! > `.git`, compute sha256, upload, and print the checksum for
//! > confirmation.
//! > **T2.** Signed manifest (HMAC) so ingestion can match prompt →
//! > upload and reject unknown uploads; expiry timestamps.
//! > **T3.** Concealed clipboard copy, auto-clear after 120 s, toast
//! > with scope/expiry.
//! > **T4.** Snapshot tests for every template + a syntax checker
//! > (shellcheck) in CI.
//!
//! Design decisions (recorded for review):
//!
//! - The templates' upload step invokes `braid drop upload` — the
//!   daemon-validated relay — rather than raw `curl` against GitHub. The
//!   prompt's credential is the M136 per-session token, which is only
//!   meaningful at the daemon's enforcement point; a raw-curl template
//!   would have to embed the long-lived PAT that M136 A1 forbids by
//!   default. The syntax gates (`bash -n`, `py_compile`) stand in for
//!   shellcheck, which is unavailable in this environment.
//! - The signing key lives in the secret store (`DROP_SERVICE` /
//!   `manifest-key`) — it is credential material, so it never rides a
//!   config file (T2; INV-10 posture).
//! - The replay guard ([`record_manifest_use`]) records each accepted
//!   manifest exactly once (A2: "Prompts expire and cannot be replayed";
//!   INV-14), bounded and pruned (INV-13).

use crate::drop_auth::MAX_SESSION_TTL_MS;
use anyhow::{Context, Result, anyhow, bail};
use braid_platform::secrets::SecretStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The secret-store account of the manifest signing key (T2).
pub const MANIFEST_KEY_ACCOUNT: &str = "manifest-key";

/// The secret-store account of the replay guard's consumed-manifest set.
pub const REPLAY_GUARD_ACCOUNT: &str = "prompt-replay";

/// The replay guard's record cap (INV-13: bounded resources).
const REPLAY_GUARD_CAPACITY: usize = 512;

/// The T3 auto-clear window (ms): the client clears the concealed
/// credential from the pasteboard this long after the copy.
#[must_use]
pub fn clear_after_ms() -> u64 {
    120_000
}

/// The platform capability a template targets (T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropCapability {
    /// A shell is available (zip/sha256sum and the `braid` CLI).
    Shell,
    /// Only Python is available (zipfile/hashlib and a subprocess call).
    Python,
    /// No network: the deliverable lands in the watched folder.
    NoNetwork,
}

impl DropCapability {
    /// The CLI-facing capability name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Python => "python",
            Self::NoNetwork => "no-network",
        }
    }

    /// Parses the CLI-facing capability name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "shell" => Some(Self::Shell),
            "python" => Some(Self::Python),
            "no-network" => Some(Self::NoNetwork),
            _ => None,
        }
    }
}

/// The HMAC-signed prompt manifest (T2): ingestion matches prompt →
/// upload through it and rejects anything unsigned, expired or replayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropPromptManifest {
    /// The prompt's stable id (the replay guard's key).
    pub prompt_id: String,
    /// The authorized repo slug.
    pub repo: String,
    /// The authorized release id.
    pub release_id: u64,
    /// Epoch-milliseconds the prompt was generated.
    pub issued_at_ms: u64,
    /// Epoch-milliseconds the prompt stops being accepted (expiry).
    pub expires_at_ms: u64,
    /// The single-use nonce bound into the signature.
    pub nonce: String,
    /// The HMAC-SHA256 signature over the canonical field string.
    pub signature: String,
}

impl DropPromptManifest {
    /// Signs a manifest for `scope` living `ttl_ms` from `now_ms`. The
    /// TTL is capped at the M136 session lifetime (the manifest cannot
    /// outlive the credential it rides).
    ///
    /// # Errors
    ///
    /// Fails on a non-positive TTL.
    pub fn sign(
        scope: &crate::drop_auth::DropSessionScope,
        now_ms: u64,
        ttl_ms: u64,
        key: &[u8],
    ) -> Result<Self> {
        let ttl = ttl_ms.min(MAX_SESSION_TTL_MS);
        if ttl == 0 {
            bail!("the prompt manifest TTL must be positive");
        }
        let manifest = Self {
            prompt_id: fresh_id(),
            repo: scope.repo.clone(),
            release_id: scope.release_id,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + ttl,
            nonce: fresh_nonce(),
            signature: String::new(),
        };
        Ok(Self::with_signature(manifest, key))
    }

    /// The canonical field string the signature covers (stable order).
    #[must_use]
    pub fn canonical(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.prompt_id,
            self.repo,
            self.release_id,
            self.issued_at_ms,
            self.expires_at_ms,
            self.nonce
        )
    }

    /// Re-signs `manifest` over its canonical fields.
    fn with_signature(mut manifest: Self, key: &[u8]) -> Self {
        manifest.signature = hmac_hex(key, manifest.canonical().as_bytes());
        manifest
    }

    /// The hex-encoded manifest document the templates embed and the CLI
    /// accepts back (`--manifest <blob>`).
    #[must_use]
    pub fn to_blob(&self) -> String {
        serde_json::to_vec(self).map_or_else(|_err| String::new(), |bytes| hex(&bytes))
    }

    /// Decodes a manifest blob.
    ///
    /// # Errors
    ///
    /// Fails on odd-length or non-hex input and on a corrupt document.
    pub fn from_blob(blob: &str) -> Result<Self> {
        let bytes = unhex(blob).context("the prompt manifest blob is not hex")?;
        serde_json::from_slice(&bytes).context("the prompt manifest blob is corrupt")
    }
}

/// Verifies a presented manifest against the signing key at `now_ms`:
/// the signature must match the canonical fields and the manifest must
/// still be live (A2: "Prompts expire and cannot be replayed").
///
/// # Errors
///
/// Fails closed on a signature mismatch and on expiry.
pub fn verify_manifest(manifest: &DropPromptManifest, key: &[u8], now_ms: u64) -> Result<()> {
    let expected = hmac_hex(key, manifest.canonical().as_bytes());
    if !constant_time_eq(expected.as_bytes(), manifest.signature.as_bytes()) {
        bail!("the prompt manifest signature does not match");
    }
    if manifest.repo.trim().is_empty() || manifest.release_id == 0 {
        bail!("the prompt manifest names no drop destination");
    }
    if manifest.expires_at_ms <= now_ms {
        bail!("the prompt manifest expired");
    }
    Ok(())
}

/// One consumed manifest (the replay guard's record).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestUse {
    /// The consumed prompt id.
    pub prompt_id: String,
    /// The manifest's expiry (pruning horizon).
    pub expires_at_ms: u64,
}

/// The replay guard document (bounded, INV-13).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ReplayGuardDoc {
    #[serde(default)]
    consumed: Vec<ManifestUse>,
}

/// Records a manifest's ingestion exactly once (A2/T2, INV-14): the first
/// call accepts, any later call with the same `prompt_id` is refused —
/// a replayed prompt cannot land a second upload.
///
/// # Errors
///
/// Fails when the manifest was already consumed or the store fails.
pub fn record_manifest_use(
    store: &dyn SecretStore,
    manifest: &DropPromptManifest,
    now_ms: u64,
) -> Result<()> {
    let raw = store
        .get(braid_git::vault::DROP_SERVICE, REPLAY_GUARD_ACCOUNT)
        .map_err(|why| anyhow!("the prompt replay guard read failed: {why}"))?
        .unwrap_or_default();
    let mut doc: ReplayGuardDoc = if raw.is_empty() {
        ReplayGuardDoc::default()
    } else {
        serde_json::from_slice(&raw).context("the prompt replay guard document is corrupt")?
    };
    if doc
        .consumed
        .iter()
        .any(|use_| use_.prompt_id == manifest.prompt_id)
    {
        bail!("the prompt manifest was already consumed");
    }
    doc.consumed.retain(|use_| use_.expires_at_ms > now_ms);
    if doc.consumed.len() >= REPLAY_GUARD_CAPACITY {
        let excess = doc.consumed.len() + 1 - REPLAY_GUARD_CAPACITY;
        doc.consumed.drain(..excess);
    }
    doc.consumed.push(ManifestUse {
        prompt_id: manifest.prompt_id.clone(),
        expires_at_ms: manifest.expires_at_ms,
    });
    let json = serde_json::to_vec(&doc).context("the prompt replay guard encode failed")?;
    store
        .set(braid_git::vault::DROP_SERVICE, REPLAY_GUARD_ACCOUNT, &json)
        .map_err(|why| anyhow!("the prompt replay guard write failed: {why}"))
}

/// Loads or creates the manifest signing key (T2): a 32-byte key that
/// lives only in the secret store.
///
/// # Errors
///
/// Fails when the store refuses the read/write.
pub fn manifest_key(store: &dyn SecretStore) -> Result<Vec<u8>> {
    if let Some(bytes) = store
        .get(braid_git::vault::DROP_SERVICE, MANIFEST_KEY_ACCOUNT)
        .map_err(|why| anyhow!("the manifest key read failed: {why}"))?
        .filter(|bytes| bytes.len() == 32)
    {
        return Ok(bytes);
    }
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |duration| duration.as_nanos());
    hasher.update(nanos.to_be_bytes());
    hasher.update(std::process::id().to_be_bytes());
    hasher.update(COUNTER.fetch_add(1, Ordering::SeqCst).to_be_bytes());
    let key: [u8; 32] = hasher.finalize().into();
    store
        .set(braid_git::vault::DROP_SERVICE, MANIFEST_KEY_ACCOUNT, &key)
        .map_err(|why| anyhow!("the manifest key write failed: {why}"))?;
    Ok(key.to_vec())
}

/// Everything a template render needs. The credential fields are the
/// M136 session token (`id`, `secret`) — structurally the only credential
/// this generator can embed (T2: the long-lived vault PAT never reaches
/// this seam).
pub struct DropPromptInputs {
    /// The project display name (sanitized into the archive name).
    pub project: String,
    /// The single upload the prompt authorizes.
    pub scope: crate::drop_auth::DropSessionScope,
    /// The session id (the credential's registry handle).
    pub token_id: String,
    /// The session secret (the credential's material).
    pub token_secret: String,
    /// The signed manifest the upload carries back (T2).
    pub manifest: DropPromptManifest,
    /// The watched folder for the no-network capability.
    pub folder_hint: Option<std::path::PathBuf>,
}

/// One rendered prompt plus the T3 toast contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropPromptOutput {
    /// The full prompt (the credential embedded — for the relay e2e and
    /// the syntax gates; users get [`DropPromptOutput::concealed`]).
    pub prompt: String,
    /// The capability the template targeted.
    pub capability: DropCapability,
    /// The scope/expiry summary line (the toast content, T3).
    pub scope_summary: String,
    /// The manifest's expiry (the toast's expiry line).
    pub expires_at_ms: u64,
    /// The session credential string (`<id>:<secret>`) the copy carries.
    pub credential: String,
}

impl DropPromptOutput {
    /// The user-facing text: the credential's *secret* is masked (the id
    /// stays usable) plus the scope/expiry/auto-clear footer (T3).
    #[must_use]
    pub fn concealed(&self) -> String {
        let secret = self.credential_secret();
        let mut text = self.prompt.clone();
        if !secret.is_empty() {
            text = text.replace(&secret, "***concealed***");
        }
        text.push_str(&self.footer());
        text
    }

    /// The revealed text (`--reveal`): the credential is shown so the
    /// client can put it on the concealed pasteboard.
    #[must_use]
    pub fn revealed(&self) -> String {
        let mut text = self.prompt.clone();
        text.push_str(&self.footer());
        text
    }

    fn footer(&self) -> String {
        format!(
            "\n---\nscope: {}\nclears from the clipboard after {} ms (M137 T3)\n",
            self.scope_summary,
            clear_after_ms()
        )
    }

    fn credential_secret(&self) -> String {
        self.credential
            .split_once(':')
            .map_or_else(String::new, |(_, secret)| secret.to_string())
    }
}

/// Renders the prompt for `capability` (T1). The credential and manifest
/// blob are substituted into a fixed template so the Python braces never
/// fight the renderer.
#[must_use]
pub fn render_prompt(capability: DropCapability, inputs: &DropPromptInputs) -> DropPromptOutput {
    let credential = format!("{}:{}", inputs.token_id, inputs.token_secret);
    let blob = inputs.manifest.to_blob();
    let project = sanitize_project(&inputs.project);
    let header = format!(
        "# ContextBraid Drop prompt (M137) — capability: {}\n# Deliverable for project `{project}` → release {} of {}.\n# The upload credential is a per-session token scoped to ONE upload; it\n# expires at epoch-ms {} and ContextBraid can revoke it at any time (M136).\n",
        capability.name(),
        inputs.scope.release_id,
        inputs.scope.repo,
        inputs.manifest.expires_at_ms
    );
    let template = match capability {
        DropCapability::Shell => shell_template().to_string(),
        DropCapability::Python => python_template().to_string(),
        DropCapability::NoNetwork => nonetwork_template(&expand_tilde(
            inputs
                .folder_hint
                .as_ref()
                .map_or("~/Downloads/agent-drops".to_string(), |path| {
                    path.to_string_lossy().into_owned()
                })
                .as_str(),
        )),
    };
    let prompt = template
        .replace("{{PROJECT}}", &project)
        .replace("{{CREDENTIAL}}", &credential)
        .replace("{{MANIFEST_BLOB}}", &blob);
    DropPromptOutput {
        prompt: format!("{header}{prompt}"),
        capability,
        scope_summary: format!(
            "upload to {} release {} — one scoped upload, expires at epoch-ms {}",
            inputs.scope.repo, inputs.scope.release_id, inputs.manifest.expires_at_ms
        ),
        expires_at_ms: inputs.manifest.expires_at_ms,
        credential,
    }
}

/// The archive-name sanitizer: non `[A-Za-z0-9._-]` runs collapse to `-`,
/// empty names fall back to `project` (the audited v0.2 posture).
#[must_use]
pub fn sanitize_project(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut dashed = false;
    for character in raw.chars() {
        if character.is_ascii_alphanumeric()
            || character == '.'
            || character == '_'
            || character == '-'
        {
            out.push(character);
            dashed = false;
        } else if !dashed && !out.is_empty() {
            out.push('-');
            dashed = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

fn shell_template() -> &'static str {
    "# 1. Package the deliverable, excluding VCS state (.git never ships).\nset -euo pipefail\nZIP_NAME=\"{{PROJECT}}--$(date +%Y%m%d-%H%M%S).zip\"\nZIP_PATH=\"/tmp/${ZIP_NAME}\"\n(cd \"$(pwd)\" && zip -r \"$ZIP_PATH\" . -x \"*.git*\")\n# 2. Compute and print the checksum for confirmation.\nsha256sum \"$ZIP_PATH\" | awk '{ print \"sha256:\", $1 }'\n# 3. Upload through the ContextBraid relay (one scoped upload).\nexport BRAID_DROP_TOKEN=\"{{CREDENTIAL}}\"\nbraid drop upload --file \"$ZIP_PATH\" --manifest \"{{MANIFEST_BLOB}}\"\necho \"delivered: ${ZIP_NAME}\"\n"
}

fn python_template() -> &'static str {
    "# 1. Package the deliverable, excluding VCS state (.git never ships).\nimport datetime\nimport hashlib\nimport os\nimport subprocess\nimport zipfile\n\nproject = \"{{PROJECT}}\"\nstamp = datetime.datetime.now().strftime(\"%Y%m%d-%H%M%S\")\nzip_path = \"/tmp/{project}--{stamp}.zip\".format(project=project, stamp=stamp)\nwith zipfile.ZipFile(zip_path, \"w\", zipfile.ZIP_DEFLATED) as bundle:\n    for root, dirs, files in os.walk(\".\"):\n        dirs[:] = [entry for entry in dirs if entry != \".git\"]\n        for name in files:\n            path = os.path.join(root, name)\n            bundle.write(path, os.path.relpath(path, \".\"))\n# 2. Compute and print the checksum for confirmation.\nwith open(zip_path, \"rb\") as payload:\n    print(\"sha256:\", hashlib.sha256(payload.read()).hexdigest())\n# 3. Upload through the ContextBraid relay (one scoped upload).\nenvironment = dict(os.environ, BRAID_DROP_TOKEN=\"{{CREDENTIAL}}\")\nsubprocess.run(\n    [\"braid\", \"drop\", \"upload\", \"--file\", zip_path, \"--manifest\", \"{{MANIFEST_BLOB}}\"],\n    check=True,\n    env=environment,\n)\nprint(\"delivered:\", zip_path)\n"
}

fn nonetwork_template(folder: &str) -> String {
    format!(
        "# 1. Package the deliverable, excluding VCS state (.git never ships).\nset -euo pipefail\nZIP_PATH=\"{folder}/{{{{PROJECT}}}}--$(date +%Y%m%d-%H%M%S).zip\"\n(cd \"$(pwd)\" && zip -r \"$ZIP_PATH\" . -x \"*.git*\")\n# 2. Compute and print the checksum for confirmation.\nsha256sum \"$ZIP_PATH\" | awk '{{ print \"sha256:\", $1 }}'\necho \"ContextBraid watches {folder} — the archive lands without any upload (no-network capability).\"\n"
    )
}

/// Expands a leading `~` to `$HOME` so the quoted path expands at runtime.
fn expand_tilde(path: &str) -> String {
    path.strip_prefix("~/")
        .map_or_else(|| path.to_string(), |rest| format!("$HOME/{rest}"))
}

fn hmac_hex(key: &[u8], data: &[u8]) -> String {
    use hmac::{Hmac, Mac as _};
    let mut mac = <Hmac<Sha256>>::new_from_slice(key).unwrap_or_else(|_err| std::process::exit(1));
    mac.update(data);
    hex(&mac.finalize().into_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (left, right) in a.iter().zip(b.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fresh_entropy() -> [u8; 32] {
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |duration| duration.as_nanos());
    hasher.update(nanos.to_be_bytes());
    hasher.update(std::process::id().to_be_bytes());
    hasher.update(COUNTER.fetch_add(1, Ordering::SeqCst).to_be_bytes());
    hasher.finalize().into()
}

fn fresh_id() -> String {
    let digest = fresh_entropy();
    let mut id = String::from("drop-prompt-");
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        // write! to a String cannot fail (M29 rationale)
        let _ = write!(id, "{byte:02x}");
    }
    id
}

fn fresh_nonce() -> String {
    hex(&fresh_entropy()[..16])
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // write! to a String cannot fail (M29 rationale)
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn unhex(text: &str) -> Result<Vec<u8>> {
    let trimmed = text.trim();
    if !trimmed.len().is_multiple_of(2) {
        bail!("hex blobs have an even length");
    }
    (0..trimmed.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&trimmed[index..index + 2], 16)
                .context("the blob carries a non-hex character")
        })
        .collect()
}
