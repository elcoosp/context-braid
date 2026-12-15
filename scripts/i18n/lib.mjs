/**
 * M121 — the localization pipeline library (`docs/milestones/M121.md`).
 *
 * Pure functions shared by the CI checker (`check.mjs`), the scaffold
 * generator (`scaffold.mjs`) and the test suite (`check.test.mjs`): flat
 * YAML parsing (the rust-i18n catalogs), WebExtension `messages.json`,
 * Lingui `.po` catalogs, per-format placeholder extraction, the
 * pseudo-locale pass and the key/placeholder parity diffs the CI gate
 * blocks on.
 *
 * A1: "Adding a string requires one edit; CI fails if any supported
 * locale is incomplete or has placeholder mismatches."
 */

/** The placeholder grammars per catalog surface. */
export const PLACEHOLDER_FORMATS = {
  /** rust-i18n YAML interpolation: `%{name}`. */
  yaml: /%\{([a-zA-Z0-9_]+)\}/g,
  /** WebExtension `messages.json`: `$NAME$` (case-sensitive name). */
  webext: /\$([a-zA-Z0-9_]+)\$/g,
  /** Lingui/ICU-ish templates: `{name}`. */
  lingui: /\{([a-zA-Z0-9_]+)\}/g,
};

/** The canonical locale list (AGENTS.md §5 — 7 locales). */
export const CANONICAL_LOCALES = ["de", "en", "es", "fr", "ja", "ko", "zh-CN"].sort();

/**
 * Parses a flat rust-i18n YAML catalog (`key: "value"` lines) into a Map.
 * Lines without a quoted value keep their raw text (unquoted scalars are
 * legal); `_version` and comments are skipped.
 */
export function parseFlatYaml(text) {
  const entries = new Map();
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (trimmed === "" || trimmed.startsWith("#")) {
      continue;
    }
    const match = trimmed.match(/^([a-zA-Z0-9_.-]+):\s*(.*)$/);
    if (!match || match[1] === "_version") {
      continue;
    }
    let value = match[2] ?? "";
    const quoted = value.match(/^"(.*)"$/);
    if (quoted) {
      value = quoted[1];
    }
    entries.set(match[1], value);
  }
  return entries;
}

/**
 * Parses a Lingui `.po` catalog into a Map of `msgid → msgstr` (only the
 * plain, non-plural, non-fuzzy entries — the shape the Raycast catalogs
 * ship).
 */
export function parsePo(text) {
  const entries = new Map();
  let msgid = null;
  let fuzzy = false;
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (line.startsWith("#")) {
      if (line.startsWith("#,")) {
        fuzzy = line.includes("fuzzy");
      }
      continue;
    }
    if (line.startsWith("msgid ")) {
      msgid = unquotePo(line.slice("msgid ".length));
    } else if (line.startsWith("msgstr ")) {
      const value = unquotePo(line.slice("msgstr ".length));
      if (msgid !== null && !fuzzy) {
        entries.set(msgid, value);
      }
      msgid = null;
      fuzzy = false;
    }
  }
  return entries;
}

function unquotePo(text) {
  const match = text.trim().match(/^"(.*)"$/);
  return match ? match[1].replaceAll('\\"', '"') : "";
}

/**
 * Extracts the sorted placeholder names of one string under one format.
 */
export function placeholders(text, format) {
  const names = [];
  for (const match of text.matchAll(format)) {
    names.push(match[1]);
  }
  return names.sort();
}

/**
 * The pseudo-locale transform (T2): accents every letter run and wraps
 * the result in a visible marker, while preserving every placeholder
 * verbatim. A pseudo-locale pass proves the catalog tolerates the
 * transforms real translations perform (and that the placeholder grammar
 * survives them) — the classic catch for half-rendered formats.
 */
export function pseudoLocale(text, format) {
  const protectedParts = [];
  const masked = text.replace(format, (whole) => {
    protectedParts.push(whole);
    return `\u0000${protectedParts.length - 1}\u0000`;
  });
  const accented = masked
    .replace(/[a-z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 0x100))
    .replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 0x100));
  const restored = accented.replaceAll(
    /\u0000(\d+)\u0000/g,
    (_, index) => protectedParts[Number(index)] ?? "",
  );
  return `[¡${restored}¡]`;
}

/**
 * The key-parity diff: which of `base`'s keys are missing from `other`,
 * and which of `other`'s keys are extras.
 */
export function diffKeySets(base, other) {
  const missing = [...base.keys()].filter((key) => !other.has(key)).sort();
  const extra = [...other.keys()].filter((key) => !base.has(key)).sort();
  return { missing, extra };
}

/**
 * The placeholder-parity check (A1): the keys whose translations disagree
 * with the English placeholders. Returns the offending key list (empty =
 * pass).
 */
export function checkPlaceholderParity(baseLocale, base, otherLocale, other, format) {
  const offending = [];
  for (const [key, value] of base) {
    const translated = other.get(key);
    if (translated === undefined || translated === "") {
      continue; // missing translations are the key-parity check's job
    }
    const expected = placeholders(value, format);
    const got = placeholders(translated, format);
    if (expected.length !== got.length || !expected.every((name, i) => got[i] === name)) {
      offending.push(key);
    }
  }
  return offending.sort();
}

/**
 * The scaffold generator (T1): one English edit ⇒ an entry in every other
 * locale. Existing translations stay untouched; missing keys scaffold as
 * empty values, which the CI missing-translation check blocks on until a
 * translator fills them.
 */
export function scaffoldLocaleEntries(en, current) {
  const scaffolded = new Map(current);
  for (const [key, value] of en) {
    if (!scaffolded.has(key)) {
      scaffolded.set(key, value === "" ? "" : "");
    }
  }
  return scaffolded;
}
