import { defineConfig } from 'vitest/config';

// Raycast unit tests cover the pure helper modules (no @raycast/api, M0
// H-068) plus, since M24 T2, the command modules whose @raycast/api surface
// is provided by the shared testkit mock (alias below), mirroring the Rust
// side's FakePlatform seam (M2).
export default defineConfig({
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts', 'src/**/*.test.tsx'],
    coverage: {
      // M24 T4 (`docs/milestones/M24.md`): v8 provider (the vitest-native
      // successor of c8, same V8 coverage infrastructure), lcov for the CI
      // ratchet (`tools/coverage_ratchet.py --label raycast`). The measured
      // surface is A1's "Raycast logic": everything under src/ except the
      // root-level command mounts (`src/*.tsx`), which are the Raycast
      // runtime's entry glue — their behaviour is exercised through the
      // extracted src/lib + src/view-model modules per M24 T2.
      provider: 'v8',
      reporter: ['lcov', 'text'],
      include: ['src/**'],
      exclude: ['src/**/*.test.*', 'src/locales/**', 'src/*.tsx'],
      reportsDirectory: 'coverage',
    },
  },
  resolve: {
    alias: {
      '@raycast/api': '@context-braid/testkit/raycast-api',
    },
  },
});

