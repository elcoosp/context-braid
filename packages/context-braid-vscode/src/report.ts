/**
 * The companion's ASP report builder (M58 T2, `docs/milestones/M58.md`,
 * `docs/adr/0011-editor-companion-asp-acp.md`).
 *
 * Pure functions: the editor state in, the `braid agent report` argv out.
 * The companion delivers through the shipped CLI (the M55 hook convention),
 * so the socket path, the `session.open` handshake, the peer-uid audit and
 * the ASP bounds all stay in one implementation — the Rust daemon's.
 */

/** The four-state ASP grammar (`docs/asp.md` §4). */
export type AspState = 'working' | 'needs_attention' | 'completed' | 'idle';

/** The companion's reporter identity on the cockpit tab. */
export const COMPANION_AGENT = 'vscode';

/** Wire bound (`docs/asp.md` §3): the branch field is capped at 200. */
const BRANCH_LIMIT = 200;

/** One observable editor state the companion reports. */
export interface CompanionState {
  /** The workspace folder path (the repo hint the resolver seam maps). */
  workspaceRoot: string;
  /** The git branch, when the git extension answered. */
  branch?: string;
  /** Whether the editor window is focused (`M58 T2`). */
  focused: boolean;
  /** The ASP state to report. */
  state: AspState;
  /** Optional human title. */
  title?: string;
}

/** FNV-1a 64 over a string, hex-encoded — the stable session id base. */
export function fnv1a64Hex(input: string): string {
  let hash = 0xcbf29ce484222325n;
  for (let index = 0; index < input.length; index += 1) {
    hash ^= BigInt(input.charCodeAt(index));
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return hash.toString(16).padStart(16, '0');
}

/**
 * The stable session id for a workspace: deterministic across daemon
 * restarts (re-reports refresh one cockpit tab, never leak new ones — the
 * M54 contract).
 */
export function sessionIdFor(editorId: string, workspaceRoot: string): string {
  return `${editorId}:${fnv1a64Hex(workspaceRoot)}`;
}

/** Clamps a string field to the ASP bound (`docs/asp.md` §3). */
export function clamp(value: string, max: number): string {
  return value.length <= max ? value : value.slice(0, max);
}

/**
 * Builds the `braid agent report` argv for one companion state. The
 * workspace folder rides `--repo` (an absolute path wins over `--cwd` in
 * the M53 resolver seam), and the M58 fields ride `--branch`/`--focused`.
 */
export function reportArgs(state: CompanionState): string[] {
  const args = [
    'agent',
    'report',
    '--state',
    state.state,
    '--agent',
    COMPANION_AGENT,
    '--session',
    sessionIdFor(COMPANION_AGENT, state.workspaceRoot),
    '--repo',
    state.workspaceRoot,
    '--focused',
    state.focused ? 'true' : 'false',
  ];
  if (state.branch) {
    args.push('--branch', clamp(state.branch, BRANCH_LIMIT));
  }
  if (state.title) {
    args.push('--title', clamp(state.title, BRANCH_LIMIT));
  }
  return args;
}
