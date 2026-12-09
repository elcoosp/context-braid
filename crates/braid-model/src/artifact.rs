//! The M131 artifact model (`docs/milestones/M131.md` T1): first-class
//! artifacts (archives, patches, files, code blocks, context packs) with
//! provenance, safety-report and traceability fields.
//!
//! > **T1.** Schema: `Artifact{id, kind, sha256, size, name, source(session,
//! > platform, url?), repo/worktree, created_at, state(received|inspected|
//! > applied|discarded), safety_report, provenance}`.
//!
//! The record is metadata only — content lives in the M131 content-
//! addressed store (`braid_store::cas`) under the blob's SHA-256, so the
//! document never carries payloads (INV-11: untrusted content is data).
//! [`compose_artifact_id`] is a pure function of `(sha256, name)`: the same
//! capture ingested twice reuses one id (INV-14 exactly-once), and hostile
//! names slug down into a bounded, harmless id (INV-13).
//!
//! **A2** — traceability is explicit: an artifact with neither session nor
//! repo reads as *unassigned* ([`Artifact::is_unassigned`]), never guessed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The maximum id length the composer produces (INV-13).
pub const ARTIFACT_ID_MAX_LEN: usize = 64;

/// What the artifact is (T1 `kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    /// A ZIP/archive the agent produced or the Drop Inbox received.
    Archive,
    /// A patch or unified diff to apply in a worktree (M140).
    Patch,
    /// A single file (source, config, asset).
    File,
    /// A code block extracted from a response (M141).
    CodeBlock,
    /// A budgeted context bundle (M145).
    ContextPack,
}

impl ArtifactKind {
    /// The wire vocabulary (`archive` / `patch` / `file` / `code_block` /
    /// `context_pack`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Patch => "patch",
            Self::File => "file",
            Self::CodeBlock => "code_block",
            Self::ContextPack => "context_pack",
        }
    }

    /// Parses the wire vocabulary (the store columns carry these strings).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let kind = match name {
            "archive" => Self::Archive,
            "patch" => Self::Patch,
            "file" => Self::File,
            "code_block" => Self::CodeBlock,
            "context_pack" => Self::ContextPack,
            _ => return None,
        };
        Some(kind)
    }
}

/// The lifecycle state (T1: `received|inspected|applied|discarded`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactState {
    /// Ingested, not yet analyzed (the M134 inspection upgrades it).
    Received,
    /// The archive inspection and safety analysis ran (M134).
    Inspected,
    /// Applied into an isolated worktree (M140).
    Applied,
    /// The user discarded it; retention owns the delete (T2).
    Discarded,
}

impl ArtifactState {
    /// The wire vocabulary (`received` / `inspected` / `applied` /
    /// `discarded`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::Inspected => "inspected",
            Self::Applied => "applied",
            Self::Discarded => "discarded",
        }
    }

    /// Parses the wire vocabulary.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let state = match name {
            "received" => Self::Received,
            "inspected" => Self::Inspected,
            "applied" => Self::Applied,
            "discarded" => Self::Discarded,
            _ => return None,
        };
        Some(state)
    }
}

/// Where the artifact came from (T1 `source(session, platform, url?)`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSource {
    /// The stable session id (M72) the capture belongs to; `None` when the
    /// capture predates session tracking or arrived unattributed.
    #[serde(default)]
    pub session: Option<String>,
    /// The reporting platform id (`chrome`, `codex`, `drop-inbox`, …).
    #[serde(default)]
    pub platform: String,
    /// The source URL when the capture rode a tab (browser captures).
    #[serde(default)]
    pub url: Option<String>,
}

/// Where the artifact lives (T1 `repo/worktree`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactLocation {
    /// The repository path the artifact belongs to; `None` = unassigned.
    #[serde(default)]
    pub repo: Option<String>,
    /// The isolated worktree an apply step created (M140); `None` until
    /// the artifact is applied.
    #[serde(default)]
    pub worktree: Option<String>,
}

