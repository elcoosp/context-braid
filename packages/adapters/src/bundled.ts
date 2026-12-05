/**
 * Loader for the bundled adapters (`packages/adapters/src/adapters/`): the
 * prototype manifests proving M33 A1 — the five current platforms are
 * expressible as pure data, without hooks.
 */
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { AdapterManifest } from './types.ts';

const ADAPTER_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'adapters');

function parseAdapterFile(file: string): AdapterManifest {
  const raw = JSON.parse(readFileSync(path.join(ADAPTER_DIR, file), 'utf8')) as AdapterManifest;
  return raw;
}

/** Sorted ids of every bundled adapter manifest. */
export const ADAPTER_IDS: string[] = readdirSync(ADAPTER_DIR)
  .filter((file) => file.endsWith('.adapter.json'))
  .map((file) => file.replace(/\.adapter\.json$/, ''))
  .sort();

/**
 * Loads every bundled manifest as id → parsed JSON.
 *
 * # Errors
 *
 * Propagates filesystem/JSON errors; the bundled corpus is committed, so a
 * throw here is a repository bug.
 */
export function loadBundledAdapters(): Map<string, AdapterManifest> {
  const adapters = new Map<string, AdapterManifest>();
  for (const id of ADAPTER_IDS) {
    adapters.set(id, parseAdapterFile(`${id}.adapter.json`));
  }
  return adapters;
}

/**
 * Loads one bundled manifest by platform id.
 *
 * # Errors
 *
 * Throws when the id has no bundled manifest.
 */
export function loadBundledAdapter(id: string): AdapterManifest {
  if (!ADAPTER_IDS.includes(id)) {
    throw new Error(`no bundled adapter for platform ${id}; known: ${ADAPTER_IDS.join(', ')}`);
  }
  return parseAdapterFile(`${id}.adapter.json`);
}
