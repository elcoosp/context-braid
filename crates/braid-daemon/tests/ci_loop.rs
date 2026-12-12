//! M182 — CI-failure-to-agent loop
//! (`docs/milestones/M182.md`): when CI fails on an agent's branch,
//! assemble the failure context pack and send it to the right agent
//! session with one confirmation, behind a loop guard.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** End-to-end test: failing CI event → pack → inserted into
//! > the mock agent composer after confirmation.
//! > **A2.** Loop guard prevents more than the configured attempts.
//!
//! and the T1/T2/T3 scope:
//!
//! > **T1.** Detect failing run → fetch relevant log excerpts on demand
//! > → build a context pack (failing tests, diff, error) → propose "Send
//! > to <agent session>" with preview.
//! > **T2.** Loop guard: max N attempts per branch, cooldown, and a
//! > "stop" switch.
//! > **T3.** Metrics on fix success for insights (M187).
//!
//! The per-signal unit tests live in `braid-model/src/ci_loop.rs` (the
//! context pack + config + metrics shapes) and
//! `braid-daemon/src/ci_loop.rs` (the loop coordinator); this file is
//! the integration layer that pins A1/A2/T2/T3 against the assembled
//! loop over a recorded CI failure.

use braid_daemon::ci_loop::{CiLoop, ComposerSink, MockAgentComposer};
use braid_model::ci_loop::{
    AttemptDecision, CiFailureContext, CiLoopConfig, DenyReason, FailedCheck,
};

const T0: u64 = 1_760_000_000_000;
const COOLDOWN: u64 = 5 * 60 * 1000;

fn failure(branch: &str) -> CiFailureContext {
    CiFailureContext::new(
        branch,
        "abc123",
        vec![
            FailedCheck::new("tests", "https://ci/run/1"),
            FailedCheck::new("lint", "https://ci/run/2"),
        ],
        "diff --git a/src/lib.rs\n@@ -1,3 +1,4 @@",
        "error: test `parses_config` failed at src/config.rs:42",
    )
}

// ---------------------------------------------------------------------------
// A1 — End-to-end test: failing CI event → pack → inserted into the mock
// agent composer after confirmation
// ---------------------------------------------------------------------------

#[test]
fn a1_failing_ci_event_to_pack_to_composer_after_confirmation() {
    // A1: "End-to-end test: failing CI event → pack → inserted into the
    // mock agent composer after confirmation." The branch is registered
    // to an agent session; a failing CI event lands; the loop builds a
    // proposal carrying the context pack; the user confirms; the pack
    // is inserted into the mock agent composer.
    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    loop_.register_branch_session("feat/auth", "session:s1@claude");

    // Failing CI event → pack → proposal.
    let proposal = loop_
        .ingest_failure("feat/auth", &failure("feat/auth"), T0)
        .expect("A1: failing CI event produces a proposal");
    assert_eq!(proposal.branch, "feat/auth");
    assert_eq!(proposal.session_id, "session:s1@claude");
    assert_eq!(proposal.context.failing_check_count(), 2);
    assert!(
        !proposal.preview.is_empty(),
        "A1: proposal carries a preview"
    );

    // After confirmation → inserted into the mock agent composer.
    let mut composer = MockAgentComposer::new();
    assert!(composer.is_empty(), "composer empty before confirmation");
    let outcome = loop_.confirm(&proposal, &mut composer, T0);
    assert!(outcome.delivered, "A1: pack delivered after confirmation");
    assert_eq!(composer.len(), 1, "A1: one pack inserted into the composer");
    assert_eq!(
        composer.inserted[0],
        ("session:s1@claude".to_string(), "feat/auth".to_string())
    );
}

// ---------------------------------------------------------------------------
// A2 — Loop guard prevents more than the configured attempts
// ---------------------------------------------------------------------------

#[test]
fn a2_loop_guard_prevents_more_than_the_configured_attempts() {
    // A2: "Loop guard prevents more than the configured attempts".
    // max_attempts = 2: two proposals are allowed (advancing past the
    // cooldown each time); the third is prevented and the deny reason
    // is AttemptsExhausted.
    let loop_ = CiLoop::new(CiLoopConfig::new(2, COOLDOWN));
    loop_.register_branch_session("feat/ci", "session:s2@claude");

    let t1 = T0;
    let t2 = T0 + COOLDOWN + 1;
    let t3 = t2 + COOLDOWN + 1;

    // Two attempts are allowed.
    let p1 = loop_.ingest_failure("feat/ci", &failure("feat/ci"), t1);
    let p2 = loop_.ingest_failure("feat/ci", &failure("feat/ci"), t2);
    assert!(p1.is_some(), "A2: first attempt allowed");
    assert!(p2.is_some(), "A2: second attempt allowed");
    assert_eq!(loop_.attempts("feat/ci"), 2);

    // A2: the third attempt is prevented.
    let p3 = loop_.ingest_failure("feat/ci", &failure("feat/ci"), t3);
    assert!(p3.is_none(), "A2: guard prevents the third attempt");
    assert_eq!(
        loop_.guard_decision("feat/ci", t3),
        AttemptDecision::Denied(DenyReason::AttemptsExhausted),
        "A2: deny reason is AttemptsExhausted"
    );
    assert_eq!(loop_.attempts("feat/ci"), 2, "denied attempt does not bump");
}

// ---------------------------------------------------------------------------
// T2 — cooldown + stop switch
// ---------------------------------------------------------------------------

