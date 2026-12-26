import crypto from "node:crypto";

/**
 * M22 T4 (`docs/milestones/M22.md`): "Raycast bootstrap verifies the
 * artifact against the signed manifest or defers to the app's updater."
 *
 * This module is the TypeScript half of the M22 update-trust seam: the
 * release pipeline (`xtask update-manifest` → `braid_daemon::update::
 * sign_manifest`) publishes `braid-update-manifest.json` plus a detached
 * Ed25519 signature over its **exact bytes** (no canonicalisation — any
 * re-ordering, whitespace or field edit invalidates the signature, M22
 * A1 fail-closed). The Rust verifier is
 * `braid_daemon::update::verify_manifest_signature`; the shared replay
 * vectors live in `packages/testkit/src/vectors/update-manifest/` and are
 * signed by the real Rust signer on every `cargo test` run
 * (`crates/braid-cli/tests/update_manifest_vectors.rs`).
 *
 * The public key mirrors `UPDATE_PUBKEY_HEX` in
 * `crates/braid-cli/src/installer/update.rs`; a drift test pins the two
 * constants together (they rotate only via `docs/security/key-rotation.md`).
 */

/**
 * The release update public key (Ed25519, hex) — the byte-for-byte mirror
 * of `UPDATE_PUBKEY_HEX` in `crates/braid-cli/src/installer/update.rs`
 * (drift-pinned by `updateManifest.test.ts`).
 */
export const UPDATE_PUBKEY_HEX =
  "1c9a2f0b8d2e6f37a1b4c5d6e7f8099aabbccddeeff001122334455667788990";

/** RFC 8410 SPKI DER prefix that wraps a raw 32-byte Ed25519 public key. */
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

/** The EdDSA-signed update manifest (mirror of `braid_daemon::update::UpdateManifest`). */
export interface UpdateManifest {
  /** The version the artifact ships (semver-ish `MAJOR.MINOR.PATCH`). */
  version: string;
  /** The channel the entry belongs to. */
  channel: "stable" | "beta";
  /** Where the artifact downloads from. */
  artifact_url: string;
  /** The lowercase hex SHA-256 of the artifact. */
  artifact_sha256: string;
  /** Minimum OS version the artifact requires (T2 gating). */
  min_system_version?: string;
  /** Staged-rollout percentage (`0..=100`); absent = 100 % (T2). */
  rollout_percent?: number;
  /** Release notes for the update affordance. */
  notes?: string;
}

/** Why a manifest/artifact bundle was rejected (mirrors `UpdateVerifyError`). */
export type UpdateManifestErrorReason =
  | "BadHexEncoding"
  | "BadSignature"
  | "Malformed"
  | "VersionPin"
  | "DigestMismatch";

/** Fail-closed rejection of an update manifest or its artifact (M22 A1). */
export class UpdateManifestError extends Error {
  /** The machine-readable rejection reason. */
  readonly reason: UpdateManifestErrorReason;

  constructor(reason: UpdateManifestErrorReason, message: string) {
    super(message);
    this.name = "UpdateManifestError";
    this.reason = reason;
  }
}

function decodeHex(
  hex: string,
  expectedBytes: number,
  label: string,
): Buffer {
  if (!/^[0-9a-fA-F]+$/.test(hex) || hex.length % 2 !== 0) {
    throw new UpdateManifestError(
      "BadHexEncoding",
      `the ${label} is not valid hex`,
    );
  }
  const bytes = Buffer.from(hex, "hex");
  if (bytes.length !== expectedBytes) {
    throw new UpdateManifestError(
      "BadHexEncoding",
      `the ${label} must be ${expectedBytes} bytes, got ${bytes.length}`,
    );
  }
  return bytes;
}

/** Parses and shape-validates a manifest (fail closed on every field). */
function parseManifest(raw: string): UpdateManifest {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw) as unknown;
  } catch {
    throw new UpdateManifestError(
      "Malformed",
      "the update manifest is not valid JSON",
    );
  }
  const manifest = parsed as UpdateManifest;
  if (
    typeof manifest.version !== "string" ||
    manifest.version.length === 0 ||
    (manifest.channel !== "stable" && manifest.channel !== "beta") ||
    typeof manifest.artifact_url !== "string" ||
    manifest.artifact_url.length === 0 ||
    typeof manifest.artifact_sha256 !== "string" ||
    !/^[0-9a-f]{64}$/.test(manifest.artifact_sha256)
  ) {
    throw new UpdateManifestError(
      "Malformed",
      "the update manifest is missing or malformed required fields",
    );
  }
  if (
    manifest.min_system_version !== undefined &&
    typeof manifest.min_system_version !== "string"
  ) {
    throw new UpdateManifestError(
      "Malformed",
      "the update manifest min_system_version must be a string",
    );
  }
  if (
    manifest.rollout_percent !== undefined &&
    (typeof manifest.rollout_percent !== "number" ||
      !Number.isInteger(manifest.rollout_percent) ||
      manifest.rollout_percent > 100)
  ) {
    throw new UpdateManifestError(
      "Malformed",
      "the update manifest rollout_percent must be an integer in 0..=100",
    );
  }
  if (manifest.notes !== undefined && typeof manifest.notes !== "string") {
    throw new UpdateManifestError(
      "Malformed",
      "the update manifest notes must be a string",
    );
  }
  return manifest;
}

/**
 * Verifies the Ed25519 signature over the manifest's **exact published
 * bytes** and returns the parsed manifest. Any tamper — re-ordering,
 * whitespace, field edits — fails closed (M22 A1), matching
 * `braid_daemon::update::verify_manifest_signature`.
 */
export function verifyManifestSignature(
  manifestJson: string,
  signatureHex: string,
  publicKeyHex: string = UPDATE_PUBKEY_HEX,
): UpdateManifest {
  const keyBytes = decodeHex(publicKeyHex, 32, "update public key");
  const signature = decodeHex(signatureHex, 64, "manifest signature");
  const publicKey = crypto.createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, keyBytes]),
    format: "der",
    type: "spki",
  });
  const ok = crypto.verify(
    null,
    Buffer.from(manifestJson, "utf8"),
    publicKey,
    signature,
  );
  if (!ok) {
    throw new UpdateManifestError(
      "BadSignature",
      "the update manifest signature does not verify",
    );
  }
  return parseManifest(manifestJson);
}

/**
 * Pins a verified manifest to an artifact digest and the bootstrap's own
 * release version: the bootstrap only ever installs the version it was
 * pinned to (M106 T2) whose bytes hash to the manifest's `artifact_sha256`.
 */
export function assertManifestPinsArtifact(
  manifest: UpdateManifest,
  artifactSha256Hex: string,
  pinnedVersion: string,
): void {
  if (manifest.version !== pinnedVersion) {
    throw new UpdateManifestError(
      "VersionPin",
      `the signed manifest targets ${manifest.version}, but the bootstrap is pinned to ${pinnedVersion}`,
    );
  }
  const digest = artifactSha256Hex.toLowerCase();
  if (digest !== manifest.artifact_sha256) {
    throw new UpdateManifestError(
      "DigestMismatch",
      `artifact sha256 mismatch: the signed manifest pins ${manifest.artifact_sha256} but the payload hashes to ${digest}`,
    );
  }
}

/** The lowercase hex SHA-256 of `bytes`. */
export function sha256Hex(bytes: Uint8Array): string {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}
