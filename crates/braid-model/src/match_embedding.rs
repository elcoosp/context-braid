//! The M190 embedding signal for matching (`docs/milestones/M190.md`
//! T1/T3): a deterministic, strictly-local vocabulary embedding that
//! feeds the M69 scorer as a *weak* topical signal.
//!
//! > **T1.** Build per-repo vocabulary embeddings incrementally; add as
//! > a weak signal in the scorer with explanation ("similar to README
//! > topic: …").
//! > **T2.** Evaluate on the labeled corpus (M69); keep only if
//! > precision/recall improve without latency cost.
//! > **T3.** Strictly opt-in and local.
//!
//! The embedding is a hashed bag-of-words over the repository's
//! README/package/commit vocabulary ([`EMBEDDING_DIM`] buckets, FNV-1a
//! hashing, L2-normalized counts): cosine similarity between that vector
//! and the tab's evidence text decides the topical overlap. It needs no
//! model download, no network and no native dependency (T3: "strictly
//! local"), and the scorer consumes it only when the caller attaches the
//! channel — the `[matching].embedding_signal` opt-in gates the
//! attach, so the feature stays disabled by default (A1).
//!
//! ## Weak-signal posture (T1)
//!
//! The contribution into the M69 evidence sum is
//! [`EMBEDDING_SIGNAL_WEIGHT`] × cosine, capped at
//! [`EMBEDDING_SIGNAL_WEIGHT`] < the bind threshold θ — the channel
//! corroborates lexical evidence and surfaces candidates below θ, but
//! can never bind on topical similarity alone (A1: "surfaced, not
//! guessed" carried into the embedding channel). The explanation names
//! the strongest shared vocabulary token (T1: "similar to README
//! topic: …") so the A2 UI data stays human-readable.

use std::collections::BTreeMap;

/// Hashed-embedding dimension (T1). 256 buckets keep the per-candidate
/// dot product inside the A2 budget (< 5 ms per tab across a whole
/// repository set) while spreading the vocabulary enough to separate
/// unrelated repositories.
pub const EMBEDDING_DIM: usize = 256;

/// Minimum cosine similarity for the signal to count at all: below this
/// the overlap is noise, not topic (keeps unrelated repositories flat).
pub const EMBEDDING_FLOOR: f64 = 0.10;

/// The maximum confidence contribution of the embedding channel
/// (at cosine 1.0). Strictly below the M69 bind threshold θ
/// ([`crate::match_v2::BIND_CONFIDENCE`] = 0.60) so the channel is a
/// corroborating/surfacing signal, never a sole binder (T1 "weak
/// signal").
pub const EMBEDDING_SIGNAL_WEIGHT: f64 = 0.45;

/// Tokens shorter than this carry no topical information.
const MIN_TOKEN_LEN: usize = 3;

/// The tiny closed-class stopword list (deterministic, no locale data):
/// dropping these keeps the cosine dominated by content words.
const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "this", "that", "are", "was", "from", "have", "has", "had", "not",
    "but", "all", "can", "one", "our", "out", "you", "your", "its", "their", "them", "they",
    "will", "would", "should", "into", "than", "then", "when", "what", "which", "were", "been",
    "also", "some", "any", "each", "need", "needs", "here", "there",
];

/// One similarity hit: the cosine score plus the strongest shared
/// vocabulary token for the explanation (T1: "similar to README
/// topic: …").
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingHit {
    /// The cosine similarity in `[EMBEDDING_FLOOR, 1.0]`.
    pub score: f64,
    /// The highest-weight repository token that also occurs in the
    /// evidence (ties break lexicographically for determinism).
    pub topic: String,
}

impl EmbeddingHit {
    /// The T1 explanation fragment the scorer appends to the reasons.
    #[must_use]
    pub fn reason(&self) -> String {
        format!("similar to README topic: {}", self.topic)
    }
}

/// Token → occurrence counts over one text (lowercased ASCII words,
/// stopwords and sub-`MIN_TOKEN_LEN` fragments dropped). Deterministic
/// and allocation-light: the vocabulary text per repository is bounded
/// by the daemon (README head + manifest names).
fn token_counts(text: &str) -> BTreeMap<String, u32> {
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for token in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let token = token.to_lowercase();
        if token.len() < MIN_TOKEN_LEN || STOPWORDS.contains(&token.as_str()) {
            continue;
        }
        *counts.entry(token).or_insert(0) += 1;
    }
    counts
}

