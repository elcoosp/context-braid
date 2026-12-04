import { defineConfig } from 'vitest/config';

// Raycast unit tests cover the pure helper modules only (no @raycast/api),
// per docs/milestones/M0.md H-068 ("add vitest to Raycast").
export default defineConfig({
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts'],
  },
});
