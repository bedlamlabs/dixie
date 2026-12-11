/**
 * 5edd README Command Table Validation
 *
 * The README command table is the public contract for the `dixie` CLI.
 * Since the 1.0 rollout the canonical binary is native, with a subset
 * of historical commands routed to the JS implementation by the
 * bin/dixie.cjs shim. This test keeps the table honest against both
 * implementations:
 *   - "Native" rows must be in the native command list mirrored from
 *     src/main.rs parse_args (keep in sync when adding commands).
 *   - "JS-routed" rows must have a TS command module with execute().
 */
import { describe, it, expect } from 'vitest';
import * as path from 'path';
import * as fsModule from 'fs';

function readFixture(filePath: string): string {
  return fsModule.readFileSync(filePath, 'utf-8'); // fixture
}

// Mirror of the implemented commands in src/main.rs (parse_args list
// minus the not-yet-implemented set) and bin/dixie.cjs NATIVE_COMMANDS.
const NATIVE_COMMANDS = new Set([
  'render', 'links', 'text', 'query', 'screenshot', 'semantic',
  'snapshot', 'structure', 'forms', 'a11y', 'api', 'har', 'diff',
  'bench', 'meta', 'click', 'type', 'select', 'scroll', 'keypress',
  'run', 'smoke', 'init', 'redact', 'css-audit',
]);

function parseReadmeTable(readme: string): Map<string, string> {
  const tableLines = readme.split('\n').filter(line =>
    line.startsWith('|') && !line.includes('---')
  );
  // Skip header row
  const dataLines = tableLines.slice(1);
  const commands = new Map<string, string>();
  for (const line of dataLines) {
    const cells = line.split('|').map(c => c.trim()).filter(Boolean);
    if (cells.length >= 3) {
      const cmdName = cells[0].replace(/`/g, '').toLowerCase();
      const status = cells[2]; // Third column is Implementation
      commands.set(cmdName, status);
    }
  }
  return commands;
}

describe('5edd: README command table — consistency', () => {
  it('every command marked Native in README is implemented by the native binary', () => {
    const readmePath = path.resolve(__dirname, '../README.md');
    const readmeCommands = parseReadmeTable(readFixture(readmePath));

    const nativeCommands = [...readmeCommands.entries()]
      .filter(([, status]) => status === 'Native')
      .map(([cmd]) => cmd);

    expect(nativeCommands.length).toBeGreaterThan(0);

    for (const cmd of nativeCommands) {
      expect(NATIVE_COMMANDS.has(cmd), `README marks "${cmd}" as Native but it is not in the native command list (src/main.rs)`).toBe(true);
    }
  });

  it('every command marked JS-routed in README has a TS execute() export', async () => {
    const readmePath = path.resolve(__dirname, '../README.md');
    const readmeCommands = parseReadmeTable(readFixture(readmePath));

    const jsCommands = [...readmeCommands.entries()]
      .filter(([, status]) => status === 'JS-routed')
      .map(([cmd]) => cmd);

    for (const cmd of jsCommands) {
      const mod = await import(`./cli/commands/${cmd}`);
      expect(typeof mod.execute, `README marks "${cmd}" as JS-routed but the TS module has no execute() export`).toBe('function');
    }
  });
});
