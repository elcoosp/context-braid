# Writing a ContextBraid plugin

The M203 developer guide (`docs/milestones/M203.md` T1/A1): from
nothing to a conformance-green plugin in one sitting. Everything here
is scriptable — the exact commands below are the A1 path
(`a1_scaffold_build_conform_dev_pack_round_trip` in
`crates/braid-cli/tests/plugin_cmd.rs`).

## The 30-minute path

```sh
# 1. Scaffold (pick the SDK language; the template is complete and buildable).
braid plugin new my-echo --sdk-path <repo>/crates/braid-plugin-sdk   # Rust
braid plugin new my-echo --lang ts                                  # TypeScript
braid plugin new my-echo --lang python                              # Python

# 2. Build (Rust only; ts/python are script plugins).
cd my-echo && cargo build --release

# 3. Dev loop: the conformance gate against your real child.
#    Add --watch to re-run it on every source change (hot reload).
braid plugin dev .

# 4. The full gate: conformance AND security linting (A2).
braid plugin test .

# 5. Pack the distributable (with CONTENTS.sha256; sign optionally).
braid plugin pack . --sign-key <64 hex chars>
```

## The protocol (what the SDK does for you)

The daemon's plugin host (`docs/milestones/M202.md`, implemented in
`crates/braid-daemon/src/plugins.rs`) drives every plugin child over
**line-delimited JSON-RPC on stdio**:

1. `initialize` — the host sends the daemon's protocol version; your
   SDK answers with the version it speaks (T4: a mismatch fails the
   exchange closed).
2. Then one request per exchange: `action.invoke`, `event`, `fetch`,
   `fs.write`.

The SDKs implement that loop; you implement one handler:

| SDK | File | Handler |
|---|---|---|
| Rust | `crates/braid-plugin-sdk` | `impl PluginHandler` + `serve_stdio` |
| TypeScript | `docs/plugins/sdk/braid-plugin-sdk.mjs` | `extends PluginHandler` + `serve` |
| Python | `docs/plugins/sdk/braid_plugin_sdk.py` | `extends PluginHandler` + `serve` |

Every SDK has a self-test:

```sh
node docs/plugins/sdk/braid-plugin-sdk.mjs --self-test
python3 docs/plugins/sdk/braid_plugin_sdk.py --self-test
cargo test -p braid-plugin-sdk
```

## Capabilities are the contract

`manifest.json` declares exactly what the plugin may do — events,
actions, network hosts (exact names, no wildcards), write dirs. The
host **denies undeclared requests before your process is contacted**
(M202 A2), and a capability change re-triggers the user's consent
prompt. Whatever you add to the manifest, implement the matching
handler method; whatever you implement, declare it — `plugin test`
cross-checks the conformance shape and the security lint flags drift.

## The five example plugins

`crates/braid-plugin-sdk/examples/` — one per extension point family:

1. `echo_action` — actions (`actions: ["echo"]`).
2. `host_greeter` — network fetches (`network_hosts: ["api.example.com"]`).
3. `dir_notes` — filesystem writes (`write_dirs: ["/tmp/braid-notes"]`).
4. `event_watcher` — events (`events: ["session.working", "session.completed"]`).
5. `settings_panel` — declarative settings panels (data, never executed — INV-11).

## Exit codes

`braid plugin test`/`dev` exit `0` when the gate passes, `1` when a
check or lint fails — wire them into your plugin's CI directly.
