//! M23 — Cross-component version handshake and compatibility matrix
//! (`docs/milestones/M23.md` T1/T2): the pure engine every side uses to
//! turn a peer's declared identity into an actionable verdict.
//!
//! The daemon evaluates clients at `session.open` and answers with
//! `ok | upgrade_client | upgrade_daemon | degraded(features)`; a client
//! evaluates the daemon version it negotiated against the matrix *it*
//! ships, which is what turns "a new Raycast against an old daemon" into a
//! single clear "Update the daemon" call-to-action (A1/T3). Everything here
//! is transport-agnostic: the matrix embeds `schema/compat.json` (shipped
//! with every component) and evaluation is a few comparisons, so clients
//! can afford to re-run it on every reconnect.
//!
//! Design decisions (recorded for the M23 completion notes):
//! - Verdicts are advisory — the daemon never refuses a connection for
//!   version skew; the one hard error is a peer whose declared protocol
//!   floor exceeds every major the evaluator serves (`E2004`, the pre-M23
//!   behaviour for a client that does not accept v2).
//! - Unknown components and missing versions are served liberally (`ok`
//!   with an explanatory reason): a matrix gap must never lock a working
//!   client out.
//! - One verdict at a time: version upgrades win over degraded features so
//!   the UI shows exactly one update action (M23 T3).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// The peer identity of the daemon itself, used when a client evaluates the
/// daemon it negotiated with (M23 A1, client half).
pub const DAEMON_COMPONENT: &str = "daemon";

/// The embedded compatibility matrix (`schema/compat.json`, M23 T2).
const EMBEDDED_MATRIX_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schema/compat.json"
));

/// The identity a peer declares in `session.open` (M23 T1): which shipping
/// component it is, its own release version and the protocol majors it can
/// speak. Built by the daemon from the handshake params; a client builds it
/// from the daemon it negotiated with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIdentity {
    /// The shipping component (`extension`, `host`, `raycast`, `cli`, `app`,
    /// `plugin` — the REQ-012 roles plus the host bridge and the daemon).
    pub component: String,
    /// The component's own release version, when declared.
    pub version: Option<String>,
    /// Lowest protocol major the peer speaks (e.g. `"v1"`).
    pub protocol_min: Option<String>,
    /// Highest protocol major the peer speaks (e.g. `"v2"`).
    pub protocol_max: Option<String>,
}

/// The evaluating side: the component that computes a verdict about a peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluatorIdentity {
    /// The evaluating component (`daemon` when the daemon computes the
    /// handshake verdict, `raycast` when the extension evaluates the daemon
    /// it connected to, …).
    pub component: String,
    /// The evaluator's own release version.
    pub version: String,
    /// Protocol majors the evaluator serves or accepts, e.g. `["v1", "v2"]`.
    pub protocol_majors: Vec<String>,
}

/// What the evaluator should tell the user (M23 T1). The status names the
/// **artifact to update** — `upgrade_client` = update the (non-daemon)
/// client component, `upgrade_daemon` = update the daemon — regardless of
/// which side computed the verdict, so the UI renders exactly one "Update X"
/// call-to-action from it alone. Variant semantics (kept doc-free so
/// schemars projects a plain string enum, matching the other wire enums):
/// `ok` fully compatible within the shipped window; `upgrade_client` the
/// client component must move; `upgrade_daemon` the daemon must move;
/// `degraded` compatible but some features are unavailable to the peer's
/// protocol range (`degraded(features)` in the M23 wording).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilityStatus {
    Ok,
    UpgradeClient,
    UpgradeDaemon,
    Degraded,
}

/// The computed verdict (M23 T1): the status, the named degraded features
/// and one actionable English reason — the raw material of the T3 "Update
/// X" call-to-action. Reasons are technical strings (REQ-047: stable
/// English, localized by the UI layer, never hard-coded per locale here).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompatibilityVerdict {
    /// What the evaluator should tell the user.
    pub status: CompatibilityStatus,
    /// Features unavailable to the peer's protocol range (`degraded` only).
    pub degraded_features: Vec<String>,
    /// One actionable technical reason naming versions/components.
    pub reason: String,
}

