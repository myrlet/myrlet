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

// Only shell examples carry invocations; JSON, YAML, and directory trees do not.
function shellBlocks(markdown) {
  const blocks = [];
  let current = null;
  for (const line of markdown.replace(/\r\n/g, '\n').split('\n')) {
    const fence = line.match(/^```([\w-]*)\s*$/);
    if (fence) {
      if (current) {
        blocks.push(current);
        current = null;
      } else {
        current = { language: fence[1], lines: [] };
      }
      continue;
    }
    if (current) current.lines.push(line);
  }
  if (current) blocks.push(current);
  return blocks.filter((block) =>
    ['bash', 'sh', 'shell', 'zsh', 'console'].includes(block.language)
  );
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
  return /[|;]\s*$/.test(normalized);
}

export function myrletCommandWord(line) {
  const trimmed = line.trim();
  if (!trimmed || trimmed.startsWith('#')) return null;
  const tokens = trimmed.split(/\s+/);
  const invocation = tokens.findIndex(
    (token, index) =>
      isMyrletExecutable(token) && inCommandPosition(tokens.slice(0, index).join(' '))
  );
  if (invocation === -1) return null;

  let index = invocation + 1;
  while (index < tokens.length && tokens[index].startsWith('-')) index += 1;
  const word = stripQuotes(tokens[index] ?? '');
  if (!word || /^(\.\.\.|…|<.*>)$/.test(word)) return null;
  return word;
}

export function commandErrors(markdown, allowed) {
  const errors = [];
  for (const block of shellBlocks(markdown)) {
    for (const line of block.lines) {
      const command = stripQuotes(line.trim());
      if (!command.startsWith('#') && /(?:^|[\s/])worker\s+pair(?:\s|$)/.test(command)) {
        errors.push(`pairing belongs to myrlet, not the Worker daemon: ${line.trim()}`);
      }
      const word = myrletCommandWord(line);
      if (!word) continue;
      if (word === 'tasks') {
        errors.push(`nested \`tasks\` command "${line.trim()}" uses the removed grammar`);
      } else if (!allowed.has(word)) {
        errors.push(`unknown command "${word}" in "${line.trim()}"`);
      }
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
    ...(await markdownFiles(path.join(repoRoot, 'docs/guides'))),
    ...(await markdownFiles(path.join(repoRoot, 'skills/myrlet'))),
  ]) {
    const markdown = await readFile(file, 'utf8');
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
    'sudo env MYRLET_HOME=/var/lib/myrlet myrlet list devices --local',
    '"$REPO/target/release/myrlet" --json list tasks',
    'code="$("$REPO/target/release/myrlet" --json enroll | jq -er .enrollmentCode)"',
    'myrlet --json revoke --all --local',
    '```',
  ].join('\n');
  assert.deepEqual(commandErrors(markdown, allowed), []);
});
