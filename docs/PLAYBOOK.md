# Dixie playbook

`docs/playbook.json` is the map an agent reads **instead of searching the code**. Each section
covers one capability you might be asked to change or debug, and names its files and symbols,
the flow from entry point to effect, guardrails, the tests to run, how to prove a change works,
common fixes and known hazards. It is for any agent (or person) working in this repo, and for
agents in dependent projects (Scout) who need to know what they rely on.

## Find your section

Pick the section whose capability matches the task, then read that section of the JSON, e.g.
`node -e 'const p=require("./docs/playbook.json");console.log(JSON.stringify(p.sections.find(s=>s.id==="render-pipeline"),null,1))'`.

The list below is generated from the JSON; `tests/playbook.test.ts` fails if it drifts. When
you add, rename or retitle a section, replace the block between the markers with the expected
value the failing test prints (one line per section: `` - `id`: title ``).

<!-- sections:start -->
- `cli-commands`: CLI argument parsing and command dispatch
- `render-pipeline`: Render pipeline (renderUrl)
- `html-parser-and-dom-nodes`: HTML parser, serializer and DOM node tree
- `selectors-and-queries`: CSS selector engine and testing-library style queries
- `script-execution-and-vm`: Script execution sandbox (vm context) and hardening
- `module-and-script-loading`: Page script loading: inline, external, ESM bundling
- `fetch-and-live-network`: MockFetch, LiveFetch and their precedence
- `har-and-network-capture`: HAR recording, export and network stubs
- `collectors-and-library-bundle`: Collectors and the dist/dixie-lib.mjs library bundle (Scout contract)
- `assertions-and-test-runner`: Assertions, snapshots, test runner, diff, bench and Vitest environment
- `auth-config-and-redaction`: Per-domain config, token acquisition and redaction
- `environment-and-timers`: Browser environment, globals, storage and timers
- `events-and-interaction`: Events and user interaction (click, type, select)
- `observers-and-css`: Observers (Mutation, Resize, Intersection) and inline CSS
<!-- sections:end -->

## Keep it true

- A change to any file listed in a section updates that section, or re-confirms it by bumping
  its `last_confirmed` (`commit`, `date`), **in the same PR**. If a section is wrong, fix it
  in the change that found it.
- Every non-test file under `src/` must be in a section's `files` or in `uncovered_files`.
- Run `npx vitest run tests/playbook.test.ts` before you push.

## Add a section

Add an object to `sections` with: `id` (kebab-case, unique), `title`, `summary`,
`files[{path, symbols[], role}]`, `flow[]` (ordered steps naming the function doing each),
`tables` (empty here: no database), `guardrails`, `tests{command, files}`,
`definition_of_done`, `production_verification` (an exact local command and the expected output
shape), `common_fixes`, `hazards`, `neighbours[{id, contract}]` and `last_confirmed`. Move any
file it now covers out of `uncovered_files`, update the list above, and run the test. Write
`UNVERIFIED` in the text for anything you could not confirm in the code.

## The Scout contract

Scout loads `<DIXIE_DIR>/dist/dixie-lib.mjs` (built by `npm run build:lib`, committed in `dist/`) and calls `parseHTML`, `collectStaticPage` and `collectRepeatedGroups`.
It also spawns the CLI (`dist/dixie.mjs`) with `render` or `links`, `--format json`, `--no-js`, `--timeout`.
Do not change those names, options or output shapes without a Scout change; see section `collectors-and-library-bundle`.

## Known limit

The test proves that names exist: files, symbols (as literal text), test files, neighbour ids,
coverage of `src/`, and this list. It does not prove the prose is right. A section can name
real functions and still describe their behaviour wrongly; reviewers check that.
