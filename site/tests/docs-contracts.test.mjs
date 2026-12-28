/** Static cross-checks for the Docs job. No compilation, network or operator home needed. */
import assert from 'node:assert/strict';
import { readFile, readdir, stat } from 'node:fs/promises';
import test from 'node:test';

const root = new URL('../../', import.meta.url);
const read = file => readFile(new URL(file, root), 'utf8');
const protocol = file => read(`crates/protocol/src/${file}.rs`);
const architecture = name => read(`docs/architecture/${name}.md`);
const api = await architecture('hub-api');
const worker = await architecture('worker-protocol');
const reference = await read('skills/myrlet/references/cli.md');
const cells = row => row.replace(/^\||\|$/g, '').split(/(?<!\\)\|/).map(s => s.trim());
const rows = text => text.split('\n').filter(l => l.startsWith('|')).map(cells);
const codeTokens = text => [...text.matchAll(/`([^`\n]+)`/g)].map(m => m[1]);
const camel = name => name.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());

// Limit extraction to a named declaration; fail loudly if it stops being recognizable.
function declaration(source, name) {
  const match = source.match(new RegExp(`(?:enum|struct)\\s+${name}\\s*\\{([\\s\\S]*?)^\\}`, 'm'));
  assert.ok(match, `cannot find ${name}`);
  return match[1];
}

function fields(source, name) {
  const keys = [...declaration(source, name).matchAll(/^\s*(?:pub\s+)?(\w+)\s*:/gm)];
  assert.ok(keys.length, `no fields parsed for ${name}`);
  return keys.map(m => camel(m[1]));
}

function same(actual, expected, label) {
  assert.ok(expected.length, `no source entries for ${label}`);
  assert.deepEqual([...actual].sort(), [...expected].sort(), label);
}

test('credential domains retain distinct defaults and representative read/write boundaries', async () => {
  const auth = await architecture('authorization');
  for (const [file, name, tiers, initial] of [
    ['admin', 'ApiCredentialTier', ['admin', 'owner', 'readonly'], 'admin'],
    ['trust', 'PermissionTier', ['worker', 'owner'], 'worker'],
  ]) {
    const body = declaration(await protocol(file), name);
    same([...body.matchAll(/^\s*(\w+),/gm)].map(m => m[1].toLowerCase()), tiers, name);
    assert.equal(body.match(/#\[default\]\s+(\w+)/)?.[1].toLowerCase(), initial, name);
    const tierRow = rows(auth).find(([tier]) => tier === '`' + initial + '`');
    assert.ok(tierRow, `missing ${initial} in the permission table`);
    const defaults = initial === 'admin' ? tierRow[1] : auth.split('\n').find(l => l.includes('newly paired'));
    assert.ok(defaults?.includes('default') && defaults.includes(initial), `missing ${name} default`);
  }
  const product = await read('docs/contributing/product.md');
  assert.doesNotMatch(product, /(?:three|3)[ -](?:fixed )?permission tiers|drafts? support manual and time-based release/i);
  const rules = [
    [reference, 'myrlet show policy', /^Admin$/],
    [reference, 'myrlet watch ', /task visibility/i],
    [reference, 'myrlet show schedule:', /global reader/i],
    [reference, 'myrlet create message', /claiming worker/i],
    [reference, 'myrlet update doc:', /global writer/i],
    [api, 'GET /v1/events', /global reader/i],
    [api, 'GET /v1/settings/security-trust', /admin only/i],
    [api, 'PUT /v1/documents/', /global writer/i],
  ];
  for (const [text, prefix, role] of rules) {
    const row = rows(text).find(([key]) => key.startsWith('`' + prefix));
    assert.ok(row && role.test(row[1]), `${prefix}: expected ${role}`);
  }
});

