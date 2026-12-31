# Signing key management — rotation and revocation runbook (M21 T3, M22 T1)

> **M21 T1:** "Obtain Developer ID certificates; store in CI via encrypted
> secrets/OIDC to a keychain … document key rotation and revocation
> runbook."

Two independent signing identities protect the release train:

| Identity | What it signs | Where the private key lives | Rotation window |
|---|---|---|---|
| **Developer ID Application** certificate (+ intermediates) | `ContextBraid.app`, the `braid` CLI helper, `braid-host` (hardened runtime, minimal entitlements — see [entitlements.md](entitlements.md)) | Apple Developer account; CI gets a scoped `.p12` import per run | Every 12 months (Apple certificate expiry) or immediately on suspected compromise |
| **EdDSA update key** (Ed25519 seed) | `braid-update-manifest.json` appcast entries (M22 T1) | GitHub Actions secret `CONTEXTBRAID_UPDATE_SIGNING_KEY` (hex seed), never written to disk or logs | Every 6 months, or immediately on suspected compromise |

## CI import (M21 T1)

`release.yml` creates a **temporary, ephemeral keychain** for the duration
of one job:

1. `security create-keychain` with a job-scoped password from the
   `CI_KEYCHAIN_PASSWORD` secret;
2. `security import` the `DEVELOPER_ID_P12` secret (`-P "$P12_PASSWORD"`),
   then `security set-key-partition-list` so `codesign` can use it
   non-interactively;
3. the keychain is deleted in a trailing `if: always()` step — the private
   key never persists on the runner.

The **designated requirement** is built per run from the team identifier
secret (`CONTEXTBRAID_TEAM_ID`) via
`braid_cli::installer::signing::designated_requirement`; it pins
`identifier "com.contextbraid.app"` (M21 T2) so TCC grants survive every
re-signed build.

## Rotation — Developer ID certificate

1. Create the new certificate pair in the Apple Developer account; keep the
   old one valid until the new build is fully rolled out.
2. Update the `DEVELOPER_ID_P12` / `P12_PASSWORD` secrets and, if the team
   identifier changed, `CONTEXTBRAID_TEAM_ID`.
3. Publish one release signed with the new identity; verify
   `spctl -a -vv` and the notarization log on a clean Mac.
4. Only after a successful rollout, revoke the old certificate in the
   Apple account and record the date here.

## Rotation — EdDSA update key

1. Generate a fresh Ed25519 seed locally
   (`openssl genpkey -algorithm ed25519` → hex-encode the 32-byte seed).
2. Update the `CONTEXTBRAID_UPDATE_SIGNING_KEY` secret and the published
   public key (`UPDATE_PUBKEY`) shipped in the clients
   (`braid update` and the Raycast bootstrap manifest verifier).
3. Ship one release whose updater accepts **both** the old and the new
   public key (key ids in the manifest), then drop the old key id in the
   next release.
4. Record the key id and date here.

## Revocation — suspected compromise

- **Developer ID:** revoke the certificate in the Apple Developer account
  immediately, rotate, and ship a new release; users' Gatekeeper will
  reject builds signed after revocation, which is the intended effect.
  Notify users through the release notes and update all clients (the
  daemon update path (M22) pulls the next signed release automatically).
- **EdDSA update key:** rotate the secret, publish a manifest signed with
  the new key (key id bump), and rely on the updater's fail-closed
  verification: tampered or invalidly signed manifests are rejected
  before download (M22 A1), so a stolen old key cannot push updates once
  the clients know the new public key.
- Record every incident in this file with date, scope and remediation.

## Verification gates (M21 T4)

After signing, the release pipeline runs
`cargo run -p xtask -- release-verify <artifact>` for every signed target: it parses
the `codesign -dv --verbose=4` report and fails the build on unsigned or
ad-hoc output or a missing hardened-runtime flag. Gate verdicts live in
`braid_cli::installer::signing::{parse_codesign_display,
assert_release_ready, verify_release_report}`.
