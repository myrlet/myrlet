import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const repoRoot = fileURLToPath(new URL('../..', import.meta.url));
const referenceSource = await readFile(
  path.join(repoRoot, 'skills/myrlet/references/cli.md'),
  'utf8'
);

// The CLI reference tables are the single documented source of command words;
// the CLI's own tests prove they match the commands in `myrlet --help`.
export function referenceCommandWords(source) {
  const words = new Set();
  for (const line of source.split('\n')) {
    const row = line.match(/^\| `myrlet ([a-z][a-z-]*)/);
    if (row) words.add(row[1]);
  }
  assert.ok(words.size > 0, 'skills/myrlet/references/cli.md must contain command rows');
  return words;
}

// Preserve source order: an inline cleanup can sit between two shell fences.
function examples(markdown) {
  const blocks = [];
  const pattern = /^ *```([\w-]*) *\n([\s\S]*?)^ *``` *$|`(myrlet [^`\n]+)`/gm;
  for (const [, language, body, inline] of markdown.replace(/\r\n/g, '\n').matchAll(pattern)) {
    if (inline) blocks.push({ inline: true, lines: [inline] });
    else if (['bash', 'sh', 'shell', 'zsh', 'console'].includes(language)) {
      blocks.push({ inline: false, lines: body.replace(/\\\n\s*/g, ' ').split('\n') });
    }
  }
  return blocks;
}

function stripQuotes(token) {
  return token.replace(/["'`]/g, '');
}

// A binary invocation is `myrlet`, a path ending in `/myrlet`, or a command
// substitution such as `code="$("$REPO/target/release/myrlet" ...)"`. An
// environment assignment that happens to end in `/myrlet` is not an invocation.
function isMyrletExecutable(token) {
  const raw = stripQuotes(token);
  if (raw === 'myrlet') return true;
  if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(raw) && !raw.includes('$(')) return false;
  return /(^|\/)myrlet$/.test(raw);
}

// A `/var/lib/myrlet` data path also ends in `myrlet`, so the token must sit in
// command position: start of line, after a known launcher, or after `$(`/`|`.
function inCommandPosition(prefix) {
  const normalized = prefix.trim();
  if (normalized === '') return true;
  if (/^(?:sudo|env|command|exec)(?:\s+\S+)*$/.test(normalized)) return true;
  if (/^docker\s+exec(?:\s+\S+)*$/.test(normalized)) return true;
  if (/\$\(\s*$/.test(normalized)) return true;
  return /(?:[|;]|&&)\s*$/.test(normalized);
}

// Compare command paths and option names, not example values. The Rust help
// contract tests the reference; do not execute shell input from Markdown here.
function commandPath([verb, target]) {
  if (!target || target.startsWith('-') || target.startsWith('[')) return verb;
  if (['list', 'chat', 'owner', 'webhook', 'check', 'import', 'mcp'].includes(verb)) {
    return `${verb} ${target}`;
  }
  if (['create', 'show', 'update', 'delete', 'revoke', 'rotate', 'approve', 'answer'].includes(verb)) {
    if (target.includes(':')) return `${verb} ${target.split(':')[0]}:`;
    if (/^[a-z][a-z-]*$/.test(target)) return `${verb} ${target}`;
  }
  return verb;
}

const options = (text) => text.match(/--[a-z][a-z-]*/g) || [];
const forms = new Map();
for (const [, syntax] of referenceSource.matchAll(/^\| `myrlet ([^`]+)`/gm)) {
  const key = commandPath(syntax.split(/\s+/));
  if (!forms.has(key)) forms.set(key, new Set());
  for (const flag of options(syntax)) forms.get(key).add(flag);
}

const exampleLines = markdown => examples(markdown).flatMap(block => block.lines);

export function commandErrors(markdown, allowed) {
  const errors = [];
  for (const line of exampleLines(markdown)) {
    const input = line.trim().replace(/(?:^|\s)#.*$/, '');
    if (!input) continue;
    if (/(?:^|[\s/])worker\s+pair(?:\s|$)/.test(stripQuotes(input))) {
      errors.push(`pairing belongs to myrlet, not the Worker daemon: ${input}`);
    }
    if (/^(?:[^\s=]*\/)?myrlet-worker(?:\s|$)/.test(input)) errors.push(`unknown daemon: ${input}`);
    const tokens = input.split(/\s+/);
    const index = tokens.findIndex((token, i) =>
      isMyrletExecutable(token) && inCommandPosition(tokens.slice(0, i).join(' ')));
    if (index < 0) continue;
    const tail = tokens.slice(index + 1).join(' ').split(/\s+[|;&]/)[0];
    const args = tail.match(/'[^']*'|"[^"]*"|\S+/g)?.map(stripQuotes).filter(t => t !== '--json') || [];
    const [verb] = args;
    if (!verb || /^(?:--version|-V|-h|--help|…|<.*>|\.\.\.)$/.test(verb)) continue;
    const key = commandPath(args);
    if (verb === 'tasks') errors.push(`nested \`tasks\` command: ${input}`);
    else if (!allowed.has(verb) || !forms.has(key)) errors.push(`unknown command "${key}": ${input}`);
    else for (const token of args) {
      const flag = token.match(/^\[?(--[a-z][a-z-]*)/)?.[1];
      if (flag && flag !== '--help' && !forms.get(key).has(flag)) errors.push(`${key}: unknown ${flag}`);
    }
  }
  return errors;
}

test('the command allowlist is parsed from the CLI reference', () => {
  const commands = referenceCommandWords(referenceSource);
  for (const command of [
    'list',
    'show',
    'submit',
    'append',
    'check',
    'pair',
    'context',
    'done',
    'revoke',
    'version',
  ]) {
    assert.ok(commands.has(command), `the CLI reference is missing ${command}`);
  }
  assert.ok(commands.size >= 33, `the CLI reference lists only ${commands.size} commands`);
  assert.equal(commands.has('tasks'), false, 'tasks is not a command word');
});

test('the CLI reference documents version flags, the version command, and JSON output', () => {
  const commands = referenceCommandWords(referenceSource);
  assert.ok(commands.has('version'), 'the CLI reference is missing version');
  assert.match(referenceSource, /\| `myrlet version \[--json\]` \|/);
  assert.match(referenceSource, /`myrlet --version`/);
  assert.match(referenceSource, /`myrlet -V`/);
  assert.match(referenceSource, /embedded git revision/i);
  assert.match(referenceSource, /built outside git|no revision was embedded/i);

  const markdown = [
    '```bash',
    'myrlet --version',
    'myrlet -V',
    'myrlet version',
    'myrlet version --json',
    '```',
  ].join('\n');
  assert.deepEqual(commandErrors(markdown, commands), []);
});

async function markdownFiles(dir) {
  const files = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name === 'target') continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) files.push(...(await markdownFiles(full)));
    else if (entry.name.endsWith('.md')) files.push(full);
  }
  return files.sort();
}

test('the CLI reference grammar documents the hyphenated list kinds without hyphenated commands', () => {
  assert.match(
    referenceSource,
    /`list` takes a plural kind:[^\n]*`webhook-deliveries`/,
    'the list kind enumeration must include webhook-deliveries'
  );
  assert.match(
    referenceSource,
    /`list` takes a plural kind:[^\n]*`event-subscriptions`/,
    'the list kind enumeration must include event-subscriptions'
  );
  assert.match(
    referenceSource,
    /no hyphenated command names/,
    'the grammar must distinguish literal hyphenated kinds and locators from command names'
  );
});

test('every myrlet example in the guides and Skill uses one flat command word', async () => {
  const allowed = referenceCommandWords(referenceSource);
  const errors = [];
  for (const file of [
    path.join(repoRoot, 'README.md'),
    ...(await markdownFiles(path.join(repoRoot, 'docs/guides'))),
    ...(await markdownFiles(path.join(repoRoot, 'skills/myrlet'))),
  ]) {
    const markdown = await readFile(file, 'utf8');
    assert.ok(!markdown.includes('`myrlet-worker`'), `${file}: use the worker executable`);
    for (const error of commandErrors(markdown, allowed)) {
      errors.push(`${path.relative(repoRoot, file)}: ${error}`);
    }
  }
  assert.deepEqual(errors, []);
});

test('the scanner rejects removed command forms', () => {
  const allowed = new Set(['submit', 'append', 'list']);
  const markdown = [
    '```bash',
    'myrlet --json tasks submit --title x',
    'myrlet --json tasks append <task-id>',
    '"$REPO/target/release/worker" pair --hub-url "$MYRLET_HUB_URL"',
    '```',
  ].join('\n');
  const errors = commandErrors(markdown, allowed);
  assert.equal(errors.length, 3);
  assert.match(errors[0], /nested `tasks` command/);
  assert.match(errors[1], /nested `tasks` command/);
  assert.match(errors[2], /pairing belongs to myrlet/);
});

test('the scanner accepts flat commands, paths, sudo, and command substitution', () => {
  const allowed = referenceCommandWords(referenceSource);
  const markdown = [
    '```bash',
    '# comment with `myrlet tasks submit` never counts',
    'myrlet --json submit --title x',
    'sudo env MYRLET_HOME=/var/lib/myrlet myrlet list credentials --local',
    '"$REPO/target/release/myrlet" --json list tasks',
    'code="$("$REPO/target/release/myrlet" --json enroll | jq -er .enrollmentCode)"',
    'myrlet --json revoke --all --local',
    '```',
  ].join('\n');
  assert.deepEqual(commandErrors(markdown, allowed), []);
});

test('command paths distinguish resource kinds, locators and continuation options', () => {
  const scan = text => commandErrors(text, referenceCommandWords(referenceSource));
  for (const bad of ['list devices --local', 'show schedules:ID', 'chat send', 'list tasks --local']) {
    assert.ok(scan('`myrlet ' + bad + '`').length, bad);
  }
  assert.equal(scan('```sh\nmyrlet show schedule:ID \\\n  --grants\n```').length, 1);
  assert.deepEqual(scan('`myrlet --json show schedule:<id>` and `myrlet show space:<id> --grants`'), []);
  assert.deepEqual(scan('```sh\nworker_data=/var/lib/myrlet-worker\ndocker run --name myrlet-worker image\n```'), []);
});

const guide = (locale, name) => readFile(path.join(repoRoot, 'docs/guides', locale, `${name}.md`), 'utf8');

test('both locales retain operational flags, defaults and cursor distinctions', async () => {
  const checkpoints = {
    'getting-started': ['--hub-url', 'XDG_CONFIG_HOME', 'MYRLET_HOME', 'myrlet-shim'],
    deployment: ['--hub-url', 'XDG_CONFIG_HOME', 'MYRLET_WORKER_EXECUTION_BOUNDARY'],
    'hub-worker-management': ['--tier owner', '--tier readonly', '--label', 'enroll --auto-approve',
      'update policy --auto-approve', 'SIGHUP', 'shutdownTimeoutMs', 'hubCaFile'],
    tasks: ['--until inbox', 'nextCursor', 'inboxCursor', 'eventSeq', 'epochId', 'readonly'],
    'agent-integration': ['--epoch', '--after-event', 'claimReleasedAtMs', 'controlAvailable', 'shim'],
    'backup-and-recovery': ['mcp-events.key', 'restore --local', 'formatVersion', '--clear-headers', '--header-stdin'],
    security: ['readonly', 'MYRLET_CREDENTIAL_MODE=worker'],
  };
  for (const locale of ['', 'zh']) {
    for (const [name, terms] of Object.entries(checkpoints)) {
      const text = (await guide(locale, name)).replace(/\s+/g, ' ');
      for (const term of terms) assert.ok(text.includes(term), `${locale}/${name}: missing ${term}`);
    }
  }
});

// Distinguish the public pair receipt from the nested binding on disk. Never read a real home.
function validWorkerIdProjection(line) {
  const query = line.match(/\bjq\s+(?:-\w+\s+)*['"]?(\.[\w.]+)/)?.[1];
  if (!query) return false;
  if (line.includes('worker/credentials.json')) return query === '.credentials.workerId';
  return /--json\s+pair\b/.test(line) && query === '.workerId';
}

test('bootstrap extracts the ID from the right source and checks it before approval', async () => {
  assert.ok(validWorkerIdProjection("jq -er '.credentials.workerId' worker/credentials.json"));
  assert.ok(!validWorkerIdProjection("jq -er '.workerId' worker/credentials.json"));
  for (const locale of ['', 'zh']) {
    const deployment = await guide(locale, 'deployment');
    const ca = deployment.indexOf('MYRLET_HUB_CA_FILE');
    assert.ok(ca >= 0 && ca < deployment.indexOf('myrlet login --hub-url'), `${locale}: set CA before login`);
    const lines = exampleLines(await guide(locale, 'getting-started'));
    const extract = lines.findIndex(l => l.includes('worker_id='));
    assert.ok(extract >= 0 && validWorkerIdProjection(lines[extract]), `check ${locale} pair receipt`);
    assert.ok(lines.slice(extract + 1).some(l => /-n .*\$worker_id.*approve .*\$worker_id/.test(l)));
  }
});

function webhookSteps(markdown) {
  const states = new Map();
  for (const line of exampleLines(markdown)) {
    const match = line.match(/\b(create|show|update|delete) webhook:([\w.-]+)|\bwebhook test ([\w.-]+)/);
    if (!match) continue;
    const id = match[2] ?? match[3];
    if (!states.has(id)) states.set(id, []);
    states.get(id).push(match[1] ?? 'test');
  }
  return states;
}

function validOrder(steps) {
  return steps[0] === 'create' && steps.includes('test') &&
    (!steps.includes('delete') || steps.indexOf('delete') === steps.length - 1);
}

test('webhook walkthrough tests a live example; recovery never ends by revoking new access', async () => {
  const earlyDelete = [
    '```sh', 'myrlet create webhook:demo', '```',
    '`myrlet delete webhook:demo`',
    '```sh', 'myrlet webhook test demo', '```',
  ].join('\n');
  assert.ok(!validOrder(webhookSteps(earlyDelete).get('demo')));
  assert.ok(!validOrder(['show', 'create', 'test']));
  assert.ok(validOrder(['create', 'test', 'delete']));
  for (const locale of ['', 'zh']) {
    const ops = await guide(locale, 'operations');
    const flows = [...webhookSteps(ops)].filter(([, steps]) => steps.includes('create'));
    assert.ok(flows.length);
    for (const [id, steps] of flows) assert.ok(validOrder(steps), `${locale}/${id}: ${steps}`);
    for (const text of [ops, await guide(locale, 'security'), await guide(locale, 'deployment')]) {
      for (const { inline, lines } of examples(text)) {
        if (inline) continue;
        const commands = lines.filter(line => !line.trimStart().startsWith('#')).join('\n');
        if (/\brevoke\b[^\n]*--all\b/.test(commands)) {
          assert.ok(!/\b(create|rotate)\b/.test(commands), 'isolate emergency revocation from provisioning');
        }
      }
    }
  }
});