/// FNV-1a 64-bit over the token bytes — the deterministic hash that
/// scatters tokens into the [`EMBEDDING_DIM`] buckets.
fn bucket(token: &str) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in token.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    usize::try_from(hash % u64::try_from(EMBEDDING_DIM).unwrap_or(u64::MAX))
        .unwrap_or(EMBEDDING_DIM - 1)
}

/// L2-normalized hashed counts (the embedding vector).
fn hashed_weights(counts: &BTreeMap<String, u32>) -> Vec<f64> {
    let mut weights = vec![0.0_f64; EMBEDDING_DIM];
    for (token, count) in counts {
        let idx = bucket(token);
        weights[idx] += f64::from(*count).powi(2);
    }
    // L2-normalize so the dot product is the cosine. The square-root
    // spread keeps frequent tokens from dominating (a cheap, local
    // sublinear weighting).
    for weight in &mut weights {
        *weight = weight.sqrt();
    }
    let norm: f64 = weights.iter().map(|w| w * w).sum::<f64>().sqrt();
    if norm > f64::EPSILON {
        for weight in &mut weights {
            *weight /= norm;
        }
    }
    weights
}

/// One repository's vocabulary embedding: the raw term counts (for topic
/// attribution) plus the normalized hashed vector (for the cosine).
#[derive(Debug, Clone, Default, PartialEq)]
struct RepoVector {
    counts: BTreeMap<String, u32>,
    weights: Vec<f64>,
}

impl RepoVector {
    fn build(text: &str) -> Self {
        let counts = token_counts(text);
        let weights = hashed_weights(&counts);
        Self { counts, weights }
    }
}

/// The per-repository vocabulary embeddings (T1: "Build per-repo
/// vocabulary embeddings incrementally"). Repositories are folded one at
/// a time — the daemon refreshes only the repositories whose vocabulary
/// text changed — and the whole map is cheaply cloneable into the
/// assembly snapshot. Pure data: no I/O, no clock (the crate boundary
/// from `docs/milestones/M1.md`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RepoEmbeddings {
    repos: BTreeMap<String, RepoVector>,
}

impl RepoEmbeddings {
    /// An empty embedding map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Folds one repository's vocabulary text, *replacing* any previous
    /// text for that repository (the incremental refresh: the daemon
    /// re-folds only changed repositories, T1). Call
    /// [`Self::finalize`] after a batch of folds.
    pub fn insert_repo_text(&mut self, repo: &str, text: &str) {
        self.repos.insert(repo.to_string(), RepoVector::build(text));
    }

    /// Drops one repository's embedding (repo removed from the set).
    pub fn remove_repo(&mut self, repo: &str) {
        self.repos.remove(repo);
    }

    /// Re-normalizes every folded vector (idempotent; a no-op for
    /// vectors built by [`Self::insert_repo_text`], which normalize
    /// eagerly).
    pub fn finalize(&mut self) {
        for vector in self.repos.values_mut() {
            vector.weights = hashed_weights(&vector.counts);
        }
    }