// Match complete method/path pairs. Placeholder spelling and query examples are not path segments.
function route(method, uri) {
  const path = uri.split(/[?[]/)[0].replace(/:(\w+)|\{\w+\}/g, '{}');
  return `${method.toUpperCase()} ${path}`;
}

test('explicit HTTP routes, including stateless MCP DELETE, have exact documentation', async () => {
  const source = await read('apps/hub/src/http/routes.rs');
  const registered = [];
  for (const [, uri, handlers] of source.matchAll(/"(\/[^"\s]+)"\s*=>\s*([^,]+)/g)) {
    const methods = [...handlers.matchAll(/\b(get|post|put|patch|delete)\s*\(/g)];
    assert.ok(methods.length, uri);
    for (const [_, method] of methods) registered.push(route(method, uri));
  }
  const documented = new Set();
  for (const line of api.split('\n')) {
    // Do not mistake the explicit negative examples for registered endpoints.
    if (/\bno `(?:GET|POST) \//i.test(line)) continue;
    for (const [, method, uri] of line.matchAll(/`(GET|POST|PUT|PATCH|DELETE) (\/[^`\s]+)`/g)) {
      documented.add(route(method, uri));
    }
  }
  same([...documented], registered, 'HTTP routes');
  assert.notEqual(route('get', '/v1/tasks'), route('get', '/v1/tasks/:id'));
  assert.notEqual(route('put', '/mcp'), route('post', '/mcp'));
});

test('WSS frames, ordered lifecycle transitions and high-signal notifications stay distinct', async () => {
  const ws = declaration(await protocol('ws'), 'WorkerWireKind');
  const frames = [...ws.matchAll(/rename\s*=\s*"([^"]+)"/g)].map(m => m[1]);
  same(rows(worker).flatMap(([kind]) => codeTokens(kind)).filter(k => k.includes('.')), frames, 'WSS matrix');
  const life = declaration(await protocol('lifecycle'), 'LifecycleEvent');
  const events = [...life.matchAll(/^\s*([A-Z]\w*)\s*[,\{]/gm)].map(m => m[1].toLowerCase());
  const section = api.split(/^### Worker lifecycle reporting\s*$/m)[1]?.split(/^### /m)[0];
  assert.ok(section, 'missing lifecycle section');
  const documented = [...section.matchAll(/^ +[-*] `([a-z]+)(?: \{[^`]+\})?`/gm)].map(m => m[1]);
  same(documented, events, 'lifecycle events');
  const catalog = await protocol('events/catalog');
  const notifications = [...catalog.matchAll(/Self::\w+\s*=>\s*"([\w]+\.[\w]+)"/g)].map(m => m[1]);
  same(rows(await architecture('mcp-events')).flatMap(([name]) => codeTokens(name)), notifications, 'notification names');
});

test('HTTP receipts document their actual fields and distinguish empty DELETE responses', async () => {
  for (const [file, name] of [
    ['lifecycle', 'LifecycleReceipt'], ['progress', 'ProgressReceipt'], ['round', 'RoundResultReceipt'],
    ['result', 'ResultReceipt'], ['activity', 'ActivityUploadReceipt'], ['deliverable', 'LinkRegistrationReceipt'],
  ]) {
    const shape = api.match(new RegExp('`' + name + ' \\{([^}]+)\\}`'));
    assert.ok(shape, name);
    same(shape[1].split(',').map(s => s.trim()), fields(await protocol(file), name), name);
  }
  assert.match(api, /DELETE[^\n]*`204 No Content`/);
  assert.ok(worker.includes('Myrlet-Connection-Id') && worker.includes('direct-HTTP'));
  assert.ok(worker.includes('localReceipt') && worker.includes('hubConfirmed'));
  const auth = await architecture('authorization');
  assert.doesNotMatch(auth, /token required on every Worker HTTP write|changes arrive only by reconnect/i);
  assert.ok(auth.includes('worker.heartbeat') && auth.includes('worker.hello'));
  for (const locale of ['', 'zh/']) {
    const management = await read(`docs/guides/${locale}hub-worker-management.md`);
    const grants = management.split('\n').filter(l => l.includes('`read`') && l.includes('`collaborate`'));
    assert.ok(grants.some(line => /archive|归档/i.test(line)), `${locale}Space read includes archives`);
  }
});

test('MCP tool mode increments, Worker-only classification and batch limits match both transports', async () => {
  const source = await protocol('mcp');
  const defs = [...source.matchAll(/\(\s*\w+,\s*"(myrlet_\w+)",\s*(\w+),\s*(true|false),?\s*\)/g)];
  const catalog = JSON.parse(source.match(/const TOOLS_JSON: &str = r#"([\s\S]*?)"#;/)[1]);
  same(defs.map(m => m[1]), catalog.map(t => t.name), 'MCP definitions');
  const tools = s => codeTokens(s).filter(t => t.startsWith('myrlet_'));
  const byMode = (mode, workerOnly) => defs.filter(m => m[2] === mode && m[3] === String(workerOnly)).map(m => m[1]);
  for (const [mode, wire] of [['ReadOnly', 'read_only'], ['LightActions', 'light_actions'], ['Full', 'full']]) {
    const line = api.split('\n').find(l => l.trim().startsWith(`- \`${wire}\``));
    assert.ok(line, wire);
    same(tools(line), byMode(mode, false), `coordinator ${wire}`);
    if (mode === 'ReadOnly') {
      assert.deepEqual(byMode(mode, true), [], 'Worker tools must not be read-only');
      continue;
    }
    const workerTools = api.split(`Worker \`${wire}\``)[1]?.split(/[.;\n]/)[0];
    assert.ok(workerTools, wire);
    same(tools(workerTools), byMode(mode, true), `Worker ${wire}`);
  }
  const progress = catalog.find(t => t.name === 'myrlet_report_progress').inputSchema;
  assert.ok(progress.required.includes('progress') && progress.properties.progress.type === 'array');
  const progressRule = api.split(/\n(?=- )/).find(part => part.includes('`myrlet_report_progress`') && part.includes('`progress`'));
  assert.ok(progressRule && /requir\w*[^.]*`progress`[^.]*array/i.test(progressRule), 'inline progress array');
  const rpc = await architecture('mcp-events');
  const handlers = await read('apps/hub/src/mcp/events/mod.rs');
  const methods = [...handlers.matchAll(/"(events\/\w+)"\s*=>/g)].map(m => m[1]);
  const documentedMethods = [...rpc.matchAll(/`(events\/\w+)`/g)].map(m => m[1]);
  same([...new Set(documentedMethods)], methods, 'event methods');
  for (const method of methods) {
    assert.ok(rpc.includes('`' + method + '`') && api.includes('`' + method + '`'), method);
  }
  const wireTypes = await protocol('events/wire');
  const entries = rpc.split(/\n(?=- )/);
  for (const [method, types] of [
    ['events/list', ['EventListResponse']],
    ['events/subscribe', ['EventSubscribeParams', 'EventSubscriptionDelivery', 'EventSubscribeResponse']],
    ['events/unsubscribe', ['EventUnsubscribeParams', 'EventUnsubscribeDelivery']],
  ]) {
    const entry = entries.find(text => text.startsWith('- **`' + method + '`'));
    assert.ok(entry, `missing ${method} entry`);
    const tokens = new Set(codeTokens(entry).flatMap(token => token.match(/\w+/g) || []));
    for (const name of types) {
      for (const key of fields(wireTypes, name)) assert.ok(tokens.has(key), `${method}: ${name}.${key}`);
    }
  }
  const recovery = api.split(/\n\n/).find(p => p.includes('`-32000`'));
  assert.ok(recovery && /not executed/i.test(recovery) && /read\b[^.]*retr/i.test(recovery),
    'distinguish skipped requests and read back before retrying');
  const limits = await protocol('mcp_frames');
  for (const [key, unit] of [['MCP_MAX_BATCH_ITEMS', 'batch'], ['MCP_MAX_RESPONSE_BYTES', 'MiB']]) {
    const value = limits.match(new RegExp(`${key}:\\s*usize\\s*=\\s*([\\d_ *]+);`))[1];
    const amount = value.replaceAll('_', '').split('*').reduce((a, b) => a * Number(b), 1);
    assert.ok(recovery.includes(`${unit === 'MiB' ? amount / 2 ** 20 : amount} ${unit}`), key);
  }
  assert.ok(api.includes('-32000') && api.includes('-32600'));
});

