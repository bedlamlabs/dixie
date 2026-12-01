import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    globals: true,
    environment: 'node',
    include: ['src/**/*.vitest.ts', 'tests/playbook.test.ts'],
    testTimeout: 15000,
    reporters: ['verbose'],
  },
});
