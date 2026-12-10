import { defineConfig } from 'vitest/config';

// Raycast unit tests cover the pure helper modules (no @raycast/api, M0
// H-068) plus, since M24 T2, the command modules whose @raycast/api surface
// is provided by the shared testkit mock (alias below), mirroring the Rust
// side's FakePlatform seam (M2).
export default defineConfig({
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts', 'src/**/*.test.tsx'],
  },
  resolve: {
    alias: {
      '@raycast/api': '@context-braid/testkit/raycast-api',
    },
  },
});

