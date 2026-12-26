import fs from "node:fs";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  UPDATE_PUBKEY_HEX,
  UpdateManifestError,
  assertManifestPinsArtifact,
  sha256Hex,
  verifyManifestSignature,
} from "./updateManifest";

/**
 * M22 T4 (`docs/milestones/M22.md`): "Raycast bootstrap verifies the
 * artifact against the signed manifest or defers to the app's updater."
 *
 * The vectors under `packages/testkit/src/vectors/update-manifest/` are
 * produced by the real Rust signer (`braid_daemon::update::sign_manifest`
 * through the `update_manifest_vectors.rs` replay test, which re-signs and
 * compares byte-for-byte on every `cargo test` run), so these tests prove
 * the TypeScript verifier accepts exactly what the release pipeline emits
 * and rejects every tamper class the Rust side rejects (fail closed, A1).
 */

const VECTOR_DIR = path.resolve(
  fileURLToPath(new URL(import.meta.url)),
  "../../../../testkit/src/vectors/update-manifest",
);

function readVector(name: string): string {
  return fs.readFileSync(path.join(VECTOR_DIR, name), "utf8");
}

/** The manifest bytes exactly as the Rust signer published them. */
const MANIFEST_JSON = readVector("braid-update-manifest.json");
const MANIFEST_SIG = readVector("braid-update-manifest.json.sig").trim();
const FIXTURE_PUBKEY = (
  JSON.parse(readVector("meta.json")) as {
    public_key_hex: string;
  }
).public_key_hex;
const ARTIFACT = fs.readFileSync(path.join(VECTOR_DIR, "artifact.bin"));

describe("update manifest signature verification (M22 T4)", () => {
  it("verifies the Rust-signed release manifest over its exact bytes", () => {
    const manifest = verifyManifestSignature(
      MANIFEST_JSON,
      MANIFEST_SIG,
      FIXTURE_PUBKEY,
    );
    expect(manifest.version).toBe("1.1.0");
    expect(manifest.channel).toBe("stable");
    expect(manifest.artifact_url).toContain("braid-macos-universal");
    expect(manifest.artifact_sha256).toMatch(/^[0-9a-f]{64}$/);
  });

  it("rejects a single flipped byte in the manifest (fail closed, A1)", () => {
    const tampered = MANIFEST_JSON.replace("1.1.0", "9.9.9");
    expect(tampered).not.toBe(MANIFEST_JSON);
    expect(() =>
      verifyManifestSignature(tampered, MANIFEST_SIG, FIXTURE_PUBKEY),
    ).toThrow(UpdateManifestError);
  });

  it("rejects a signature from a foreign keypair", () => {
    const foreign = crypto.generateKeyPairSync("ed25519");
    const foreignHex = foreign.publicKey
      .export({ format: "der", type: "spki" })
      .subarray(-32)
      .toString("hex");
    expect(foreignHex).not.toBe(FIXTURE_PUBKEY);
    expect(() =>
      verifyManifestSignature(MANIFEST_JSON, MANIFEST_SIG, foreignHex),
    ).toThrow(UpdateManifestError);
  });

  it("rejects malformed signature or key hex", () => {
    expect(() =>
      verifyManifestSignature(MANIFEST_JSON, "nothex", FIXTURE_PUBKEY),
    ).toThrow(UpdateManifestError);
    expect(() =>
      verifyManifestSignature(MANIFEST_JSON, MANIFEST_SIG, "zz"),
    ).toThrow(UpdateManifestError);
    expect(() =>
      verifyManifestSignature(
        MANIFEST_JSON,
        MANIFEST_SIG,
        `${FIXTURE_PUBKEY}00`,
      ),
    ).toThrow(UpdateManifestError);
  });

  it("pins the artifact digest and the extension version to the manifest", () => {
    const manifest = verifyManifestSignature(
      MANIFEST_JSON,
      MANIFEST_SIG,
      FIXTURE_PUBKEY,
    );
    const digest = sha256Hex(new Uint8Array(ARTIFACT));
    expect(digest).toBe(manifest.artifact_sha256);
    expect(() =>
      assertManifestPinsArtifact(manifest, digest, manifest.version),
    ).not.toThrow();

    // A one-byte artifact flip is rejected (A1: tampered payload).
    const flipped = new Uint8Array(ARTIFACT);
    flipped[0] ^= 0xff;
    expect(() =>
      assertManifestPinsArtifact(
        manifest,
        sha256Hex(flipped),
        manifest.version,
      ),
    ).toThrow(UpdateManifestError);

    // The bootstrap only ever installs the version it was pinned to.
    expect(() => assertManifestPinsArtifact(manifest, digest, "0.2.0")).toThrow(
      UpdateManifestError,
    );
  });

  it("keeps the embedded release public key in sync with the Rust constant", () => {
    const rustSource = fs.readFileSync(
      path.resolve(
        process.cwd(),
        "../../crates/braid-cli/src/installer/update.rs",
      ),
      "utf8",
    );
    const match = rustSource.match(
      /UPDATE_PUBKEY_HEX: &str =\s*\n\s*"([0-9a-f]{64})"/,
    );
    expect(match).not.toBeNull();
    // The mirror drifts only together with `docs/security/key-rotation.md`.
    expect(UPDATE_PUBKEY_HEX).toBe(match?.[1]);
  });
});
