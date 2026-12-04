# ADR 0003 — Wire format: newline-delimited JSON on the UDS socket

- **Status:** Accepted (M5 T4, December 2026)
- **Deciders:** daemon/protocol maintainers
- **Context milestone:** [M5](../milestones/M5.md) · **Implemented by:** [M6](../milestones/M6.md) (schema), [M7](../milestones/M7.md) (server)

## Context

ContextBraid needs one wire format between the daemon and every client role (browser extension via the native-messaging shim, Raycast, CLI, future apps/plugins). The candidates:

1. **Newline-delimited JSON** over the Unix domain socket.
2. **Length-prefixed JSON** (4-byte LE length) on every hop.
3. **MessagePack** (binary, schema-less or schema-backed).

Constraints: the daemon is debuggable by humans (`nc -U`, `socat`, `jq`), the browser forces length-prefixed frames on its side of the shim, payloads are dashboard-sized (tens of KB) rather than media-sized, and local-first means no framing handshakes across a network.

## Decision

- **UDS socket: newline-delimited JSON**, one object per line, UTF-8, 1 MiB line cap (REQ-041). Chosen for debuggability (`socat - UNIX-CONNECT:… | jq`), trivial incremental parsing, and natural error-recovery semantics: an over-long or malformed line is drained and answered with a typed error while the connection stays usable (M0 H-007/H-020 behavior carries forward).
- **Native messaging: length-prefixed** 4-byte LE frames — this is the browser's own protocol; the shim re-frames to newline-delimited JSON on the socket side. Inbound frames are capped at 8 MiB and outbound at 1 MiB (M0 H-007; REQ-042/REQ-043).
- **No MessagePack.** The JSON payload is dashboard-shaped and benefits from field-name transparency; the schema (M6) provides the type safety a binary format would otherwise offer. A binary format would break `socat`-style debugging for marginal size wins (~20-30% on these payloads, measured to be irrelevant at 1.5 s cadence).

## Consequences

- Clients must escape newlines inside JSON strings (standard JSON already does).
- The 1 MiB line cap becomes a protocol constant surfaced in the handshake (`max_frame`).
- The v1 shim (M5 §8) rides the same framing — the legacy `type`-tagged messages are single JSON objects per line already, so shim mode needs no reframing.
- M6 generates the JSON Schema and TS validators **for the newline-delimited JSON shapes**; the native-messaging length prefix stays outside the schema's concern.

## Rejection notes

- *Length-prefixed everywhere*: rejected — it defeats shell-level debugging and duplicates the shim's framing on the socket hop with no benefit for line-sized messages.
- *gRPC/protobuf*: rejected — pulls a transitive runtime onto the local-first single-binary distribution for one socket.
- *MessagePack*: rejected for debuggability; revisit only if payloads grow 100× (M128 performance gate would re-open this).