// These are the simple block-style configuration examples in the guides, not
// a second YAML parser. The real deserializer remains the authority for values.
function workerExampleErrors(body, keys, executorKeys, kinds, maxSlots) {
  const errors = [];
  const top = [...body.matchAll(/^([\w-]+):/gm)].map(m => m[1]);
  for (const key of top) if (!keys.includes(key)) errors.push(key);
  if (!/^hub:[ \t]+https?:\/\/\S+/m.test(body)) errors.push('hub');
  const slots = body.match(/^slots:[ \t]*(\S+)/m)?.[1] ?? '0';
  if (!/^\d+$/.test(slots) || Number(slots) > maxSlots) errors.push('slots');
  const executors = body.split(/^executors:/m)[1]?.split(/^\w+:/m)[0] ?? '';
  const entries = [...executors.matchAll(/^ +(?:- +)?([\w-]+):[ \t]*(.*)$/gm)];
  for (const [, key, value] of entries) {
    if (!executorKeys.includes(key)) errors.push(key);
    if (key === 'kind' && !kinds.includes(value.split(/\s/)[0])) errors.push(value);
  }
  if (Number(slots) > 0 && !entries.some(([, key]) => key === 'kind')) errors.push('executors');
  return errors;
}

test('operator examples use the shipped YAML fields, executor kinds and configuration bounds', async () => {
  const storage = await architecture('storage');
  const hub = await read('apps/hub/src/config.rs');
  const config = await read('crates/worker/src/config.rs');
  const hubKeys = fields(hub, 'FileConfig');
  const keys = fields(config, 'WorkerConfig');
  const executorKeys = fields(config, 'ExecutorConfig');
  const kinds = [...declaration(await protocol('inventory'), 'ExecutorKind').matchAll(/^\s*(\w+),/gm)]
    .map(m => m[1].toLowerCase());
  const maxSlots = Number((await protocol('id')).match(/MAX_SLOTS:\s*u16\s*=\s*(\d+)/)[1]);
  const bind = hub.match(/const BIND_ADDR: &str = "([^"]+)"/)[1];
  assert.ok(storage.includes(`\`${bind}\``) && storage.includes(`0..=${maxSlots}`));
  for (const key of [...hubKeys, ...keys]) assert.ok(storage.includes(`\`${key}\``), `storage: ${key}`);
  const restricted = [...config.split('fn validate_reload_from')[1].split('Ok(())')[0]
    .matchAll(/"(\w+)",\s*self\./g)].map(m => m[1]);
  same(restricted, ['hub', 'hubCaFile', 'shutdownTimeoutMs'], 'restart-only settings');
  const check = body => workerExampleErrors(body, keys, executorKeys, kinds, maxSlots);
  assert.deepEqual(check('hub: https://example.invalid\nslots: 0'), []);
  assert.deepEqual(check('executors:\n  - kind: unknown\n    typo: true'), ['hub', 'unknown', 'typo']);
  const site = JSON.parse(await read('site/docs-config.json'));
  for (const section of site.sections) {
    for (const file of section.order) {
      const name = `${section.dir}/${file}`;
      const text = await read(name);
      if (file === 'operations.md') {
        for (const key of restricted) assert.ok(text.includes(`\`${key}\``), `${name}: ${key}`);
      }
      for (const [, block] of text.matchAll(/^(?:```ya?ml|.*<<'YAML')\n([\s\S]*?)^(?:```|YAML)$/gm)) {
        if (/^(?:hub|slots|executors):/m.test(block)) assert.deepEqual(check(block), [], name);
        else if (/^(?:webhooks|mcp|bindAddr):/m.test(block)) {
          for (const [, key] of block.matchAll(/^([\w-]+):/gm)) assert.ok(hubKeys.includes(key), `${name}: ${key}`);
        }
      }
    }
  }
});

