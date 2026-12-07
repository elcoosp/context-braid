import { describe, expect, it } from 'vitest';
import {
  AI_HOST_PERMISSIONS,
  AI_MATCH_PATTERNS,
  BROWSERS,
  EDITORS,
  PLATFORMS,
  TERMINALS,
  isSupportedAiUrl,
  AI_OPTIONAL_MATCH_PATTERNS,
  AI_OPTIONAL_HOST_PERMISSIONS,
  platformForUrl,
} from '../../src/core/registry.gen';

/**
 * M35 (`docs/milestones/M35.md`) — the single platform registry compiled
 * into TypeScript. Acceptance criteria pinned here:
 *
 * - **A1** "Removing or adding a platform requires editing only the registry
 *   + adapter; codegen check passes in CI." (This file pins the generated
 *   constants; `cargo run -p xtask -- registry --check` is the CI gate.)
 * - **A2** "Look-alike hosts (`buzz.ai`, `z.ai.evil.com`) are not classified
 *   as Z.ai (tests)."
 * - **T2** the generated constants replace the hand-written `origins.ts`
 *   tables and the background `isSupportedAiUrl` probe (exact values pinned
 *   below so the generated manifest is behavior-preserving).
 */

describe('M35 T2 — generated match patterns replace origins.ts', () => {
  it('reproduces the audited content-script match patterns (M45 A1: none at install)', () => {
    // M45 T1: every platform's hosts are optional — the install-time
    // manifest content script matches nothing; the audited patterns live
    // in the optional list the dynamic registration consumes.
    expect(AI_MATCH_PATTERNS).toEqual([]);
    expect(AI_OPTIONAL_MATCH_PATTERNS).toEqual([
      'https://*.z.ai/*',
      'https://*.qwen.ai/*',
      'https://gemini.google.com/*',
      'https://www.google.com/search*',
      'https://www.google.fr/search*',
      'https://chat.deepseek.com/*',
      'https://chatgpt.com/codex/*',
      'https://jules.google.com/*',
      'https://app.devin.ai/*',
      'https://github.com/copilot/*',
      'https://claude.ai/*',
      'https://chatgpt.com/*',
      'https://www.perplexity.ai/*',
      'https://chat.mistral.ai/*',
      'https://grok.com/*',
      'https://copilot.microsoft.com/*',
    ]);
  });

  it('reproduces the audited host permissions (INV-08/INV-09: optional, do not grow)', () => {
    expect(AI_HOST_PERMISSIONS, 'M45 A1: a fresh install requests no host permissions').toEqual([]);
    for (const origin of [
      'https://*.z.ai/*',
      'https://*.qwen.ai/*',
      'https://gemini.google.com/*',
      'https://www.google.com/search*',
      'https://www.google.com/async/*',
      'https://www.google.fr/search*',
      'https://www.google.fr/async/*',
      'https://chat.deepseek.com/*',
    ]) {
      expect(AI_OPTIONAL_HOST_PERMISSIONS, origin).toContain(origin);
    }
  });
});

describe('M35 A2 — look-alike hosts never classify', () => {
  it('rejects hosts that only share a substring with a platform', () => {
    expect(isSupportedAiUrl('https://buzz.ai/c/1')).toBe(false);
    expect(isSupportedAiUrl('https://z.ai.evil.com/c/1')).toBe(false);
    expect(isSupportedAiUrl('https://notz.ai/c/1')).toBe(false);
    expect(isSupportedAiUrl('https://chat.deepseek.com.evil.io/a')).toBe(false);
    expect(isSupportedAiUrl('https://www.google.com.evil.io/search?udm=50')).toBe(false);
  });

  it('accepts the platform hosts (background isSupportedAiUrl parity)', () => {
    expect(isSupportedAiUrl('https://chat.z.ai/c/123')).toBe(true);
    expect(isSupportedAiUrl('https://z.ai')).toBe(true);
    expect(isSupportedAiUrl('https://chat.qwen.ai/some/where')).toBe(true);
    expect(isSupportedAiUrl('https://gemini.google.com/app')).toBe(true);
    expect(isSupportedAiUrl('https://www.google.com/search?q=plain')).toBe(true);
    expect(isSupportedAiUrl('https://chat.deepseek.com/a')).toBe(true);
    expect(isSupportedAiUrl(undefined)).toBe(false);
    expect(isSupportedAiUrl('http://chat.z.ai/c/1')).toBe(false);
    expect(isSupportedAiUrl('not-a-url')).toBe(false);
  });
});

