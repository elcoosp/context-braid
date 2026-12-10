/**
 * @context-braid/client — typed protocol v2 client for ContextBraid.
 *
 * Generated marker: src/generated/schema-version.ts (via `cargo run -p xtask
 * -- codegen`). Sources of truth: crates/braid-proto/src/v2.rs (Rust),
 * docs/protocol/v2.md (spec).
 */
export * from "./types";
export * from "./validators";
export * from "./update-cta";
export * from "./socket";
export * from "./subscription";
export * from "./react";
export { PROTOCOL_SCHEMA_HASH, PROTOCOL_SCHEMA_VERSION } from "./generated/schema-version";
// M29 T1: the generated error-code registry (code → title/remedy/doc) is
// public API — M102's coded action toasts consume it client-side.
export * from "./generated/error-codes";
