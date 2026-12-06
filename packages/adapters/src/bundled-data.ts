/**
 * Browser-safe loader for the bundled adapters (`packages/adapters/src/adapters/`):
 * the M34 runtime (`docs/milestones/M34.md`) imports this module from the
 * content script, so it must never touch `node:fs` — the manifests are static
 * JSON imports that every bundler (wxt/vite) inlines. The node loader for
 * lint/CLI use lives in `./bundled.ts`; both read the same committed corpus.
 *
 * Every manifest is validated through the v1 structural validator before it
 * reaches a consumer: a malformed bundled manifest is a repository bug and is
 * dropped (with a console error) instead of evaluated (INV-11: adapters are
 * data, and bad data never runs).
 */
import chatgptJson from './adapters/chatgpt.adapter.json';
import codexJson from './adapters/codex.adapter.json';
import devinJson from './adapters/devin.adapter.json';
import githubCopilotJson from './adapters/github-copilot.adapter.json';
import julesJson from './adapters/jules.adapter.json';
import claudeJson from './adapters/claude.adapter.json';
import deepseekJson from './adapters/deepseek.adapter.json';
import geminiJson from './adapters/gemini.adapter.json';
import googleFrJson from './adapters/google-fr.adapter.json';
import googleJson from './adapters/google.adapter.json';
import grokJson from './adapters/grok.adapter.json';
import microsoftCopilotJson from './adapters/microsoft-copilot.adapter.json';
import mistralJson from './adapters/mistral.adapter.json';
import perplexityJson from './adapters/perplexity.adapter.json';
import qwenJson from './adapters/qwen.adapter.json';
import zaiJson from './adapters/zai.adapter.json';
import { validateAdapter } from './validate.ts';
import type { AdapterManifest } from './types.ts';

const RAW_BUNDLED: AdapterManifest[] = [
  chatgptJson as unknown as AdapterManifest,
  codexJson as unknown as AdapterManifest,
  devinJson as unknown as AdapterManifest,
  githubCopilotJson as unknown as AdapterManifest,
  julesJson as unknown as AdapterManifest,
  claudeJson as unknown as AdapterManifest,
  deepseekJson as unknown as AdapterManifest,
  geminiJson as unknown as AdapterManifest,
  googleFrJson as unknown as AdapterManifest,
  googleJson as unknown as AdapterManifest,
  grokJson as unknown as AdapterManifest,
  microsoftCopilotJson as unknown as AdapterManifest,
  mistralJson as unknown as AdapterManifest,
  perplexityJson as unknown as AdapterManifest,
  qwenJson as unknown as AdapterManifest,
  zaiJson as unknown as AdapterManifest,
];

/**
 * Every bundled manifest that passes the v1 validator, in declaration order.
 * A manifest failing validation is reported and skipped, never half-loaded.
 */
export function loadBundledAdaptersData(): AdapterManifest[] {
  const adapters: AdapterManifest[] = [];
  for (const manifest of RAW_BUNDLED) {
    const issues = validateAdapter(manifest);
    if (issues.length > 0) {
      console.error(
        `[ContextBraid:adapters] bundled adapter ${manifest.id} failed v1 validation; skipping`,
        issues,
      );
      continue;
    }
    adapters.push(manifest);
  }
  return adapters;
}

/**
 * One bundled manifest by platform id, or `null` when the id is unknown or
 * the manifest failed validation — callers treat `null` as "no adapter".
 */
export function loadBundledAdapterData(id: string): AdapterManifest | null {
  return loadBundledAdaptersData().find((adapter) => adapter.id === id) ?? null;
}