describe('M35 T3 — platformForUrl drives the Raycast-style detectors', () => {
  it('classifies every registry platform', () => {
    expect(platformForUrl('https://chat.z.ai/c/1')?.id).toBe('zai');
    expect(platformForUrl('https://gemini.google.com/app')?.id).toBe('gemini');
    expect(platformForUrl('https://www.google.com/search?q=x')?.id).toBe('google');
    expect(platformForUrl('https://www.google.fr/search?q=x')?.id).toBe('google-fr');
    expect(platformForUrl('https://claude.ai/chat')?.id).toBe('claude');
    expect(platformForUrl('https://chatgpt.com/c/1')?.id).toBe('chatgpt');
    expect(platformForUrl('https://github.com/copilot/123')?.id).toBe('github-copilot');
    expect(platformForUrl('https://github.com/')).toBeNull();
    expect(platformForUrl('https://www.google.com/maps')).toBeNull();
    expect(platformForUrl('not-a-url')).toBeNull();
  });

  it('shows every adapter-backed platform in extension scope only', () => {
    const adapterPlatforms = PLATFORMS.filter((platform) => platform.adapterId);
    expect(adapterPlatforms.map((platform) => platform.adapterId).sort()).toEqual([
      'chatgpt',
      'claude',
      'codex',
      'deepseek',
      'devin',
      'gemini',
      'github-copilot',
      'google',
      'google-fr',
      'grok',
      'jules',
      'microsoft-copilot',
      'mistral',
      'perplexity',
      'qwen',
      'zai',
    ]);
    for (const platform of adapterPlatforms) {
      expect(platform.raycastOnly ?? false).toBe(false);
    }
  });
});

describe('M35 T1 — browsers, editors and terminals are registry data', () => {
  it('declares the shipped browsers (M46: the identity list grew to the supported matrix)', () => {
    const ids = BROWSERS.map((browser) => browser.id);
    for (const legacy of ['chrome', 'brave', 'edge', 'firefox']) {
      expect(ids, `${legacy} is still declared`).toContain(legacy);
    }
    // M46 T3: the forks and channels are first-class identities.
    for (const added of ['arc', 'vivaldi', 'opera', 'chromium', 'firefox-developer', 'firefox-nightly', 'librewolf', 'waterfox', 'zen']) {
      expect(ids, `${added} declared`).toContain(added);
    }
    expect(BROWSERS.find((browser) => browser.id === 'arc')?.displayName).toBe('Arc');
    expect(BROWSERS.find((browser) => browser.id === 'vivaldi')?.displayName).toBe('Vivaldi');
    expect(BROWSERS.find((browser) => browser.id === 'opera')?.displayName).toBe('Opera');
  });

  it('keeps the editor aliases and the Zed fallback', () => {
    const vscode = EDITORS.find((editor) => editor.id === 'vscode');
    expect(vscode?.aliases).toEqual(['vscode', 'code', 'visual studio code']);
    const defaults = EDITORS.filter((editor) => editor.isDefault);
    expect(defaults).toHaveLength(1);
    expect(defaults[0]?.id).toBe('zed');
  });

  it('declares the terminal emulators and terminal editors (M57/M64 seam)', () => {
    expect(TERMINALS.filter((terminal) => terminal.kind === 'emulator').map((t) => t.id)).toEqual([
      'terminal-app',
      'iterm2',
      'warp',
      'ghostty',
      'kitty',
      'alacritty',
      'wezterm',
    ]);
    expect(TERMINALS.find((terminal) => terminal.id === 'helix')?.exeNames).toEqual(['hx']);
  });
});
