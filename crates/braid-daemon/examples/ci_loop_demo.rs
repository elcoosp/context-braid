//! M182 demo (`docs/milestones/M182.md`): drives the CI-failure-to-agent
//! loop end-to-end on a recorded failure — first through the daemon's
//! [`CiLoopService`] wire-up (the assembly observation seam, the status
//! surface and the confirm), then the engine's loop guard denying the
//! next attempts (A2) and a fix-success resetting the allowance (T3).
//!
//! ```sh
//! cargo run -p braid-daemon --example ci_loop_demo
//! ```

use braid_daemon::ci_loop::MockAgentComposer;
use braid_daemon::ci_loop_service::CiLoopService;
use braid_model::ci_loop::{CiFailureContext, CiLoopConfig, FailedCheck};
use braid_model::domain::{BranchCiCheck, BranchCiPayload};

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

fn main() {
    // The daemon wire-up: the assembly feeds `observe_branch_ci` with the
    // forge worker's branch-CI payloads; the cockpit reads `status` and
    // drives `confirm` (the `ci_loop.*` methods ride the same service).
    let service = CiLoopService::new(CiLoopConfig::new(2, COOLDOWN));
    service.bind("feat/auth", "session:s1@claude");
    let failing = BranchCiPayload {
        branch: "feat/auth".to_string(),
        state: "failure".to_string(),
        head_sha: "abc123".to_string(),
        failing_checks: vec![BranchCiCheck {
            name: "tests".to_string(),
            url: "https://ci/run/1".to_string(),
        }],
    };

    println!(
        "M182 CI-failure-to-agent loop (service wire-up) — feat/auth owned by session:s1@claude\n"
    );

    // 1. The assembly observes the failing payload → the pack proposal.
    if let Some(proposal) = service.observe_branch_ci("widgets", &failing, T0) {
        println!(
            "1. assembly observed CI failure on `{}` → proposal for `{}` (attempt {}):",
            proposal.branch, proposal.session_id, proposal.attempt
        );
        println!("   preview: {}", proposal.preview);
        let status = service.status("feat/auth", T0);
        println!(
            "2. ci_loop.status → decision={}, attempts={}, proposed={}",
            braid_daemon::ci_loop_service::decision_wire(&status.decision),
            status.attempts,
            status.proposed
        );

        // 3. The user confirms → the pack lands in the composer sink.
        let mut composer = MockAgentComposer::new();
        match service.confirm("feat/auth", &mut composer, T0) {
            Ok(outcome) => println!(
                "3. confirmed → delivered={}, composer received {} pack(s)",
                outcome.delivered,
                composer.len()
            ),
            Err(err) => println!("3. confirm refused: {err:?}"),
        }
    } else {
        println!("1. no proposal (guard denied)");
    }

    // The engine-level guard demo (A2/T3) below works on the same shapes.
    let loop_ = braid_daemon::ci_loop::CiLoop::new(CiLoopConfig::new(2, COOLDOWN));
    loop_.register_branch_session("feat/auth", "session:s1@claude");

    println!("M182 CI-failure-to-agent loop — feat/auth owned by session:s1@claude\n");

    // 1. A failing CI event lands → the loop builds a proposal.
    match loop_.ingest_failure("feat/auth", &failure("feat/auth"), T0) {
        Some(proposal) => {
            println!(
                "1. CI failed on `{}` → proposal for `{}` (attempt {}):",
                proposal.branch, proposal.session_id, proposal.attempt
            );
            println!("   preview: {}", proposal.preview);

            // 2. The user confirms → the pack is inserted into the agent composer.
            let mut composer = MockAgentComposer::new();
            let outcome = loop_.confirm(&proposal, &mut composer, T0);
            println!(
                "2. confirmed → delivered={}, composer received {} pack(s)",
                outcome.delivered,
                composer.len()
            );
        }
        None => println!("1. no proposal (guard denied)"),
    }

    // 3. A2: a second failure inside the cooldown is denied.
    let denied = loop_.ingest_failure("feat/auth", &failure("feat/auth"), T0 + 1);
    let remaining = loop_.cooldown_remaining("feat/auth", T0 + 1);
    println!(
        "3. second failure inside cooldown → proposal={:?} (cooldown remaining {}ms)",
        denied.is_some(),
        remaining
    );

    // 4. After the cooldown, a second attempt is allowed.
    let t2 = T0 + COOLDOWN + 1;
    let proposal2 = loop_.ingest_failure("feat/auth", &failure("feat/auth"), t2);
    println!(
        "4. failure after cooldown → proposal={:?} (attempt #{})",
        proposal2.is_some(),
        loop_.attempts("feat/auth")
    );

    // 5. A2: the third attempt is prevented (max_attempts = 2).
    let t3 = t2 + COOLDOWN + 1;
    let denied3 = loop_.ingest_failure("feat/auth", &failure("feat/auth"), t3);
    println!(
        "5. third attempt → proposal={:?} (guard: attempts {}/{})",
        denied3.is_some(),
        loop_.attempts("feat/auth"),
        CiLoopConfig::new(2, COOLDOWN).max_attempts
    );

    // 6. T2: the stop switch denies further failures immediately.
    loop_.stop("feat/auth");
    let stopped = loop_.ingest_failure("feat/auth", &failure("feat/auth"), t3 + COOLDOWN + 1);
    println!("6. after stop() → proposal={:?}", stopped.is_some());
    loop_.resume("feat/auth");

    // 7. T3: a fix success resets the allowance and bumps the metrics.
    let metrics = loop_.record_fix_success("feat/auth");
    println!(
        "7. fix success → attempts reset to {}, metrics: proposed={}, delivered={}, suppressed={}, fix_successes={}",
        loop_.attempts("feat/auth"),
        metrics.proposed,
        metrics.delivered,
        metrics.suppressed,
        metrics.fix_successes
    );
}