#[test]
fn t2_cooldown_denies_within_the_window_and_reports_remaining() {
    // T2: "cooldown". A failure inside the cooldown window is denied
    // with the remaining time.
    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    loop_.register_branch_session("feat/cd", "session:s3@claude");
    let _ = loop_.ingest_failure("feat/cd", &failure("feat/cd"), T0);
    let decision = loop_.guard_decision("feat/cd", T0 + 1);
    assert_eq!(
        decision,
        AttemptDecision::Denied(DenyReason::Cooldown {
            remaining_ms: COOLDOWN - 1
        })
    );
    assert_eq!(loop_.cooldown_remaining("feat/cd", T0 + 1), COOLDOWN - 1);
}

#[test]
fn t2_stop_switch_denies_and_resume_restores() {
    // T2: "a 'stop' switch".
    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    loop_.register_branch_session("feat/stop", "session:s4@claude");
    loop_.stop("feat/stop");
    assert_eq!(
        loop_.guard_decision("feat/stop", T0),
        AttemptDecision::Denied(DenyReason::Stopped)
    );
    assert!(
        loop_
            .ingest_failure("feat/stop", &failure("feat/stop"), T0)
            .is_none()
    );
    // Resume clears the switch; the allowance is untouched (0 attempts
    // consumed while stopped).
    loop_.resume("feat/stop");
    assert!(
        loop_
            .ingest_failure("feat/stop", &failure("feat/stop"), T0)
            .is_some()
    );
}

// ---------------------------------------------------------------------------
// T1 — missing session denies before accounting
// ---------------------------------------------------------------------------

#[test]
fn t1_branch_with_no_session_is_denied_with_no_session() {
    // T1: "send it to the right agent". A branch with no session mapped
    // is denied with NoSession and consumes no attempt.
    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    assert_eq!(
        loop_.guard_decision("feat/none", T0),
        AttemptDecision::Denied(DenyReason::NoSession)
    );
    assert!(
        loop_
            .ingest_failure("feat/none", &failure("feat/none"), T0)
            .is_none()
    );
    assert_eq!(loop_.attempts("feat/none"), 0);
}

// ---------------------------------------------------------------------------
// T3 — metrics on fix success
// ---------------------------------------------------------------------------

#[test]
fn t3_fix_success_resets_the_allowance_and_bumps_metrics() {
    // T3: "Metrics on fix success for insights (M187)". A fix success
    // resets the branch's attempt counter and bumps the ledger; a
    // re-flake gets a fresh allowance.
    let loop_ = CiLoop::new(CiLoopConfig::new(2, COOLDOWN));
    loop_.register_branch_session("feat/fix", "session:s5@claude");
    let _ = loop_.ingest_failure("feat/fix", &failure("feat/fix"), T0);
    let _ = loop_.ingest_failure("feat/fix", &failure("feat/fix"), T0 + COOLDOWN + 1);
    assert_eq!(loop_.attempts("feat/fix"), 2);
    let metrics = loop_.record_fix_success("feat/fix");
    assert_eq!(metrics.fix_successes, 1);
    assert_eq!(loop_.attempts("feat/fix"), 0);
    // A re-flake after the reset gets a fresh allowance.
    assert!(
        loop_
            .ingest_failure("feat/fix", &failure("feat/fix"), T0 + 2 * (COOLDOWN + 1))
            .is_some()
    );
}

#[test]
fn t3_metrics_track_proposed_delivered_suppressed() {
    // T3: the metrics ledger counts proposals, deliveries and
    // suppressions.
    let loop_ = CiLoop::new(CiLoopConfig::new(1, COOLDOWN));
    loop_.register_branch_session("feat/m", "session:s6@claude");
    let p = loop_
        .ingest_failure("feat/m", &failure("feat/m"), T0)
        .expect("proposal");
    let mut composer = MockAgentComposer::new();
    loop_.confirm(&p, &mut composer, T0);
    // The attempt cap (1) is hit; the next failure is suppressed.
    let _ = loop_.ingest_failure("feat/m", &failure("feat/m"), T0 + COOLDOWN + 1);
    let metrics = loop_.metrics();
    assert_eq!(metrics.proposed, 1);
    assert_eq!(metrics.delivered, 1);
    assert_eq!(metrics.suppressed, 1);
}

// ---------------------------------------------------------------------------
// ComposerSink trait — the mock agent composer seam (A1)
// ---------------------------------------------------------------------------

#[test]
fn a1_custom_composer_sink_records_the_pack() {
    // A1: the loop delivers to any ComposerSink, not just the built-in
    // mock — the production daemon wires the M146 deliver-context seam
    // through the same trait.
    struct RecordingSink {
        packs: Vec<(String, String)>,
        accept: bool,
    }
    impl ComposerSink for RecordingSink {
        fn insert_pack(&mut self, session_id: &str, ctx: &CiFailureContext) {
            self.packs
                .push((session_id.to_string(), ctx.branch.clone()));
        }
        fn last_insert_ok(&self) -> bool {
            self.accept
        }
    }

    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    loop_.register_branch_session("feat/sink", "session:s7@claude");
    let proposal = loop_
        .ingest_failure("feat/sink", &failure("feat/sink"), T0)
        .expect("proposal");
    let mut sink = RecordingSink {
        packs: Vec::new(),
        accept: true,
    };
    let outcome = loop_.confirm(&proposal, &mut sink, T0);
    assert!(outcome.delivered);
    assert_eq!(sink.packs.len(), 1);
    assert_eq!(
        sink.packs[0],
        ("session:s7@claude".to_string(), "feat/sink".to_string())
    );
}
