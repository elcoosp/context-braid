/**
 * M6 drift tests (A1) — "Changing a Rust protocol type without regenerating
 * fails CI":
 *  1. the generated `PROTOCOL_SCHEMA_HASH` matches the on-disk
 *     `schema/protocol.v2.json` content (FNV-1a64, same function as xtask);
 *  2. every zod validator's shape matches the schemars projection 1:1 —
 *     property names identical, required sets identical (REQ-008: unknown
 *     fields tolerated, but known fields must not drift silently).
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { PROTOCOL_SCHEMA_HASH } from '../../src/generated/schema-version';
import { VALIDATORS } from '../../src/validators';


const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..', '..');
const SCHEMA_PATH = path.join(REPO_ROOT, 'schema', 'protocol.v2.json');

function fnv1a64(data: Uint8Array): string {
  // Matches xtask::fnv1a64 exactly (offset basis + prime).
  let hash = 0xcbf29ce484222325n;
  const prime = 0x100000001b3n;
  for (const byte of data) {
    hash ^= BigInt(byte);
    hash = (hash * prime) & 0xffffffffffffffffn;
  }
  return hash.toString(16).padStart(16, '0');
}

describe('schema drift (M6 A1)', () => {
  it('the generated hash matches the on-disk schema content', () => {
    const schemaBytes = readFileSync(SCHEMA_PATH);
    expect(PROTOCOL_SCHEMA_HASH).toBe(fnv1a64(schemaBytes));
  });

  it('every schema type has a registered validator', () => {
    const schema = JSON.parse(readFileSync(SCHEMA_PATH, 'utf8'));
    const schemaTypes = Object.keys(schema.types).sort();
    const validatorTypes = Object.keys(VALIDATORS).sort();
    expect(validatorTypes).toEqual(schemaTypes);
  });

  it('object shapes: same properties, same required sets', () => {
    const schema = JSON.parse(readFileSync(SCHEMA_PATH, 'utf8'));
    for (const [typeName, typeSchema] of Object.entries(
      schema.types as Record<
        string,
        {
          properties?: Record<string, unknown>;
          required?: string[];
          enum?: string[];
          // schemars also projects doc-commented unit enums as
          // `oneOf: [{ const, description }, …]` (ZipFetchDecline, M48).
          oneOf?: Array<{ const?: string }>;
        }
      >,
    )) {
      const validator = VALIDATORS[typeName as keyof typeof VALIDATORS];
      expect(validator, `${typeName} must have a validator`).toBeDefined();
      // Enum-shaped values must match exactly, in both projection styles:
      // a plain `enum` array (ClientRole, EnvelopeKind) and the oneOf/const
      // projection of a doc-commented unit enum (ZipFetchDecline, M48).
      const schemaEnumValues = Array.isArray(typeSchema.enum)
        ? typeSchema.enum
        : (typeSchema.oneOf ?? [])
            .map((variant) => variant.const)
            .filter((value): value is string => typeof value === 'string');
      if (schemaEnumValues.length > 0) {
        const options = (validator as unknown as { options: string[] }).options;
        expect([...options].sort(), `${typeName} enum values`).toEqual([...schemaEnumValues].sort());
        continue;
      }
      interface FieldLike {
        safeParse(value: unknown): { success: boolean };
      }
      const shape = (validator as unknown as { shape: Record<string, FieldLike> }).shape;
      const schemaProps = Object.keys(typeSchema.properties ?? {});
      expect(Object.keys(shape).sort(), `${typeName} properties`).toEqual(schemaProps.sort());
      const schemaRequired = new Set(typeSchema.required ?? []);
      // zod-version-proof optionality probe: a field is optional iff
      // `undefined` parses successfully.
      const zodRequired = new Set(
        Object.entries(shape)
          .filter(([, value]) => !value.safeParse(undefined).success)
          .map(([key]) => key),
      );
      expect(
        [...zodRequired].sort(),
        `${typeName} required fields (schema says: ${[...schemaRequired].sort().join(', ')})`,
      ).toEqual([...schemaRequired].sort());
    }
  });
});
