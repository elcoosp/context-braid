//! The dashboard assembly (H-026 pipeline stage): the pure, blocking
//! recomposition of [`ProjectWorkspace`] payloads from the cheap input
//! snapshot. Split from `state.rs` by the M1 A3 source-file budget (the
//! mechanical `registry_asp.rs` pattern); the public paths are unchanged —
//! `state.rs` re-exports [`DashboardInputs`] and [`assemble_dashboard`].
//!
//! M71 (`docs/milestones/M71.md`): the project directory rides the input
//! snapshot; membership stamps the additive `project` reference (T3) and
//! drives the deterministic ordering (A2: favorites pin to the top of
//! their alert band, same-project workspaces stay adjacent under the
//! project name).

use anyhow::Result;
use braid_git::discovery::RepoRoot;
use braid_model::{
    AgentStatus, MatchContext, MatchDecision, ProjectWorkspace, RepoIntel, RepoRecency,
    TabContextPayload, TabMatchDetail, match_tab_v2,
};
use braid_platform::{PlatformHandles, resolve_editor_spec};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::catalogue::RepoDiscovery;
use crate::state::RepoMatch;

/// Everything `assemble_dashboard` needs, captured under the lock in one cheap
/// clone pass (H-026).
pub struct DashboardInputs {
    pub config: braid_model::BraidConfig,
    pub repos_root: PathBuf,
    /// Expanded discovery roots (M66 T1).
    pub roots: Vec<RepoRoot>,
    /// Expanded pinned repository paths (M66 T1).
    pub pinned: Vec<PathBuf>,
    pub tabs: Vec<TabContextPayload>,
    pub history: HashMap<(String, i64, i64), String>,
    /// M69 T1: the repository-activity recency the matcher's decay bump
    /// ages against (bindings' newest update per repo, fake-clock-able).
    pub recency: RepoRecency,
    pub editor_favorite: String,
    pub muted_until_ms: HashMap<String, u64>,
    /// M77 T3: repo → last receipts visit (the since-last-visit marker).
    pub receipts_last_visit: HashMap<String, u64>,
    /// M71 T3: the project directory — membership stamps the workspace
    /// payload and drives the deterministic ordering (A2).
    pub project_directory: braid_model::projects::ProjectDirectory,
    /// M70 T1: the persisted user corrections — pin/never/ignore decide
    /// inside the engine before the heuristics.
    pub corrections: braid_model::corrections::CorrectionLayer,
    /// M70 T2: the learned aliases feeding the matcher's alias channel.
    pub learned_aliases: braid_model::corrections::LearnedAliases,
    /// M190 (`docs/milestones/M190.md`): the vocabulary-embedding index
    /// behind the `[matching].embedding_signal` opt-in; the assembly
    /// consults it inside the blocking pass (the snapshot build reads
    /// repo-local files, which is `spawn_blocking` work).
    pub match_embeddings: Arc<crate::match_embedding::MatchEmbeddingIndex>,
    /// M182 (`docs/milestones/M182.md`): the CI-failure-to-agent-loop
    /// service the failing branch-CI payloads feed (T1). `None` keeps the
    /// pre-M182 behaviour for tests and benches.
    pub ci_loop: Option<Arc<crate::ci_loop_service::CiLoopService>>,
    pub now_millis: u64,
    pub platform: PlatformHandles,
    pub discovery: RepoDiscovery,
    /// The M66 T1 auto-detection inputs (`None` when
    /// `[repos.auto_detect]` is disabled); the candidates resolve inside
    /// the blocking assembly pass and ride the same discovery seam.
    pub auto: Option<braid_git::auto_detect::AutoDetectInputs>,
}

/// Grouped tabs, the learned match triples and the per-tab match
/// explanations (H-026 assembly output; M69 A2 rides the third slot).
pub type TabGroups = (
    HashMap<String, Vec<TabContextPayload>>,
    Vec<(String, i64, i64, String)>,
    HashMap<String, Vec<TabMatchDetail>>,
);

