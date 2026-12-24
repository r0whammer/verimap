import { readFileSync } from 'node:fs';
import { defineConfig } from 'vitest/config';

/** `web.unit` from scripts/coverage-scope.json, relative to web/. */
function unitTestedModules(): string[] {
  const url = new URL('../scripts/coverage-scope.json', import.meta.url);
  const scope = JSON.parse(readFileSync(url, 'utf8')) as { web: { unit: string[] } };
  return scope.web.unit.map((path) => {
    if (!path.startsWith('web/')) throw new Error(`coverage scope: ${path} is outside web/`);
    return path.slice('web/'.length);
  });
}

export default defineConfig({
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
    coverage: {
      provider: 'v8',
      reporter: ['text', 'text-summary', 'lcovonly'],
      reportsDirectory: '../target/coverage/web',
      include: unitTestedModules(),
      thresholds: {
        lines: 100,
        branches: 100,
        functions: 100,
        statements: 100,
      },
    },
  },
});