/// The safety verdict (the M134 seam: the real archive inspection fills
/// it; ingestion always starts `pending`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SafetyVerdict {
    /// Not yet analyzed (M134 T1).
    #[default]
    Pending,
    /// The inspection found nothing actionable.
    Clean,
    /// The inspection flagged findings for review.
    Suspicious,
    /// The inspection blocked the artifact (INV-11: never executed).
    Blocked,
}

/// The safety report the pipeline attaches (T1 `safety_report`; M134 owns
/// the analysis, the model owns the shape).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SafetyReport {
    /// The current verdict (ingestion starts [`SafetyVerdict::Pending`]).
    #[serde(default)]
    pub verdict: SafetyVerdict,
    /// The inspector's bounded notes (`None`/empty until M134 runs).
    #[serde(default)]
    pub notes: String,
}

/// How the artifact entered the store (T1 `provenance`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactOrigin {
    /// A browser adapter captured it (M132).
    #[default]
    Adapter,
    /// The Drop Inbox received it (M133).
    DropInbox,
    /// A CLI-agent artifact report carried it (M153).
    Asp,
    /// The user ingested it explicitly (T4: existing Downloads ZIPs).
    CliIngest,
}

impl ArtifactOrigin {
    /// The wire vocabulary.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adapter => "adapter",
            Self::DropInbox => "drop_inbox",
            Self::Asp => "asp",
            Self::CliIngest => "cli_ingest",
        }
    }
}

/// The provenance record (T1 `provenance`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Provenance {
    /// How it entered the store.
    #[serde(default)]
    pub origin: ArtifactOrigin,
    /// When the capture happened (epoch ms).
    #[serde(default)]
    pub captured_at_ms: u64,
    /// Bounded extra detail (the Drop Inbox's release asset id, the ASP
    /// reporter's name, …).
    #[serde(default)]
    pub detail: Option<String>,
}

/// One first-class artifact (T1): metadata only — the content lives in
/// the CAS under [`Artifact::sha256`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Artifact {
    /// The stable id ([`compose_artifact_id`] of sha256 + name).
    pub id: String,
    /// What the artifact is.
    pub kind: ArtifactKind,
    /// The content hash (the CAS blob name).
    pub sha256: String,
    /// The content size in bytes (the CAS blob size).
    pub size: u64,
    /// The capture name (file name).
    pub name: String,
    /// Where it came from.
    pub source: ArtifactSource,
    /// Where it belongs.
    pub location: ArtifactLocation,
    /// When it was ingested (epoch ms; upserts keep the first stamp).
    pub created_at_ms: u64,
    /// The lifecycle state.
    pub state: ArtifactState,
    /// The safety report (M134 fills it).
    pub safety_report: SafetyReport,
    /// The provenance record.
    pub provenance: Provenance,
}

impl Artifact {
    /// **A2** — whether the artifact is explicitly unassigned (neither a
    /// session nor a repo is known). `false` means it is traceable.
    #[must_use]
    pub fn is_unassigned(&self) -> bool {
        self.source.session.is_none() && self.location.repo.is_none()
    }
}

/// Composes the stable artifact id (T1/INV-14): `art-<sha12>-<slug(name)>`.
/// Deterministic in `(sha256, name)`; hostile names slug down to a bounded
/// lowercase-hyphen id (INV-11: the name is data, never interpreted).
#[must_use]
pub fn compose_artifact_id(sha256: &str, name: &str) -> String {
    let sha_prefix = sha256.chars().take(12).collect::<String>();
    let mut slug = String::new();
    for ch in name.chars() {
        if slug.len() >= 24 {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            slug.push(lower);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    let slug = if slug.is_empty() {
        "artifact".to_string()
    } else {
        slug
    };
    let id = format!("art-{sha_prefix}-{slug}");
    if id.len() > ARTIFACT_ID_MAX_LEN {
        // INV-13: the id stays bounded even for adversarial shapes.
        id.chars().take(ARTIFACT_ID_MAX_LEN).collect()
    } else {
        id
    }
}