/// Groups the live tab payloads onto their matched repositories (H-026
/// assembly step) and returns the learned match triples alongside the
/// per-tab explanations.
///
/// M69 (`docs/milestones/M69.md` T1/T2): the multi-signal engine decides —
/// the M68 path evidence, the M43 task hints, opener inheritance, branch
/// mentions, recency and the haystack signals all score inside
/// [`braid_model::match_tab_v2`], so every binding carries a confidence
/// and reasons (A2) and symmetric evidence surfaces as ambiguous instead
/// of a guessed bind (A1). M71 T3: the project directory feeds the
/// declared project-alias channel. M70: the persisted corrections decide
/// first (pin/never/ignore) and the learned aliases feed the alias
/// channel.
/// The matcher channels beyond the core `(repos, history)` inputs,
/// bundled so `group_tabs_by_repo` stays under the pedantic arity limit
/// (the M13 sink-struct convention). The M190 embedding snapshot rides
/// the bundle: `None` keeps the engine at the M69 baseline.
struct MatchChannels<'a> {
    recency: &'a RepoRecency,
    projects: &'a braid_model::projects::ProjectDirectory,
    corrections: &'a braid_model::corrections::CorrectionLayer,
    aliases: &'a braid_model::corrections::LearnedAliases,
    embeddings: Option<std::sync::Arc<braid_model::match_embedding::RepoEmbeddings>>,
}

fn group_tabs_by_repo(
    tabs: &[TabContextPayload],
    repos: &[(String, PathBuf)],
    history: &HashMap<(String, i64, i64), String>,
    channels: &MatchChannels<'_>,
) -> TabGroups {
    let mut grouped: HashMap<String, Vec<TabContextPayload>> = HashMap::new();
    let mut learned: Vec<(String, i64, i64, String)> = Vec::new();
    let mut details: HashMap<String, Vec<TabMatchDetail>> = HashMap::new();
    // M86 A1 (`docs/milestones/M86.md`): the matcher's package intel is
    // fed from real workspace detection — the sub-project names
    // (packages/crates/modules) bind sessions to their repository with
    // explanations ("package X belongs to repo Y"). Cached per repo
    // (< 20 ms, A2); repos without members contribute nothing.
    let mut intel = RepoIntel::default();
    for (repo_name, repo_path) in repos {
        let report = braid_git::monorepo::detect_workspaces(repo_path);
        intel
            .packages
            .extend(braid_git::monorepo::repo_intel(repo_name, &report).packages);
    }
    let mut ctx = MatchContext::new(repos, history)
        .recency(channels.recency)
        .intel(&intel)
        .projects(channels.projects)
        .aliases(channels.aliases)
        .corrections(channels.corrections);
    if let Some(embeddings) = channels.embeddings.as_deref() {
        ctx.embeddings = Some(embeddings);
    }
    for tab in tabs {
        let decision = match_tab_v2(tab, &ctx);
        if let MatchDecision::Bind(outcome) = decision {
            learned.push((
                tab.browser.clone(),
                tab.window_id,
                tab.tab_id,
                outcome.repo.clone(),
            ));
            details
                .entry(outcome.repo.clone())
                .or_default()
                .push(TabMatchDetail {
                    browser: tab.browser.clone(),
                    window_id: tab.window_id,
                    tab_id: tab.tab_id,
                    repo: outcome.repo.clone(),
                    confidence: outcome.confidence,
                    reasons: outcome.reasons,
                });
            grouped.entry(outcome.repo).or_default().push(tab.clone());
        }
    }
    (grouped, learned, details)
}