/// One component's support window inside a [`CompatMatrix`] (M23 T2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentCompat {
    /// The component this entry describes (`daemon`, `extension`, …).
    pub component: String,
    /// Oldest peer version still supported (T2: the previous two minor
    /// releases).
    pub min: String,
    /// Newest peer version supported (`None` = no tested ceiling yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
}

/// The compatibility matrix shipped with every component (M23 T2,
/// `schema/compat.json`): the release it belongs to, the protocol majors the
/// release line serves and the per-component support windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatMatrix {
    /// Matrix schema version (1).
    pub schema: u8,
    /// The release the matrix ships with (semver-ish `MAJOR.MINOR.PATCH`).
    pub release: String,
    /// Protocol majors the release line serves/accepts (e.g. `["v1","v2"]`).
    pub protocol_majors: Vec<String>,
    /// Per-component support windows, keyed by component name.
    pub compat: Vec<ComponentCompat>,
}

impl CompatMatrix {
    /// Parses the matrix embedded at compile time (`schema/compat.json`).
    ///
    /// # Errors
    ///
    /// Returns an error when the embedded JSON fails to parse — a build-time
    /// shape bug, surfaced here so callers degrade explicitly instead of
    /// serving an empty verdict.
    pub fn embedded_parsed() -> Result<Self, serde_json::Error> {
        serde_json::from_str(EMBEDDED_MATRIX_JSON)
    }

    /// The embedded matrix; on the (build-time-impossible) parse failure an
    /// empty windowed matrix keeps the handshake serving with liberal `ok`
    /// verdicts rather than panicking.
    #[must_use]
    pub fn embedded() -> Self {
        Self::embedded_parsed().unwrap_or(Self {
            schema: 1,
            release: String::new(),
            protocol_majors: vec!["v2".to_string()],
            compat: Vec::new(),
        })
    }

    /// The support window of one component.
    #[must_use]
    pub fn entry(&self, component: &str) -> Option<&ComponentCompat> {
        self.compat.iter().find(|c| c.component == component)
    }
}

/// Features introduced after the v1 shim's surface (M8 subscriptions, M54
/// ASP): peers whose declared protocol range tops out below the floor major
/// cannot carry them, so the verdict names them `degraded`.
const MAJOR_FEATURE_FLOOR: &[(&str, &[&str])] = &[("v2", &["dashboard.subscription", "asp.v1"])];

/// Numeric semver-ish comparison (`MAJOR.MINOR.PATCH`; missing segments are
/// zero, non-numeric prefixes are ignored — the M22 `compare_versions`
/// semantics, reimplemented here so the engine stays dependency-free).
#[must_use]
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parse = |raw: &str| -> Vec<u64> {
        raw.split('.')
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (left, right) = (parse(a), parse(b));
    let len = left.len().max(right.len());
    for index in 0..len {
        let l = left.get(index).copied().unwrap_or(0);
        let r = right.get(index).copied().unwrap_or(0);
        if l != r {
            return l.cmp(&r);
        }
    }
    Ordering::Equal
}

/// `"v2"` → `2`; non-`v`-prefixed or unparsable majors sort below `v1`.
fn major_number(major: &str) -> u64 {
    major
        .strip_prefix('v')
        .and_then(|rest| rest.parse::<u64>().ok())
        .unwrap_or(0)
}

/// The upgrade status for the artifact that must move (M23 T1/T3: the
/// status names the artifact — `upgrade_client` for every non-daemon
/// component, `upgrade_daemon` for the daemon — whichever side evaluates).
fn upgrade_status_for(component: &str) -> CompatibilityStatus {
    if component == DAEMON_COMPONENT {
        CompatibilityStatus::UpgradeDaemon
    } else {
        CompatibilityStatus::UpgradeClient
    }
}

