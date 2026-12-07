# Terminal focus capability matrix (M57)

> M57 — Terminal focus integration and multiplexer awareness
> (`docs/milestones/M57.md`, T3: "Capability matrix per terminal shown in
> docs and settings"). The matrix is **generated from the platform
> registry** (`registry/terminals.yaml` via `cargo run -p xtask --
> registry`); `braid_platform::terminal::capability_matrix()` returns the
> same rows for settings UIs. Edit the registry, regenerate, and this page
> follows — never edit a driver arm in code (M35 A3).

## Focus drivers

| Driver | Terminals | Mechanism | Session targeting |
|---|---|---|---|
| `applescript-tty` | Terminal.app, iTerm2 | AppleScript raising the tab/session whose `tty` matches (direct `osascript` spawn, tty sanitized first — INV-11) | yes |
| `remote-control` | kitty | `kitty @ ls` (query) → window id whose foreground process owns the tty → `kitty @ focus-window --match id:<id>` | yes |
| `cli` | WezTerm, tmux | `wezterm cli list --format json` → pane id → `wezterm cli activate-pane --pane-id <id>`; `tmux list-panes -a -F …` → stable pane id `%N` → `tmux switch-client -t %N` | yes |
| `title-ax` | Ghostty, Alacritty, Warp | window-title + AX best effort; with only a tty there is no title evidence, so the flow **degrades to app activation** | no (app-level) |
| `cli` (session-attach only) | zellij | zellij exposes no external pane targeting; the flow is a best-effort `zellij attach` and reports `SessionOnly` (INV-15 honest state) | degraded |

## The registry rows

| id | kind | driver | session targeting | macOS bundle |
|---|---|---|---|---|
| `terminal-app` | emulator | applescript-tty | yes | `com.apple.Terminal` |
| `iterm2` | emulator | applescript-tty | yes | `com.googlecode.iterm2` |
| `warp` | emulator | title-ax | no | `dev.warp.Warp-Stable` |
| `ghostty` | emulator | title-ax | no | `com.mitchellh.ghostty` |
| `kitty` | emulator | remote-control | yes | `net.kovidgoyal.kitty` |
| `alacritty` | emulator | title-ax | no | `org.alacritty` |
| `wezterm` | emulator | cli | yes | `com.github.wez.wezterm` |
| `tmux` | multiplexer | cli | yes (pane id) | — |
| `zellij` | multiplexer | cli | no (session attach) | — |

## Wire and config surfaces

- **`terminal.focus`** (`docs/protocol/v2.md` §5): `{tty?, pid?}` — the
  daemon resolves `[terminals].default` through the registry (unknown id ⇒
  `E3003`), addresses the session (pid → tty via the M53 sweep) and runs
  the driver flow off the actor loop (INV-01). The result reports
  `terminal_id` / `driver` / `session_targeted` / `note` / `selector`.
- **Graceful degradation (A2):** a query miss or an unsupported driver
  never fails the jump — it raises the terminal app instead and answers
  `session_targeted: false` with note `app_fallback`. `E5001` is returned
  only when even the fallback failed.
- **`config.set`/`config.get`**: `[terminals] default` is the preferred
  terminal (T4); it replaces the hard-coded `open -a Terminal` in
  `repo.open` (`target: "terminal"`).
- **`braid config`/settings** render this page's matrix through
  `capability_matrix()`; the demo (`cargo run -p braid-platform
  --example terminal_focus_demo`) prints the live rows.
