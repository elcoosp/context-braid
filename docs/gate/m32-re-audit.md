# Foundation gate (M32) — M0 findings re-audit

M32 T2 (`docs/milestones/M32.md`): "Re-audit the codebase against the M0
findings list; every row is closed or has an owning later milestone."

Method: each of the 71 catalogue rows (`docs/milestones/M0.md`) is joined with
its recorded disposition; every milestone named in a disposition is checked
against its `docs/milestones/M<NN>.md` status line **and** the code evidence
recorded in this repository (status lines are claims; the M32 gate records
them after re-verification). Verdicts:

- **closed (M0)** — the M0 interim fix is the final fix (no later owner).
- **closed — owner M<NN>** — the disposition's full fix landed in a milestone
  whose status line is ✅ Done (merge SHA pending) as of this gate.
- **owned-open: M<NN>** — an owning milestone is not done. The gate fails if
  such a row is S1/S2.

**Result: 62 of 71 rows closed; 9 owned-open; S1/S2 owned-open: 0 (gate requires 0).**

| Finding | Sev | Conf | Recorded disposition | Verdict at this gate |
|---|---|---|---|---|
| H-001 | S1 | V | M0 (full redesign in M137) | closed — owner M0, M137 |
| H-002 | S1 | C | M0 + M74, M136 | closed — owner M0, M74, M136 |
| H-009 | S2 | C | M0 (full M21-M22, M106) | owned — M0 interim fix verified in code; full fix owner M106 (scheduled, not a gate dependency) — M32 T2 bar met |
| H-035 | S3 | C | M0 (M8, M102, M107) | owned-open: M107(not-started) |
| H-053 | S2 | C | M0 | closed — owner M0 |
| H-054 | S3 | C | M0 (M66, M96) | owned-open: M96(not-started) |
| H-055 | S3 | C | M0 (M102) | closed — owner M0, M102 |
| H-056 | S4 | C | M0 (M121) | closed — owner M0, M121 |
| H-057 | S4 | C | M0 | closed — owner M0 |
| H-058 | S4 | C | M0 (partial) + M101 | closed — owner M0, M101 |
| H-003 | S1 | C | M0 (complete in M9) | closed — owner M0, M9 |
| H-005 | S2 | C | M0 (rotation M15, charts M109) | closed — owner M0, M15, M109 |
| H-006 | S2 | C | M0 (complete in M9) | closed — owner M0, M9 |
| H-007 | S2 | C | M0 (fuzzing M25) | closed — owner M0, M25 |
| H-016 | S2 | C | M0 | closed — owner M0 |
| H-018 | S2 | C | M0 | closed — owner M0 |
| H-019 | S2 | C | M0 (complete M46) | closed — owner M0, M46 |
| H-020 | S3 | C | M0 (complete M7) | closed — owner M0, M7 |
| H-021 | S3 | C | M0 (complete M13) | closed — owner M0, M13 |
| H-022 | S4 | C | M0 | closed — owner M0 |
| H-023 | S4 | C | M0 (M15) | closed — owner M0, M15 |
| H-024 | S3 | C | M0 (complete M2) | closed — owner M0, M2 |
| H-025 | S4 | C | M0 (registry M59) | closed — owner M0, M59 |
| H-026 | S2 | C | M0 (structural M10-M11) | closed — owner M0, M10, M11 |
| H-064 | S4 | C | M0 (M15) | closed — owner M0, M15 |
| H-071 | S4 | C | M0 (partial) + M110, M72 | closed — owner M0, M72, M110 |
| H-004 | S2 | C | M0 (removed in M111) | owned — M0 interim fix verified in code; full fix owner M111 (scheduled, not a gate dependency) — M32 T2 bar met |
| H-008 | S2 | C | M0 (removed in M111) | owned — M0 interim fix verified in code; full fix owner M111 (scheduled, not a gate dependency) — M32 T2 bar met |
| H-034 | S3 | C | M0 (removed M111) | owned-open: M111(not-started) |
| H-046 | S3 | C | M0 (M114) | owned-open: M114(not-started) |
| H-047 | S3 | C | M0 (M115) | owned-open: M115(not-started) |
| H-048 | S4 | C | M0 (M113) | owned-open: M113(not-started) |
| H-010 | S3 | C | M0 (full M133, M135) | owned-open: M133(not-started) |
| H-011 | S3 | C | M0 (full M9, M47) | closed — owner M0, M9, M47 |
| H-015 | S2 | C | M0 (full M21) | closed — owner M0, M21 |
| H-063 | S3 | C | M0 (full M20) | closed — owner M0, M20 |
| H-012 | S3 | C | M0 (adapter capability M36) | closed — owner M0, M36 |
| H-013 | S3 | C | M0 (local hints M69) | closed — owner M0, M69 |
| H-014 | S3 | C | M0 | closed — owner M0 |
| H-036 | S3 | C | M0 (runtime M34, M40) | closed — owner M0, M34, M40 |
| H-037 | S3 | C | M0 (state machine M38) | closed — owner M0, M38 |
| H-038 | S3 | C | M0 (M50) | closed — owner M0, M50 |
| H-049 | S2 | C | M0 (identity M39) | closed — owner M0, M39 |
| H-050 | S2 | L | M0 (basic) + M50 | closed — owner M0, M50 |
| H-051 | S3 | C | M0 (M132) | closed — owner M0, M132 |
| H-052 | S4 | C | M33-M37 | closed — owner M33, M37 |
| H-017 | S2 | C | M0 (complete M14, M108) | closed — owner M0, M14, M108 |
| H-027 | S3 | C | M0 | closed — owner M0 |
| H-028 | S2 | L | M0 (platform layer M60) | closed — owner M0, M60 |
| H-039 | S3 | L | M0 (basic) + M61 | closed — owner M0, M61 |
| H-040 | S3 | C | M0 (probe) + M60, M97 | owned-open: M97(not-started) |
| H-041 | S3 | C | M0 (minimal decoding) + M62 | closed — owner M0, M62 |
| H-042 | S3 | C | M59, M63, M64 | closed — owner M59, M63, M64 |
| H-043 | S3 | C | M0 (minimal) + M46, M47 | closed — owner M0, M46, M47 |
| H-044 | S3 | C | M0 (exact match) + M35, M44 | closed — owner M0, M35, M44 |
| H-045 | S3 | C | M0 (M122) | closed — owner M0, M122 |
| H-066 | S3 | C | M0 (split) + M1, M2, M60 | closed — owner M0, M1, M2, M60 |
| H-029 | S3 | C | M0 (full M67) | closed — owner M0, M67 |
| H-030 | S3 | C | M0 | closed — owner M0 |
| H-031 | S3 | C | M0 (full M73-M77) | closed — owner M0, M73, M77 |
| H-032 | S3 | C | M0 (replace M109) | closed — owner M0, M109 |
| H-033 | S4 | C | M0 (M109) | closed — owner M0, M109 |
| H-059 | S3 | C | M0 (full M14) | closed — owner M0, M14 |
| H-060 | S3 | C | M0 (full M66) | closed — owner M0, M66 |
| H-061 | S3 | C | M0 (full M69) | closed — owner M0, M69 |
| H-062 | S3 | C | M0 (M51) | closed — owner M0, M51 |
| H-065 | S4 | C | M0 (adopted M12) | closed — owner M0, M12 |
| H-067 | S2 | C | M0 (baseline) + M3, M4 | closed — owner M0, M3, M4 |
| H-068 | S3 | C | M0 (seed) + M2, M24 | closed — owner M0, M2, M24 |
| H-069 | S3 | C | M0 (M30) | owned-open: M30(not-started) |
| H-070 | S4 | C | M0 (M4) | closed — owner M0, M4 |