/// The features whose floor major is above `peer_max` — the `degraded`
/// feature list of a protocol-capped peer (M8/M54 are v2-only).
fn features_above(peer_max: u64) -> Vec<String> {
    MAJOR_FEATURE_FLOOR
        .iter()
        .filter(|(major, _)| major_number(major) > peer_max)
        .flat_map(|(_, features)| {
            features
                .iter()
                .map(|feature| (*feature).to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Computes the verdict of `peer` as seen by `evaluator` under `matrix`
/// (M23 T1). Pure and total: every input produces a verdict.
#[must_use]
pub fn evaluate_compatibility(
    evaluator: &EvaluatorIdentity,
    peer: &PeerIdentity,
    matrix: &CompatMatrix,
) -> CompatibilityVerdict {
    // Liberal-by-default base verdict; every finding below tightens it.
    let mut verdict = CompatibilityVerdict {
        status: CompatibilityStatus::Ok,
        degraded_features: Vec::new(),
        reason: String::new(),
    };

    match matrix.entry(&peer.component) {
        None => {
            verdict.reason = format!(
                "no compatibility entry for component '{}'; serving with the negotiated capabilities",
                peer.component
            );
        }
        Some(entry) => {
            let Some(version) = &peer.version else {
                verdict.reason = format!(
                    "component '{}' declared no version; serving with the negotiated capabilities",
                    peer.component
                );
                return protocol_findings(evaluator, peer, matrix, verdict);
            };
            if compare_versions(version, &entry.min) == Ordering::Less {
                // The peer is below the window: the peer's artifact moves.
                verdict.status = upgrade_status_for(&peer.component);
                verdict.reason = format!(
                    "{} {version} is older than the supported minimum {}; update the {}",
                    peer.component, entry.min, peer.component
                );
            } else if let Some(max) = &entry.max
                && compare_versions(version, max) == Ordering::Greater
            {
                // The peer outruns the evaluator's tested ceiling: the
                // evaluator's artifact moves.
                verdict.status = upgrade_status_for(&evaluator.component);
                verdict.reason = format!(
                    "{} {version} is newer than this {} supports (max {max}); update the {}",
                    peer.component, evaluator.component, evaluator.component
                );
            } else {
                verdict.reason = format!(
                    "{} {version} is inside the supported window [{}, {}]",
                    peer.component,
                    entry.min,
                    entry.max.as_deref().unwrap_or("latest")
                );
            }
        }
    }
    protocol_findings(evaluator, peer, matrix, verdict)
}

/// Applies the protocol-range findings on top of the version verdict: a peer
/// whose floor exceeds every served major is `upgrade_daemon` (it can never
/// talk to this evaluator); a peer that tops out below the evaluator's
/// newest major is `degraded` with the named feature list.
fn protocol_findings(
    evaluator: &EvaluatorIdentity,
    peer: &PeerIdentity,
    matrix: &CompatMatrix,
    mut verdict: CompatibilityVerdict,
) -> CompatibilityVerdict {
    let served_max = matrix
        .protocol_majors
        .iter()
        .map(|major| major_number(major))
        .max()
        .unwrap_or(0);
    if let Some(min) = &peer.protocol_min
        && major_number(min) > served_max
    {
        // The peer's floor exceeds every served major: the evaluator's
        // artifact must move before these two can talk at all.
        verdict.status = upgrade_status_for(&evaluator.component);
        verdict.reason = format!(
            "{} requires protocol {min}; this {} serves up to {}",
            peer.component,
            evaluator.component,
            matrix
                .protocol_majors
                .iter()
                .max_by_key(|major| major_number(major))
                .map_or("no protocol major", String::as_str)
        );
        return verdict;
    }
    if let Some(max) = &peer.protocol_max {
        let degraded = features_above(major_number(max));
        if degraded.is_empty() {
            return verdict;
        }
        // One verdict at a time (M23 T3): a version upgrade wins over
        // degraded features so the UI shows exactly one action.
        verdict.status = match verdict.status {
            CompatibilityStatus::UpgradeClient | CompatibilityStatus::UpgradeDaemon => {
                verdict.status
            }
            _ => CompatibilityStatus::Degraded,
        };
        verdict.reason = format!(
            "{} tops out at {max}; {} feature(s) unavailable on that protocol range",
            peer.component,
            degraded.len()
        );
        verdict.degraded_features = degraded;
    }
    verdict
}