    /// True when no repository has been folded yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.repos.is_empty()
    }

    /// The number of embedded repositories.
    #[must_use]
    pub fn len(&self) -> usize {
        self.repos.len()
    }

    /// The cosine similarity between `repo`'s vocabulary embedding and
    /// the tab evidence text. Returns `None` when the repository has no
    /// embedding, the overlap is below [`EMBEDDING_FLOOR`], or no
    /// vocabulary token occurs in the evidence (no shared topic to
    /// explain, so no signal to contribute).
    #[must_use]
    pub fn similarity(&self, repo: &str, evidence: &str) -> Option<EmbeddingHit> {
        let vector = self.repos.get(repo)?;
        let evidence_counts = token_counts(evidence);
        if evidence_counts.is_empty() || vector.counts.is_empty() {
            return None;
        }
        let evidence_weights = hashed_weights(&evidence_counts);
        let score: f64 = vector
            .weights
            .iter()
            .zip(evidence_weights.iter())
            .map(|(repo_w, evidence_w)| repo_w * evidence_w)
            .sum();
        if score < EMBEDDING_FLOOR {
            return None;
        }
        // The explanation topic: the repository's highest-count token
        // that also occurs in the evidence; ties break lexicographically
        // (the M0 determinism rule).
        let mut best: Option<(&String, u32)> = None;
        for (token, count) in &vector.counts {
            if evidence_counts.contains_key(token) {
                best = match best {
                    Some((token_b, count_b))
                        if count_b > *count
                            || (count_b == *count && token_b.as_str() < token.as_str()) =>
                    {
                        best
                    }
                    _ => Some((token, *count)),
                };
            }
        }
        let topic = best?.0.clone();
        Some(EmbeddingHit { score, topic })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const README: &str = "invoice billing billing ledger payments reconciliation vat tax \
                          currency invoicing customer statements";

    #[test]
    fn t1_similarity_names_the_shared_topic() {
        // T1: the explanation is "similar to README topic: …" with the
        // strongest shared vocabulary token.
        let mut embeddings = RepoEmbeddings::new();
        embeddings.insert_repo_text("invoice-api", README);
        embeddings.finalize();
        let hit = embeddings
            .similarity(
                "invoice-api",
                "billing reconcile customer payments statements",
            )
            .expect("topical overlap");
        assert!(hit.score >= EMBEDDING_FLOOR, "above the floor");
        assert!(hit.score <= 1.0, "cosine bounded");
        assert_eq!(hit.reason(), "similar to README topic: billing");
    }

    #[test]
    fn t3_unrelated_vocabulary_stays_below_the_floor() {
        // T3/A1: unrelated repositories contribute nothing — no noise
        // bumps on disjoint vocabularies.
        let mut embeddings = RepoEmbeddings::new();
        embeddings.insert_repo_text("invoice-api", README);
        embeddings.insert_repo_text(
            "trail-mapper",
            "hiking trails gps waypoints elevation offline maps routing",
        );
        embeddings.finalize();
        assert!(
            embeddings
                .similarity("trail-mapper", "reconcile customer payments statements")
                .is_none(),
            "disjoint vocabulary: no signal"
        );
    }

    #[test]
    fn t1_incremental_refresh_replaces_one_repository() {
        // T1: "Build per-repo vocabulary embeddings incrementally" —
        // re-folding one repository replaces exactly that one.
        let mut embeddings = RepoEmbeddings::new();
        embeddings.insert_repo_text("invoice-api", README);
        embeddings.insert_repo_text("trail-mapper", "hiking trails gps waypoints");
        embeddings.finalize();
        assert_eq!(embeddings.len(), 2);
        embeddings.insert_repo_text("invoice-api", "invoicing vat currency export");
        embeddings.finalize();
        assert_eq!(embeddings.len(), 2, "incremental refresh keeps the set");
        let hit = embeddings
            .similarity("invoice-api", "vat currency export")
            .expect("refreshed vocabulary matches");
        assert_eq!(hit.topic, "currency", "topic from the refreshed text");
        embeddings.remove_repo("trail-mapper");
        assert_eq!(embeddings.len(), 1);
    }

    #[test]
    fn t1_signal_weight_stays_below_the_bind_threshold() {
        // The weak-signal posture: the maximum possible contribution
        // (cosine 1.0) is strictly below the M69 bind threshold θ, so
        // topical similarity alone never binds.
        let max_contribution = EMBEDDING_SIGNAL_WEIGHT.mul_add(1.0, 0.0);
        assert!(
            max_contribution < crate::match_v2::BIND_CONFIDENCE,
            "max embedding contribution {max_contribution} must stay below θ"
        );
        let floor_ratio = EMBEDDING_FLOOR / EMBEDDING_SIGNAL_WEIGHT;
        assert!(
            0.0 < floor_ratio && floor_ratio < 1.0,
            "the floor must be positive and below the weight cap ({floor_ratio})"
        );
    }

    #[test]
    fn t1_tokenizer_drops_stopwords_and_fragments() {
        let counts = token_counts("The invoicing and API of the vat-3 id");
        assert!(!counts.contains_key("the"), "stopword dropped");
        assert!(!counts.contains_key("and"), "stopword dropped");
        assert!(!counts.contains_key("id"), "short fragment dropped");
        assert!(counts.contains_key("invoicing"));
        assert!(counts.contains_key("api"));
        assert!(counts.contains_key("vat"), "hyphen-split token kept");
    }

    #[test]
    fn t3_embedding_is_pure_data() {
        // T3: "Strictly opt-in and local" — the type holds no I/O or
        // clock handles; cloning into a snapshot is the only use.
        let mut embeddings = RepoEmbeddings::new();
        embeddings.insert_repo_text("invoice-api", README);
        let snapshot = embeddings.clone();
        assert_eq!(snapshot, embeddings, "cheap snapshot clone");
        assert!(embeddings.similarity("unknown", "anything").is_none());
    }
}