test('reference tables preserve escaped pipes and column counts', async () => {
  assert.equal(cells('| `a\\|b` | c |').length, 2);
  assert.equal(cells('| `a|b` | c |').length, 3);
  for (const file of ['skills/myrlet/references/cli.md', 'docs/architecture/hub-api.md']) {
    let width;
    for (const [index, line] of (await read(file)).split('\n').entries()) {
      if (!line.startsWith('|')) { width = undefined; continue; }
      width ??= cells(line).length;
      assert.equal(cells(line).length, width, `${file}:${index + 1}: escape literal pipes`);
    }
  }
});

test('contributor test paths and commands resolve to real suites and CI steps', async () => {
  const map = await read('docs/contributing/web-tests.md');
  const verification = await read('docs/contributing/verification.md');
  const { scripts } = JSON.parse(await read('apps/web/package.json'));
  const files = codeTokens(map).filter(name => /\.(?:test|spec)\.tsx?$/.test(name));
  assert.ok(files.length);
  const tests = await readdir(new URL('apps/web/src', root), { recursive: true });
  for (const file of files) {
    const matches = tests.filter(f => file.startsWith('src/') ? `src/${f}` === file : `/${f}`.endsWith(`/${file}`));
    assert.equal(matches.length, 1, `missing or ambiguous Web test: ${file}`);
  }
  for (const text of [verification, map]) {
    const names = [...text.matchAll(/npm --prefix apps\/web run ([\w:-]+)/g)].map(m => m[1]);
    assert.ok(names.includes('test:geometry'));
    for (const name of names) assert.ok(Object.hasOwn(scripts, name), name);
  }
  const geometry = scripts['test:geometry'].match(/\bnode\s+([\w./-]+)/)[1];
  assert.ok((await stat(new URL(`apps/web/${geometry}`, root))).isFile());
  for (const file of ['docs/contributing/verification.md', '.github/workflows/ci.yml', '.github/workflows/pages.yml']) {
    const text = await read(file);
    const build = text.indexOf('node site/build-docs.mjs');
    assert.ok(build >= 0 && text.indexOf('node --test site/tests/*.test.mjs') > build, file);
  }
  const ci = await read('.github/workflows/ci.yml');
  for (const [, command] of ci.matchAll(/^\s*(?:run: )?(cargo (?:test -p |nextest run |test --doc )[^\n]+)/gm)) {
    assert.ok(verification.includes(command.trim()), `verification.md lacks ${command}`);
  }
  assert.ok((await read('assets/brand/README.md')).includes('verification.md#documentation-checks'));
});