/// Pure, blocking dashboard assembly: scans repos, reads git metadata and
/// groups tabs. Never touches shared mutable state, so it can run inside
/// `spawn_blocking` away from the daemon locks (H-026). Returns the projects
/// plus the tab→repo matches learned during assembly so the caller can write
/// them back with a short lock hold.
///
/// # Errors
///
/// Returns an error when the repositories root cannot be scanned.
pub fn assemble_dashboard(
    inputs: DashboardInputs,
) -> Result<(Vec<ProjectWorkspace>, Vec<RepoMatch>)> {
    let DashboardInputs {
        config,
        repos_root,
        roots,
        pinned,
        tabs,
        history,
        recency,
        muted_until_ms,
        receipts_last_visit,
        project_directory,
        corrections,
        learned_aliases,
        match_embeddings,
        ci_loop,
        now_millis,
        platform,
        discovery,
        auto,
        ..
    } = inputs;

    // M66 T1: the auto sources resolve inside the blocking pass (H-026 /
    // INV-01 — file reads never run under the actor), then ride the same
    // discovery seam the roots and pins use.
    let auto = auto
        .as_ref()
        .map_or_else(Vec::new, braid_git::auto_detect::candidate_paths);
    let repos = (discovery)(&roots, &pinned, &auto)?;
    // M68 T1/A1: worktrees are first-class workspaces (INV-13 capped).
    let repos = crate::catalogue::merge_worktrees(repos);
    // M110 T2: the forge-event notifications gate through one policy
    // snapshot built once per assembly pass (mute windows, quiet hours,
    // scope/kind policies — the engine decides, the reasons log).
    let notify_gate = crate::notify_policy::NotifyGate::from_snapshot(
        &config.notifications,
        now_millis,
        platform.clock.utc_offset_seconds(),
        &muted_until_ms,
    );
    let editor_spec = resolve_editor_spec(&config.editor.favorite);
    let editor_details = crate::state_timing::timed_list_editor_details(
        platform.windows.as_ref(),
        &repos_root,
        &config.editor.favorite,
    );

    // M190 (`docs/milestones/M190.md`): the opt-in vocabulary-embedding
    // channel — the snapshot build reads repo-local files, which is why
    // the index is consulted here inside the blocking pass and not under
    // the daemon locks. Off by default: the snapshot is `None` and the
    // engine scores exactly like the M69 baseline (A1).
    let embeddings = match_embeddings.snapshot_for(&repos);
    let (mut grouped, learned, mut details) = group_tabs_by_repo(
        &tabs,
        &repos,
        &history,
        &MatchChannels {
            recency: &recency,
            projects: &project_directory,
            corrections: &corrections,
            aliases: &learned_aliases,
            embeddings,
        },
    );

    let mut projects: Vec<ProjectWorkspace> = repos
        .into_iter()
        .filter_map(|(repo_name, repo_path)| {
            let mut tabs = grouped.remove(&repo_name).unwrap_or_default();
            tabs.sort_by(|a, b| {
                a.browser
                    .cmp(&b.browser)
                    .then(a.window_id.cmp(&b.window_id))
                    .then(a.tab_id.cmp(&b.tab_id))
            });

            // M58 T3 (`docs/milestones/M58.md`): the window titles are the
            // fallback agent signal when no companion reports — the status
            // degrades to `Idle` exactly like the pre-M58 shape otherwise.
            let editor_fallback =
                crate::editor_agents::editor_fallback(&editor_details, &repo_path);
            if tabs.is_empty() && !editor_fallback.present {
                return None;
            }
            if editor_fallback.present {
                tabs.insert(
                    0,
                    TabContextPayload {
                        browser: editor_spec.id.into(),
                        window_id: 0,
                        tab_id: 0,
                        opener_tab_id: None,
                        incognito: false,
                        url: format!("file://{}", repo_path.display()),
                        title: format!("{} — {}", editor_spec.label, repo_name),
                        context_snippet: repo_name.clone(),
                        status: editor_fallback.status,
                        is_focused: false,
                        window_bounds: None,
                        updated_at_ms: 0,
                        adapter_health: None,
                        task: None,
                        tty: None,
                        branch: None,
                        conversation_id: None,
                        remote_host: None,
                    },
                );
            }

            let has_alert = tabs.iter().any(|t| {
                matches!(
                    t.status,
                    AgentStatus::NeedsAttention | AgentStatus::Completed
                )
            });
            let git_meta = crate::state_timing::timed_engine_git_meta(&repo_path, &repo_name);
            let muted_until = muted_until_ms
                .get(&repo_name)
                .copied()
                .filter(|&until| until > now_millis)
                .unwrap_or(0);
            // M75 T3 + M76 T3: the forge-event seam raises the CI-failure
            // and PR-event notifications, deduplicated per event id (INV-14)
            // and policy-gated through the M110 snapshot (mute windows,
            // quiet hours, scope/kind policies).
            if let Some(ci) = &git_meta.branch_ci {
                crate::repo_alerts::notify_ci_failure(
                    platform.notifier.as_ref(),
                    &notify_gate,
                    &repo_name,
                    ci,
                );
                // M182 T1 (`docs/milestones/M182.md`): the same failing
                // payload proposes the failure pack to the loop service —
                // exactly-once per (repo, branch, head) (INV-14) behind
                // the loop guard (A2).
                if let Some(ci_loop) = ci_loop.as_deref() {
                    // The proposal is stored pending in the service; the
                    // return value is not the assembly's concern (the
                    // cockpit reads it through `ci_loop.status`).
                    let _ = ci_loop.observe_branch_ci(&repo_name, ci, now_millis);
                }
            }
            if !git_meta.pr_events.is_empty() {
                crate::repo_alerts::notify_pr_events(
                    platform.notifier.as_ref(),
                    &notify_gate,
                    &repo_name,
                    &git_meta.pr_events,
                );
            }
            // M77 T3: the visit marker read before `repo_name` moves into
            // the payload.
            let last_visit = receipts_last_visit.get(&repo_name).copied().unwrap_or(0);
            // M68 A1: the worktree → parent relation (grouping data).
            let relation = braid_git::worktrees::classify_worktree(&repo_path);
            // M69 A2: the explanations are taken before `repo_name` moves
            // into the payload.
            let match_details = details.remove(&repo_name).unwrap_or_default();
            // M71 T3: the project reference rides the payload when the
            // workspace belongs to a group.
            let project = project_directory.ref_for(&repo_name);
            Some(ProjectWorkspace {
                repo_name,
                repo_path: repo_path.to_string_lossy().into_owned(),
                git_branch: git_meta.branch,
                dirty_files: git_meta.dirty,
                favorite_editor: editor_spec.id.into(),
                last_commit_sha: git_meta.commit_sha,
                last_commit_msg: git_meta.commit_msg,
                last_commit_ts: git_meta.commit_ts,
                commit_sparkline: git_meta.sparkline,
                sparkline_png_path: git_meta.sparkline_png_path,
                sparkline_png_path_dark: git_meta.sparkline_png_path_dark,
                repo_url: git_meta.repo_url,
                recent_prs: crate::receipts::mark_new_receipts(git_meta.recent_prs, last_visit),
                main_ci_status: git_meta.main_ci_status,
                tabs,
                has_alert: has_alert && muted_until == 0,
                muted_until_ms: muted_until,
                worktree_of: relation.as_ref().map(|p| p.repo_path.display().to_string()),
                worktree_branch: relation.map(|p| p.branch),
                branch_ci: git_meta.branch_ci,
                pull_request: git_meta.pull_request,
                receipts_stale: git_meta.receipts_stale,
                // M79 A1: the forge provider's declared capabilities ride
                // the payload (additive); the UI degrades on absent verbs.
                forge_capabilities: git_meta.forge_capabilities,
                // M87 T2: the parent workspace summarizes its direct child
                // repositories (submodules and nested repos); a child's
                // actions target the child's own path.
                child_repos: git_meta.child_repos,
                // M88 T1: the forge fields' freshness rides the payload —
                // live / stale / unavailable with the reset time (A2).
                forge_freshness: git_meta.forge_freshness,
                // M69 A2: every binding exposes why it matched — the
                // per-tab explanations ride the workspace they bound to.
                match_details,
                project,
                // M80 A1: the branch's linked issues ride the payload
                // (additive); the `[issue_links]` gate is off by default
                // (M80 A2).
                issue_links: git_meta.issue_links,
                // M86 T2: the detected sub-projects ride the payload
                // (additive) — dashboard grouping/filter data.
                sub_projects: git_meta.sub_projects,
            })
        })
        .collect();

    // M71 A2: the deterministic ordering — alerting workspaces first, then
    // favorites pinned to the top of their band, same-project workspaces
    // adjacent under the project name, ungrouped repos by name.
    projects.sort_by(|a, b| {
        b.has_alert
            .cmp(&a.has_alert)
            .then_with(|| {
                let favorite = |p: &ProjectWorkspace| {
                    p.project
                        .as_ref()
                        .is_some_and(|reference| reference.favorite)
                };
                favorite(b).cmp(&favorite(a))
            })
            .then_with(|| {
                let slot = |p: &ProjectWorkspace| {
                    p.project
                        .as_ref()
                        .map_or_else(|| p.repo_name.clone(), |reference| reference.name.clone())
                };
                slot(a).cmp(&slot(b))
            })
            .then_with(|| a.repo_name.cmp(&b.repo_name))
    });
    Ok((projects, learned))
}
