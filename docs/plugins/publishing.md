# Publishing a ContextBraid plugin

The M203 publishing guide (`docs/milestones/M203.md` T3): what a
reviewer checks before a plugin ships to other users, and the exact
artefact the packer produces.

## The artefact

`braid plugin pack .` produces `<id>-<version>.cbplugin` — a deflate
ZIP whose every entry lives under `<id>-<version>/`, containing the
plugin sources, `manifest.json` and a generated `CONTENTS.sha256`
(one `sha256  <path>` line per file, paths relative to the plugin
root). Build artefacts (`target/`, `.git/`) and stale archives are
never included.

## Signing

`braid plugin pack . --sign-key <64 hex>` signs the canonical manifest
bytes EdDSA (Ed25519) — the same scheme the M22 update manifests
verify — stores the hex signature in `manifest.json` and archives the
signed copy. Verification is the model's
`PluginManifest::verify_signature` (fail closed: missing or malformed
signatures are errors, never warnings). Key management rides the M204
signed-registry design; until then, publish the verifying key in the
plugin's README and keep the signing seed out of the repository.

## The review checklist

A reviewer (or you, pre-submit) confirms every line:

- [ ] `braid plugin test` exits 0 (schema, security lint, conformance).
- [ ] The manifest declares **only** the capabilities the handler
      implements; no wildcard hosts or dirs (validation rejects them).
- [ ] The entry command is an absolute path (or `/usr/bin/env
      <runtime>`); no shell metacharacters in `entry.args` (the lint
      fails on them).
- [ ] Write dirs are as narrow as the feature allows (never `/`); the
      handler re-checks path containment (the `dir_notes` example is
      the reference).
- [ ] Network hosts are exact names the plugin genuinely needs; the
      plugin makes no other egress (INV-08).
- [ ] Untrusted inputs (event payloads, fetch params, action args)
      are treated as data — never executed, never interpolated into
      shells (INV-11).
- [ ] The exchange limits are honest: the default `rpc_timeout_ms` /
      `max_output_bytes` suffice, or the manifest overrides them with
      values within the ceilings.
- [ ] The manifest is signed, and the verifying key is published
      alongside the plugin.
- [ ] `PRIVACY.md`-relevant behaviour (new network destinations, new
      stored data) is declared and documented in the plugin README.
- [ ] Version bumps change `manifest.json` `version` (the archive
      name carries it; `CONTENTS.sha256` pins the contents).

## Where plugins live locally

The daemon loads plugins from the run directory's `plugins/` folder
(declared, validated, consent-gated — see `docs/milestones/M202.md`).
A plugin the user has not consented to never gets past the host's
first-run prompt; a plugin the operator disabled never spawns.