// serde rename_all = "camelCase" lowercases only the first character of a PascalCase variant.
function wireVariant(name) {
  return name[0].toLowerCase() + name.slice(1);
}

function enumWireNames(source, name) {
  const start = source.search(new RegExp(`pub enum ${name}\\s*\\{`));
  assert.ok(start >= 0, name);
  assert.match(source.slice(Math.max(0, start - 500), start), /rename_all\s*=\s*"camelCase"/, name);
  let pendingRename;
  const names = [];
  for (const line of declaration(source, name).split('\n')) {
    const rename = line.match(/#\[serde\(\s*rename\s*=\s*"([^"]+)"\s*\)\]/);
    if (rename) {
      pendingRename = rename[1];
      continue;
    }
    const variant = line.match(/^\s*([A-Z]\w*)\s*\(/);
    if (!variant) continue;
    names.push(pendingRename ?? wireVariant(variant[1]));
    pendingRename = undefined;
  }
  return names;
}

function architectureLink(markdown, label) {
  const match = markdown.match(new RegExp(`\\[${label}\\]\\(([^)]+)\\)`));
  assert.ok(match, label);
  return new URL(match[1], new URL('docs/architecture/doc.md', root));
}

test('ActivityData variants and the PendingTaskUpdate link stay on their defining files', async () => {
  const item = await read('crates/protocol/src/activity/item.rs');
  const variants = enumWireNames(item, 'ActivityData');
  assert.equal(variants.length, 10);
  const sentence = api.match(/The \[Rust enum\]\(([^)]+)\) defines ([^.]+)\./);
  assert.ok(sentence, 'ActivityData variant sentence');
  const linkedEnum = new URL(sentence[1], new URL('docs/architecture/hub-api.md', root));
  assert.equal(linkedEnum.href, new URL('crates/protocol/src/activity/item.rs', root).href);
  same([...sentence[2].matchAll(/`([^`]+)`/g)].map(m => m[1]), variants, 'ActivityData serde variants');
  const update = architectureLink(await architecture('task-model'), '`PendingTaskUpdate`');
  assert.equal(update.href, new URL('crates/protocol/src/api/update.rs', root).href);
  assert.match(await readFile(update, 'utf8'), /pub struct PendingTaskUpdate\s*\{/);
});
