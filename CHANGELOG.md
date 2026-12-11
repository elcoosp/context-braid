# Changelog

All notable changes to ContextBraid are generated from Conventional Commits
by [git-cliff](https://git-cliff.com) (M31). The daemon, CLI, extension and
Raycast package share one workspace version (`[workspace.package].version`),
verified by `cargo run -p xtask -- version-check` before any tag lands.

## [0.2.0] - 2026-12-04

> Seed entry. `git-cliff --tag v0.2.0 -o CHANGELOG.md` regenerates this section
> from the commit history; the bullets below are the headline capabilities the
> v0.2.0 baseline shipped (audited at commit `a5e9dd3`, ROADMAP §3). Future
> tags are fully generated — do not hand-edit below this line.

### Features

- Local-first macOS Raycast cockpit linking Git repositories, editors and
  browser AI agents over a private Unix socket (INV-08: zero telemetry).
- Registry-driven adapter sensing (Z.ai, Qwen, Gemini, Google AI, DeepSeek,
  Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot, and the coding
  agents Codex/Jules/Devin/Copilot).
- Git engine on `gix` with worktrees as first-class workspaces, forge
  abstraction (GitHub/GitLab/Bitbucket/Gitea/Azure DevOps), safe git operations,
  diff service and repository-health signals.
- Artifact content-addressed store (CAS) with bounded archive inspection
  (zip-slip, zip-bomb, secret-scan detection).
- Protocol v2 (line-delimited JSON, schema-first) with snapshot + delta
  subscriptions and the Agent Status Protocol (ASP).

### Documentation

- `ROADMAP.md` (219 milestones, `docs/milestones/M*.md`), `AGENTS.md`,
  `PRIVACY.md`, `CONTRIBUTING.md`, `docs/releasing.md`.

## [Unreleased]

> Run `git-cliff --unreleased --dry-run` to preview this section from the
> commits since `v0.2.0`.
