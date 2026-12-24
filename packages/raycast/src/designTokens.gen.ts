//
// designTokens.gen.ts — GENERATED from `design/tokens.json` by `scripts/design/sync.mjs`.
// DO NOT EDIT: run `pnpm run design:sync` after editing the tokens file.
//
// M123 T2 (`docs/milestones/M123.md`): one tokens file generates the
// Swift and TS constants (A1), so the native surfaces and Raycast render
// identical status glyphs (A2). Source of truth: M123 T2.
//

import { Color, Icon } from "@raycast/api";

/** The canonical session-status vocabulary (the wire strings). */
export const CANONICAL_SESSION_STATUSES = [
  "needs_attention",
  "working",
  "completed",
  "idle",
  "live",
  "stale",
  "degraded",
  "unknown",
  "blind",
  "archived",
  "failing",
  "muted",
] as const;

export type SessionStatus = (typeof CANONICAL_SESSION_STATUSES)[number];

/** The app-level menu-bar states (`MenuBarIconState` case names). */
export const CANONICAL_MENU_BAR_STATES = [
  "idle",
  "working",
  "needsAttention",
  "completed",
  "paused",
  "disconnected",
] as const;

export type MenuBarState = (typeof CANONICAL_MENU_BAR_STATES)[number];

/** One status presentation: the Raycast icon, the semantic tint and
 * the accessibility word (`word` is `null` on menu-bar states, which
 * carry no word). The same table exists in Swift
 * (`BraidDesign.sessionGlyphs`) — A2 keeps both surfaces on it. */
export interface StatusGlyph {
  icon: Icon;
  tintColor: Color;
  word: string | null;
}

export const SESSION_GLYPHS: Record<SessionStatus, StatusGlyph> = {
  needs_attention: { icon: Icon.ExclamationMark, tintColor: Color.Red, word: "needs attention" },
  working: { icon: Icon.Gear, tintColor: Color.Blue, word: "working" },
  completed: { icon: Icon.CheckCircle, tintColor: Color.Green, word: "completed" },
  idle: { icon: Icon.Moon, tintColor: Color.SecondaryText, word: "idle" },
  live: { icon: Icon.Bolt, tintColor: Color.Blue, word: "live" },
  stale: { icon: Icon.Clock, tintColor: Color.Orange, word: "stale" },
  degraded: { icon: Icon.Warning, tintColor: Color.Orange, word: "degraded" },
  unknown: { icon: Icon.QuestionMark, tintColor: Color.SecondaryText, word: "unknown" },
  blind: { icon: Icon.EyeSlash, tintColor: Color.Orange, word: "blind" },
  archived: { icon: Icon.Archive, tintColor: Color.SecondaryText, word: "archived" },
  failing: { icon: Icon.Warning, tintColor: Color.Red, word: "CI failed" },
  muted: { icon: Icon.BellDisabled, tintColor: Color.SecondaryText, word: "muted" },
};

export const MENU_BAR_GLYPHS: Record<MenuBarState, StatusGlyph> = {
  idle: { icon: Icon.Circle, tintColor: Color.SecondaryText, word: null },
  working: { icon: Icon.Bolt, tintColor: Color.Blue, word: null },
  needsAttention: { icon: Icon.ExclamationMark, tintColor: Color.Red, word: null },
  completed: { icon: Icon.CheckCircle, tintColor: Color.Green, word: null },
  paused: { icon: Icon.Pause, tintColor: Color.SecondaryText, word: null },
  disconnected: { icon: Icon.BoltDisabled, tintColor: Color.SecondaryText, word: null },
};

/** The glyph for one session status; an unrecognized status degrades
 * to the honest unknown indicator (INV-15). */
export function sessionGlyph(status: string): StatusGlyph {
  return SESSION_GLYPHS[status as SessionStatus] ?? SESSION_GLYPHS.unknown;
}
