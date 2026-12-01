/**
 * Keeps docs/playbook.json honest against the code.
 *
 * Proves names exist (files, symbols, test files, neighbour ids, coverage of
 * src/), not that the prose is right. Dependency-free: node:fs + node:path.
 */
import { describe, it, expect } from 'vitest';
import * as fs from 'node:fs';
import * as path from 'node:path';

const ROOT = path.resolve(__dirname, '..');
const JSON_PATH = path.join(ROOT, 'docs', 'playbook.json');
const MD_PATH = path.join(ROOT, 'docs', 'PLAYBOOK.md');

const REQUIRED = [
  'id', 'title', 'summary', 'files', 'flow', 'guardrails', 'tests',
  'definition_of_done', 'production_verification', 'common_fixes',
  'hazards', 'neighbours', 'last_confirmed',
] as const;
const COMMIT_RE = /^[0-9a-f]{7,40}$/;
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
const MD_START = '<!-- sections:start -->';
const MD_END = '<!-- sections:end -->';

function loadPlaybook(): any {
  const raw = fs.readFileSync(JSON_PATH, 'utf-8');
  return JSON.parse(raw);
}

function exists(rel: string): boolean {
  return fs.existsSync(path.join(ROOT, rel));
}

function walk(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(path.join(ROOT, dir), { withFileTypes: true })) {
    const rel = `${dir}/${entry.name}`;
    if (entry.isDirectory()) walk(rel, out);
    else out.push(rel);
  }
  return out;
}

/** Minimal glob: `**` spans directories, `*` stays inside one segment. */
function globToRegExp(glob: string): RegExp {
  let re = '';
  for (let i = 0; i < glob.length; i++) {
    const c = glob[i];
    if (c === '*' && glob[i + 1] === '*') {
      re += '.*';
      i++;
      if (glob[i + 1] === '/') i++;
    } else if (c === '*') {
      re += '[^/]*';
    } else {
      re += c.replace(/[.+?^${}()|[\]\\]/g, '\\$&');
    }
  }
  return new RegExp(`^${re}$`);
}

/** The section list block PLAYBOOK.md must contain, derived from the JSON. */
export function renderSectionList(playbook: any): string {
  return playbook.sections
    .map((s: any) => `- \`${s.id}\`: ${s.title}`)
    .join('\n');
}

describe('docs/playbook.json', () => {
  it('is valid JSON with the required top-level fields', () => {
    const p = loadPlaybook();
    expect(p.project).toBe('dixie');
    expect(typeof p.purpose).toBe('string');
    expect(Array.isArray(p.sections)).toBe(true);
    expect(p.sections.length).toBeGreaterThan(0);
    expect(Array.isArray(p.uncovered_files)).toBe(true);
    expect(p.last_confirmed?.commit).toMatch(COMMIT_RE);
    expect(p.last_confirmed?.date).toMatch(DATE_RE);
  });

  it('every section has every required field and a valid last_confirmed', () => {
    const problems: string[] = [];
    for (const s of loadPlaybook().sections) {
      for (const f of REQUIRED) {
        if (s[f] === undefined || s[f] === null) problems.push(`${s.id ?? '?'}: missing ${f}`);
      }
      if (!Array.isArray(s.files) || s.files.length === 0) problems.push(`${s.id}: files empty`);
      if (!Array.isArray(s.flow) || s.flow.length === 0) problems.push(`${s.id}: flow empty`);
      if (!s.tests || typeof s.tests.command !== 'string' || !Array.isArray(s.tests.files)) {
        problems.push(`${s.id}: tests must be {command, files[]}`);
      }
      if (!COMMIT_RE.test(s.last_confirmed?.commit ?? '')) problems.push(`${s.id}: bad last_confirmed.commit`);
      if (!DATE_RE.test(s.last_confirmed?.date ?? '')) problems.push(`${s.id}: bad last_confirmed.date`);
    }
    expect(problems).toEqual([]);
  });

  it('section ids are unique', () => {
    const ids = loadPlaybook().sections.map((s: any) => s.id);
    const dupes = ids.filter((id: string, i: number) => ids.indexOf(id) !== i);
    expect(dupes).toEqual([]);
  });

  it('every listed file exists and every listed symbol appears literally in its file', () => {
    const problems: string[] = [];
    for (const s of loadPlaybook().sections) {
      for (const f of s.files ?? []) {
        if (!exists(f.path)) {
          problems.push(`${s.id}: missing file ${f.path}`);
          continue;
        }
        const text = fs.readFileSync(path.join(ROOT, f.path), 'utf-8');
        for (const sym of f.symbols ?? []) {
          if (!text.includes(sym)) problems.push(`${s.id}: symbol "${sym}" not in ${f.path}`);
        }
      }
    }
    expect(problems).toEqual([]);
  });

  it('every tests.files entry exists', () => {
    const problems: string[] = [];
    for (const s of loadPlaybook().sections) {
      for (const t of s.tests?.files ?? []) {
        if (!exists(t)) problems.push(`${s.id}: missing test file ${t}`);
      }
    }
    expect(problems).toEqual([]);
  });

  it('every neighbour id is a section', () => {
    const p = loadPlaybook();
    const ids = new Set(p.sections.map((s: any) => s.id));
    const problems: string[] = [];
    for (const s of p.sections) {
      for (const n of s.neighbours ?? []) {
        if (!ids.has(n.id)) problems.push(`${s.id}: unknown neighbour ${n.id}`);
        if (n.id === s.id) problems.push(`${s.id}: lists itself as a neighbour`);
      }
    }
    expect(problems).toEqual([]);
  });

  it('every non-test source file under src/ is in a section or uncovered_files', () => {
    const p = loadPlaybook();
    const covered = new Set<string>();
    for (const s of p.sections) for (const f of s.files ?? []) covered.add(f.path);
    const globs = (p.uncovered_files as string[]).map(globToRegExp);
    const orphans = walk('src')
      .filter((f) => f.endsWith('.ts'))
      .filter((f) => !/\.(test|vitest)\.ts$/.test(f))
      .filter((f) => !covered.has(f) && !globs.some((g) => g.test(f)));
    expect(orphans).toEqual([]);
  });
});

describe('docs/PLAYBOOK.md', () => {
  it('section list matches the JSON section ids and titles', () => {
    const md = fs.readFileSync(MD_PATH, 'utf-8');
    const start = md.indexOf(MD_START);
    const end = md.indexOf(MD_END);
    expect(start, `PLAYBOOK.md needs ${MD_START}`).toBeGreaterThanOrEqual(0);
    expect(end, `PLAYBOOK.md needs ${MD_END}`).toBeGreaterThan(start);
    const block = md.slice(start + MD_START.length, end).trim();
    // On failure, the expected value is the block to paste between the markers.
    expect(block).toBe(renderSectionList(loadPlaybook()));
  });
});
