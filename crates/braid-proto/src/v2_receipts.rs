//! The receipts methods (M77, `docs/milestones/M77.md`): the
//! "since last visit" marker the cockpit records when the user has seen a
//! repository's merged receipts. Split out of `v2.rs` for the M1 A3
//! source budget; re-exported through `v2` so the schema projection and
//! the wire stay in one namespace.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `receipts.seen` params (M77 T3): the repository the user visited.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReceiptsSeenParams {
    /// The repository name (the cockpit's workspace label).
    pub repo: String,
}

/// `receipts.seen` result (M77 T3): the recorded visit stamp — receipts
/// merged after it are highlighted new.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReceiptsSeenResult {
    /// Echoed repository name.
    pub repo: String,
    /// The visit stamp (epoch ms) the marker recorded.
    pub seen_at_ms: u64,
}
