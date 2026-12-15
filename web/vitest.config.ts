import { resolve } from 'node:path';
import { defineConfig } from 'vitest/config';

// Tests run in jsdom: the api client touches window/sessionStorage/fetch, and
// the geo helpers are pure. The `@` alias mirrors vite.config.ts.
export default defineConfig({
  resolve: {
    alias: {
      '@': resolve(import.meta.dirname, 'src'),
    },
  },
  test: {
    environment: 'jsdom',
    // One jsdom per worker instead of per file: the per-file setup dominated
    // the runtime (45s of a 47s run).
    pool: 'vmThreads',
    include: ['test/**/*.test.ts'],
    restoreMocks: true,
  },
});