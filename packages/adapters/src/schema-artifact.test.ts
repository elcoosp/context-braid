/**
 * M33 T3 — the JSON Schema artifact (`schema/adapter.v1.json`), the canonical
 * machine-readable spec of adapter.json v1 that external tooling (xtask
 * codegen, M34 runtime, editor plugins) consumes.
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCHEMA_PATH = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../schema/adapter.v1.json',
);

interface JsonSchema {
  $schema?: string;
  title?: string;
  type?: string;
  required?: string[];
  additionalProperties?: boolean;
  properties?: Record<string, unknown>;
  $defs?: Record<string, unknown>;
}

describe('adapter.v1.json schema artifact (M33 T3)', () => {
  const schema = JSON.parse(readFileSync(SCHEMA_PATH, 'utf8')) as JsonSchema;

  it('declares draft 2020-12 like the protocol schema (schema/protocol.v2.json)', () => {
    expect(schema.$schema).toBe('https://json-schema.org/draft/2020-12/schema');
  });

  it('requires the ten top-level v1 fields the validator enforces', () => {
    expect(schema.required).toEqual([
      'format',
      'formatVersion',
      'id',
      'name',
      'urls',
      'capabilities',
      'signals',
      'artifacts',
      'health',
      'i18n',
    ]);
  });

  it('closes the top-level object (additionalProperties: false)', () => {
    expect(schema.additionalProperties).toBe(false);
  });

  it('defines every v1 field and the shared $defs', () => {
    for (const key of [
      'format',
      'formatVersion',
      'id',
      'name',
      'urls',
      'capabilities',
      'signals',
      'conversation',
      'artifacts',
      'health',
      'permissions',
      'hooks',
      'i18n',
      // M146 T1 / M148 T1: the delivery and last-response surfaces ride
      // the machine-readable spec too (the validator's whitelist mirror).
      'turn',
      'task',
      'composer',
      'lastResponse',
    ]) {
      expect(schema.properties, key).toHaveProperty(key);
    }
    for (const def of ['condition', 'signal', 'urlRule', 'healthCheck', 'hook']) {
      expect(schema.$defs, def).toHaveProperty(def);
    }
  });

  it('declares the composer and last_response capabilities (M146/M148)', () => {
    const enumValues = (
      (schema.properties?.capabilities as { items?: { enum?: string[] } } | undefined)?.items
        ?.enum ?? []
    ) as string[];
    expect(enumValues).toContain('composer');
    expect(enumValues).toContain('last_response');
  });
});
