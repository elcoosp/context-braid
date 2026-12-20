import { defineConfig } from 'vitest/config';

// M24 T4 (`docs/milestones/M24.md`): the extension core's unit suite is also
// the coverage producer — v8 provider (the vitest-native successor of c8,
// same V8 coverage infrastructure), lcov for the CI ratchet
// (`tools/coverage_ratchet.py --label extension`) plus the text summary.
export default defineConfig({
  test: {
    environment: 'node',
    include: ['tests/unit/**/*.test.ts'],
    passWithNoTests: true,
    coverage: {
      provider: 'v8',
      reporter: ['lcov', 'text'],
      include: ['src/**'],
      exclude: ['src/**/*.test.*', 'src/generated/**'],
      reportsDirectory: 'coverage',
    },
  },
});
