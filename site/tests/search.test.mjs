import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

const script = await readFile(new URL('../search.js', import.meta.url), 'utf8');
const page = (slug, title, text = '') => ({ slug, title, text, headings: [], section: 'Guides' });

// Exercise the shipped event handlers, including key presses before debounce expiry.
function search(pages) {
  const element = () => ({
    addEventListener(name, listener) { this[name] = listener; },
    setAttribute(name, value) { this[name] = value; },
    removeAttribute(name) { delete this[name]; },
    querySelector() { return null; },
    focus() {}, scrollIntoView() {},
  });
  const dialog = element(), input = element(), open = element(), results = element(), status = element();
  dialog.showModal = () => { dialog.open = true; };
  dialog.querySelector = element;
  const nodes = { dialog, input, open, results, status };
  const document = { ...element(), getElementById: id => nodes[id.slice(7)] };
  let navigated;
  results.replaceChildren = () => { results.innerHTML = ''; };
  results.querySelectorAll = () => [...results.innerHTML.matchAll(/role="option"/g)].map(element);
  results.querySelector = selector => ({ click() { navigated = selector; } });
  const timers = new Set();
  let requests = 0;
  runInNewContext(script, {
    document, navigator: {}, URL, window: { location: { href: 'https://example.org/docs/zh/' } },
    fetch: async url => {
      requests++;
      assert.equal(url.pathname, '/docs/zh/search-index.json');
      return { ok: true, json: async () => ({ pages }) };
    },
    setTimeout(fn) { timers.add(fn); return fn; }, clearTimeout(fn) { timers.delete(fn); },
  });
  const onClose = dialog.close;
  dialog.close = () => { dialog.open = false; onClose(); };
  return {
    ...nodes, timers, requests: () => requests, navigated: () => navigated,
    type(value, isComposing = false) { input.value = value; input.input({ isComposing }); },
    key(key, isComposing = false) { input.keydown({ key, isComposing, preventDefault() {} }); },
    flush() { for (const fn of timers) fn(); },
  };
}

test('lazy locale index ranks literal titles, mixed Han queries and all terms', async () => {
  const ui = search([
    page('security', 'Security Operations', 'Worker 管理'), page('operations', 'Operations'),
    page('workers', 'Hub 与 Worker 管理'), page('tasks', 'Task 工作流'),
  ]);
  assert.equal(ui.requests(), 0);
  await ui.open.click();
  ui.type('OPERATIONS');
  ui.flush();
  assert.match(ui.results.innerHTML, /href="\.\/operations"[\s\S]*href="\.\/security"/);
  ui.type('Worker管理');
  ui.flush();
  assert.match(ui.results.innerHTML, /href="\.\/workers"[\s\S]*href="\.\/security"/);
  ui.type('Task工作流');
  ui.flush();
  assert.match(ui.results.innerHTML, /href="\.\/tasks"/);
  ui.type('Task missing');
  ui.flush();
  assert.equal(ui.results.hidden, true);
  assert.equal(ui.requests(), 1);
});

test('heading matches link to the localized section; title and prose matches open the guide', async () => {
  const ui = search([{
    ...page('operations', '运维', '在 Metrics 中查看容量'),
    headings: [{ text: 'Metrics 工作台', id: 'metrics-工作台' }, { text: '运维工具', id: 'tools' }],
  }]);
  await ui.open.click();
  ui.type('metrics');
  ui.flush();
  assert.ok(ui.results.innerHTML.includes(`href="./operations#${encodeURIComponent('metrics-工作台')}"`));
  assert.match(ui.results.innerHTML, /<mark>Metrics<\/mark> 工作台/);
  for (const query of ['运维', '容量']) {
    ui.type(query);
    ui.flush();
    assert.match(ui.results.innerHTML, /href="\.\/operations"/);
  }
});

test('literal markup, regexp syntax and oversized input stay inert; invalid slugs retry on open', async () => {
  const pages = [page('bad" onclick="x', 'Broken')];
  const ui = search(pages);
  await ui.open.click();
  assert.match(ui.status.textContent, /unavailable/);
  ui.dialog.close();
  pages[0] = page('safe', '<img> & [x]+', 'a'.repeat(256));
  await ui.open.click();
  assert.equal(ui.requests(), 2);
  ui.type('<img> [x]+');
  ui.flush();
  assert.match(ui.results.innerHTML, /<mark>&lt;img&gt;<\/mark> &amp; <mark>\[x\]\+<\/mark>/);
  ui.type('a'.repeat(100000));
  ui.flush();
  assert.match(ui.results.innerHTML, /href="\.\/safe"/);
});

test('debounced input, IME, wraparound and immediate Enter never open stale hits', async () => {
  const ui = search([page('one', 'One'), page('two', 'Two')]);
  await ui.open.click();
  ui.type('on');
  ui.type('o');
  assert.equal(ui.timers.size, 1);
  ui.key('ArrowUp');
  assert.equal(ui.input['aria-activedescendant'], 'search-result-1');
  ui.key('ArrowDown');
  assert.equal(ui.input['aria-activedescendant'], 'search-result-0');
  ui.type('one', true);
  ui.key('Enter', true);
  assert.equal(ui.navigated(), undefined);
  ui.type('none');
  ui.key('Enter');
  assert.equal(ui.navigated(), undefined);
  assert.equal(ui.input['aria-activedescendant'], undefined);
  ui.type('two');
  ui.key('Enter');
  assert.match(ui.navigated(), /data-index="0"/);
  assert.equal(ui.dialog.open, false);
  assert.equal(ui.timers.size, 0);
  assert.equal(ui.input['aria-expanded'], 'false');
});
