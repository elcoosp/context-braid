# ADR 0012 — Firefox MV3 target with MV2 as the audited fallback

- **Status:** Accepted (M49, `docs/milestones/M49.md`)
- **Decides:** how ContextBraid ships on Firefox after Mozilla's MV2
  deprecation path, and what "parity" means between `chrome-mv3`,
  `firefox-mv2` and `firefox-mv3`.
- **Shared with M50:** the persistence strategy this ADR relies on is the
  M50 write-behind layer (`src/core/worker_resilience.ts`); the storage
  areas it uses are compatible across all three targets (see below).

## Context

Before M49 the extension shipped two targets: `chrome-mv3` (service
worker) and `firefox-mv2` (persistent background page, README-documented).
The MV2 page survives differently from an MV3 event page: it is never
suspended, so alarms, `storage.session` and native-messaging port
lifetime behave differently. Mozilla's MV3 for gecko (event pages,
`browser.*` promise-native) is the long-term platform; MV2 has a
deprecation window but is still accepted on AMO today.

The codebase was already MV3-safe in every way that matters: the worker
talks only through the polyfilled `browser.*` namespace, every storage
access is optional-chained (`storage.session` falls back gracefully),
and the M50 write-behind layer takes the storage *area* as an injected
`{ set }` seam. What was missing was a third build target with the right
manifest contract and the right runtime switches.

## Decision

1. **Three targets, one contract builder.** `src/core/
   manifest_targets.ts` is the single source of truth for the
   per-target manifest (permission keys, gecko identity, Chromium key),
   pinned by unit tests and rendered into `docs/firefox-parity.md` by
   `scripts/firefox-parity.mts` from the built manifests. `wxt.config.ts`
   is a thin shim over it. An unsupported `(browser, manifestVersion)`
   combination throws at build time instead of drifting (INV-15).
2. **`firefox-mv3` is an event-page target** (`wxt build -b firefox
   --mv3`): wxt emits `background.scripts` (not a service worker), which
   is gecko MV3's event-page shape. The worker code needs no
   service-worker/page branch — suspension tolerance is already provided
   by the M50 restore-on-startup path (`storage.session`-backed
   `tabCache`/`turnTracker`).
3. **Permission keys follow the manifest version, not the browser.**
   MV2 keeps `optional_permissions` (the only key that accepts host
   patterns on MV2); both MV3 targets use `optional_host_permissions`.
   The M45 consent UX already requests hosts at runtime, so a fresh
   install grants nothing on any target (INV-09). On gecko MV3 the
   `host_permissions` list is opt-in by platform semantics; the
   runtime-registered content scripts make wxt emit the same 16-pattern
   required list chromium gets, which is correct: without the grant the
   scripts are not injected.
4. **Content-script registration switches on `MANIFEST_VERSION`**
   (`src/core/content_registration.ts`): MV3 → runtime registration,
   MV2 → manifest declaration. The previous browser-name switch
   conflated "firefox" with "MV2".
5. **MV2 stays packaged and linted as the fallback** (M49 T1: "keep MV2
   only as a fallback until Mozilla's support window ends"). The release
   train packages both; the AMO data-collection declaration warning
   (Firefox for Android accepts `data_collection_permissions` from 142,
   M47 pinned desktop `strict_min_version: 140.0`) is documented in the
   parity table instead of narrowing the support window.
6. **Firefox e2e runs the built content script on real Firefox**
   (Playwright cannot load extensions into Firefox): the
   `firefox-engine` project drives `.output/firefox-mv3/content-scripts/
   content.js` headless against the mock SPA with a minimal `browser`
   shim, asserting the sensing path (classification, conversation
   baseline, exactly-once download decision). The worker half is
   engine-agnostic JavaScript covered by the browser-fake unit suite;
   native-messaging e2e stays the chromium leg plus manual `web-ext run`
   at AMO-submission time.

## Consequences

- Release/CI gained a third build+zip+lint target; `check:sync` still
  pins the version in `wxt.config.ts`, which forwards it to the builder.
- A new target is a new row in `docs/firefox-parity.md` — generated, so
  parity drift is visible in review, not discoverable at submission time.
- Safari (M48) will need its own row and a `safari` branch in the
  builder; the throw-on-unknown contract makes that explicit.
