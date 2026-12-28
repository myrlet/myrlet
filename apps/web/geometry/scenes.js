// Executed inside ego-browser nodejs; options is supplied by run.mjs.
const { theme, group, url, space, zoom = 1 } = options;
// Page-scale emulation is pinch zoom: it does not exercise layout breakpoints.
// Model desktop zoom via its CSS viewport and DPR, without changing user settings.
const width = Math.round(options.width / zoom);
const height = Math.round((options.width === 390 ? 844 : 900) / zoom);
const task = options.create ? await createTaskSpace(space) : await useTaskSpace(space);
const page = task.page('p1');
const compact = width < 840;
const phone = width <= 640;
const result = { total: 0, passed: 0, checks: 0, errors: [] };
const media = reduce => page.cdp('Emulation.setEmulatedMedia', { features: [
  { name: 'prefers-color-scheme', value: theme },
  { name: 'prefers-reduced-motion', value: reduce ? 'reduce' : 'no-preference' },
] });
await page.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: zoom, mobile: false });
await page.cdp('Page.bringToFront');
await media(false);
const frames = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))));
async function settle() {
  await frames();
  await page.evaluate(async () => {
    await document.fonts.ready;
    // A lazy reader can replace a transitioning child. Re-query the live
    // animations rather than retaining a detached Animation.finished promise.
    const until = performance.now() + 900;
    while (document.getAnimations().some(a => a.playState === 'running' && a.effect.getComputedTiming().endTime < 800)) {
      if (performance.now() > until) throw new Error('short transition did not settle');
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  });
  await frames();
}
const wait = (fn, arg) => page.waitForFunction(fn, arg, { timeout: 4000 });
async function visible(selector, present) {
  try {
    await wait(([sel, expected]) => !!document.querySelector(sel) === expected, [selector, present]);
  } catch (error) {
    throw new Error(`${selector} expected ${present ? 'present' : 'absent'}: ${error.message}`);
  }
}
const ready = s => visible(s, true);
const gone = s => visible(s, false);
const button = name => `button[aria-label="${name}"]`;
const key = async name => { await page.keyboard.press(name); await frames(); };
async function act(action, selector) {
  await page.snapshot();
  await page[action](selector, { timeout: 4000 });
  await frames();
}
const click = s => act('click', s);
const btn = name => click(button(name));
const text = name => click(`text="${name}"`);
const card = id => compact ? `[data-task-id="${id}"] .atlas-compact-select` : `.atlas-node[data-task-id="${id}"]`;
const stage = compact ? '.atlas-compact-list' : '.atlas-stage';
const close = button('Close workbench');
const selected = '.activity-wf-row[aria-selected=true]';
const drawer = '.workspace-drawer';
async function load(sample = 'desk') {
  await page.goto(`${url}?space=general&sample=${sample}&view=${sample === 'workers' ? 'workers' : 'topology'}`);
  if (await page.title() !== 'Myrlet geometry fixture') throw new Error('Unexpected preview, stopping');
  const metrics = await page.evaluate(() => [innerWidth, innerHeight, devicePixelRatio]);
  if (metrics[0] !== width || metrics[1] !== height || Math.abs(metrics[2] - zoom) > .001) {
    throw new Error(`Expected ${width}x${height} at DPR ${zoom}; got ${metrics}`);
  }
  await page.snapshot();
  const surfaces = { cold: '.session-restoring', empty: '.atlas-empty', trace: '.span-directory', workers: '.fleet-fold' };
  await ready(surfaces[sample] ?? (compact ? '.atlas-compact-row' : '.atlas-node'));
  await settle();
}

// A failed prerequisite blocks the remainder of that flow, not the other flows.
// Count blocked steps as failures, never silently shrink the denominator.
async function flow(name, names, run) {
  if (group && group !== name) return;
  const pending = names.split(' ');
  result.total += pending.length;
  async function check(scene, spec, expect, detail) {
    if (scene !== pending[0]) throw new Error(`unexpected scene ${scene}`);
    await settle();
    const audit = await page.evaluate(args => window.audit(args), { width, theme, ...spec });
    if (expect) {
      audit.checks++;
      if (!await page.evaluate(expect)) audit.errors.push(detail);
    }
    result.checks += audit.checks;
    if (audit.errors.length) result.errors.push(`${name}/${scene}: ${audit.errors.slice(0, 6).join('; ')}`);
    else result.passed++;
    pending.shift();
  }
  try {
    await run(check);
    if (pending.length) throw new Error('missing check');
  } catch (error) {
    if (/user.control|take.over|ownership|Unexpected preview|closed|disconnected/i.test(error.message)) throw error;
    const faults = await page.evaluate(() => [...new Set(window.faults)].slice(0, 3));
    result.errors.push(`${name}/${pending.shift() ?? 'cleanup'}: ${error.message.slice(0, 260)} ${faults.join('; ')}; blocked: ${pending.join(', ') || 'none'}`);
    if (!pending.length && result.passed === result.total) result.passed--;
  }
}

await flow('home', 'topology active indicators history', async check => {
  await load();
  const filter = button('Filter Tasks');
  await check('topology', { typography: '.dock-badge', panel: stage, hit: [filter, '.space-picker-trigger', button('Inbox')], cards: 6,
    text: compact ? '.atlas-compact-title' : '.triage-title, .triage-head .task-card-status[data-status=running]' });
  const point = await page.evaluate(selector => {
    const box = document.querySelector(selector).getBoundingClientRect();
    return [box.left + box.width / 2, box.top + box.height / 2];
  }, filter);
  await page.mouse.move(...point, { label: 'Center of the filter trigger' });
  await page.mouse.down({ label: 'Inspect pressed filter' });
  try {
    await check('active', { panel: '.workspace-bar', hit: filter }, () => document.querySelector('[aria-label="Filter Tasks"]').matches(':active'), 'filter not pressed');
  } finally { await page.mouse.up({ label: 'Release filter' }); }
  await ready('.workspace-filter-popover');
  await key('Escape');
  await gone('.workspace-filter-popover');
  await click('.space-picker-trigger');
  await ready('.space-picker-option');
  await key('ArrowDown');
  await check('indicators', { panel: '.space-picker-menu', hit: '.space-picker-option',
    focus: '.space-picker-option:focus-visible', text: '.space-picker-option [data-kind]', icons: '.space-picker-option [data-kind] svg' },
    () => ['pending', 'running', 'alert'].every((kind, i) => document.querySelector(`.space-picker-option [data-kind=${kind}]`)?.textContent === ['1', '3', '1'][i]), 'Space picker: expected 1 pending, 3 running, 1 alert');
  await key('Escape');
  await gone('.space-picker-menu');
  await wait(() => document.activeElement.matches('.space-picker-trigger'));
  await click('.history-ledger-toggle');
  await ready('.history-preview-toggle');
  await click('.history-preview-toggle');
  await ready('.history-preview');
  await check('history', { panel: '.history-preview', hit: '.history-preview-toggle', motion: '.history-preview' },
    () => document.querySelector('.history-preview').innerText.includes('Platform checks passed'), '.history-preview missing result');
});

await flow('lanes', 'worker staging timeline cursor hover fleet', async check => {
  await load();
  await key('2');
  await ready('.worker-section');
  const inspect = button('Inspect Worker compute-01');
  await check('worker', { panel: '.slot-timeline', hit: [inspect, '.worker-staging-toggle'], text: '.slot-title' });
  await click('.worker-staging-toggle');
  await ready('.staging-row');
  await check('staging', { panel: '.staging-row', hit: '.worker-staging-toggle' });
  await click('.worker-staging-toggle');
  await text('Timeline');
  await ready('.timeline-scrub input');
  const wave = { panel: '.timeline-wave', hit: '.timeline-scrub input', text: '.timeline-readout strong' };
  await check('timeline', { ...wave, typography: '.timeline-anchor, .timeline-readout, .timeline-axis time:first-child' });
  await act('focus', wave.hit);
  await key('Home');
  await key('PageUp');
  await ready('.timeline-crosshair > span');
  await check('cursor', { ...wave, axis: true, focus: wave.hit }, () => document.querySelector('.timeline-scrub input').value === '100', 'range expected 100');
  await act('hover', '.timeline-track >> nth=0');
  await check('hover', { ...wave, axis: true }, () => document.querySelector('.timeline-scrub input').value !== '100', 'range failed to follow pointer');
  await click(inspect);
  await ready('.bench');
  await check('fleet', { panel: '.bench', hit: close }, () => document.querySelector('.bench').innerText.includes('compute-01'), 'worker detail missing');
});

async function openDrawer(name, item) {
  if (phone) {
    await btn('Settings and theme');
    await ready('.settings-popover');
    await text(item);
  } else await btn(name);
  await ready(drawer);
  await settle();
}
await flow('settings', 'roles tags prompt draft', async check => {
  await load();
  await btn('Settings and theme');
  await ready('.settings-popover');
  await text('Roles');
  await ready('.property-list');
  await check('roles', { panel: '.settings-detail', hit: button('Close Roles') },
    () => document.querySelectorAll('.settings-workbench-nav-item').length === 7, 'expected seven settings entries');
  await check('tags', { panel: '.property-list', hit: button('Refresh Roles'), text: '.property-list .hub-pill' },
    () => document.querySelectorAll('.property-list .hub-pill').length >= 16, 'missing role tags');
  await click('loc=role:button[name="Prompts"]');
  await ready('.prompts-preview-content h2');
  const edit = 'button[title="Edit Prompt"]';
  await check('prompt', { panel: ['.prompts-tree', '.prompts-preview'], hit: [button('Refresh Prompts'), edit] });
  await click(edit);
  const editor = '.prompts-editor-textarea';
  await ready(editor);
  await page.snapshot();
  await page.fill(editor, 'In-memory draft');
  await key('Escape');
  await ready('.prompts-editor [role=alertdialog]');
  await key('Escape');
  await check('draft', { panel: '.prompts-editor', hit: editor, focus: editor },
    () => document.querySelector('.prompts-editor-textarea').value === 'In-memory draft' && !document.querySelector('[role=alertdialog]'),
    'Escape lost the draft or left a confirmation open');
});

await flow('chat', 'chat phone return reducedMotion reducedTask', async check => {
  await load();
  await openDrawer('Space Chat', 'Space Chat');
  await btn('Search loaded messages');
  await ready('.chat-search input');
  await page.keyboard.insertText('PR');
  await btn('Next match');
  await check('chat', { panel: [drawer, '.chat-search'], hit: [button('Next match'), close], motion: drawer },
    () => document.querySelector('.chat-search').innerText.includes('2 / 2'), '.chat-search expected second hit');
  await page.snapshot();
  await page.fill('.chat-search input', 'zz_no_results');
  await check('phone', { panel: '.chat-search', hit: button('Close search') },
    () => document.querySelector('.chat-search').innerText.includes('No matches'), '.chat-search missing empty state');
  await key('Escape');
  await gone('.chat-search');
  await key('Escape');
  await gone(drawer);
  const trigger = button(phone ? 'Settings and theme' : 'Space Chat');
  await check('return', { panel: stage, hit: trigger, focus: trigger });
  await media(true);
  try {
    await openDrawer('Space Chat', 'Space Chat');
    await check('reducedMotion', { panel: drawer, hit: close, motion: drawer },
      () => matchMedia('(prefers-reduced-motion: reduce)').matches, 'expected reduced motion');
    await btn('Close workbench');
    await gone(drawer);
    await click(card('job0'));
    await ready('.task-workbench');
    await click('[role=tab]:has-text("Overview")');
    await ready('.round-compare-panel');
    await click('.round-compare-panel summary');
    await check('reducedTask', { panel: '.round-matrix', hit: close, motion: '.task-workbench, .round-matrix' });
  } finally { await media(false); }
});

await flow('documents', 'board diff doc768', async check => {
  await load();
  await openDrawer('Board and Memory', 'Board & Memory');
  await ready('.docs-reader h2');
  await check('board', { panel: ['.docs-pane', '.docs-reader'], hit: [button('Revisions'), close], text: '.docs-reader h2' });
  await btn('Revisions');
  await ready('.docs-diff');
  await click('.docs-revisions button >> nth=1');
  const diff = { panel: ['.docs-pane', '.docs-revisions'], hit: ['.docs-revisions button', close], text: '.docs-diff' };
  await check('diff', diff, () => document.querySelector('.docs-diff').innerText.includes('build 1'), '.docs-diff expected revision 1');
  await btn('Expand fullscreen');
  await check('doc768', diff, () => document.querySelector('.docs-pane').getBoundingClientRect().width >= innerWidth * .9, 'document did not expand');
});

await flow('inbox', 'inbox folded pending receipt', async check => {
  await load();
  await btn('Inbox');
  await ready('.inbox-row');
  await btn('All');
  await act('hover', '.inbox-row');
  await btn('Quick mark as read');
  await ready(button('Quick mark as unread'));
  await click('.inbox-row');
  await ready('.inbox-content');
  await check('inbox', { panel: drawer, hit: [button('Minimize Inbox'), close], text: '.inbox-triage button' });
  await btn('Minimize Inbox');
  await ready(button('Restore Inbox'));
  await check('folded', { panel: stage, hit: button('Restore Inbox') });
  await btn('Restore Inbox');
  await btn('Pending');
  if (!await page.evaluate(() => !!document.querySelector('.inbox-item[data-open]'))) await click('.inbox-row');
  await ready('input[type=radio]');
  await act('focus', '.inbox-row');
  await key('2');
  await check('pending', { panel: ['.inbox-content', '.inbox-pending-age'], hit: '.inbox-decision-actions button', text: '.inbox-state' },
    () => document.querySelector('input:checked')?.value === 'b', 'radio shortcut 2 did not choose Release');
  await click('.inbox-decision-actions button');
  await ready('.inbox-append-facts');
  await check('receipt', { panel: '.inbox-append-facts', hit: close, text: '.inbox-append-facts dd' },
    () => /Append accepted.*Starts round.*Yes/s.test(document.querySelector('.inbox-append-facts').innerText), 'missing append receipt');
});

await flow('task', 'overview rounds artifact stream waterfall trace', async check => {
  await load();
  await click(card('job0'));
  await ready('.task-workbench');
  await click('[role=tab]:has-text("Overview")');
  await ready('.round-compare-panel');
  await check('overview', { typography: '.bench-file small, .context-round-dur', panel: ['.task-workbench', '.bench-reader[aria-label=Overview]'], hit: [close, '.round-compare-panel summary'], motion: '.task-workbench' });
  await click('.round-compare-panel summary');
  await ready('.round-compare-panel[open]');
  await check('rounds', { panel: '.round-matrix', hit: '.round-matrix button:first-of-type', text: '.round-matrix strong', motion: '.round-matrix' },
    () => document.querySelectorAll('.round-matrix button').length === 3 &&
      ['Tokens: Not reported', 'Tools: Not reported', 'Time: Not reported', 'Files: 1', 'Files: 0'].every(t => document.querySelector(`.round-matrix [title="${t}"]`)),
    '.round-matrix missing measured, unknown or zero states');
  await btn('Preview review.png');
  await wait(() => document.querySelector('figure img')?.naturalWidth === 288);
  await act('focus', button('Close image preview'));
  await check('artifact', { panel: ['figure', 'figcaption'], hit: 'figcaption button' },
    () => document.querySelector('figure img').clientWidth >= 288, 'figure img: local 288px preview was squeezed');
  await btn('Close image preview');
  await gone('figure img');
  await click('[role=tab]:has-text("Activity")');
  const filter = 'select[aria-label="Filter Activity"]';
  await ready(filter);
  await page.snapshot();
  await page.selectOption(filter, 'all');
  await ready('.log-line');
  const toggle = 'button[title="Switch to Waterfall timeline view"]';
  await check('stream', { panel: '.bench-reader[aria-label=Activity]', hit: [filter, toggle] },
    () => document.querySelectorAll('.log-line').length === 12, '.log-line expected 12 events');
  await click(toggle);
  await ready(selected);
  const waterfall = { panel: '.activity-waterfall', hit: selected, text: '.activity-wf-inspector strong' };
  await check('waterfall', waterfall, () => !!document.querySelector('.activity-wf-point'), 'missing unknown duration point');
  await click('.activity-wf-row >> nth=2');
  await key('ArrowDown');
  await check('trace', { ...waterfall, focus: `${selected}[aria-posinset="4"]` });
});

await flow('relations', 'graph edge isolated', async check => {
  await load('graph');
  const relation = '[data-task-id=source] .atlas-compact-relations';
  await check('graph', { panel: stage, hit: compact ? relation : button('Fit view'), cards: 3 },
    () => !!document.querySelector('.atlas-edge[data-kind=dependency],.atlas-compact-relations'), 'no dependency affordance');
  if (compact) {
    await click(relation);
    await check('edge', { panel: stage, hit: '.compact-relation-return', focus: '.compact-relation-return' },
      () => !!document.querySelector('[data-task-id=next][data-related=true]'), 'expected related task');
    await key('Escape');
    await check('isolated', { panel: stage, hit: relation, focus: relation },
      () => !document.querySelector('.compact-relation-return'), 'relation focus not cleared');
  } else {
    await act('hover', card('source'));
    await check('edge', { panel: stage, hit: card('source') },
      () => !!document.querySelector('.atlas-edge[data-highlighted=true]'), '.atlas-edge not highlighted');
    await click(card('source'));
    await btn('More canvas tools');
    await btn('Related nodes');
    await check('isolated', { panel: stage, hit: button('Related nodes') },
      () => !!document.querySelector('[data-task-id=source][data-selected=true]') && !!document.querySelector('[data-task-id=wait][data-dimmed=true]'),
      'isolation should retain source and dim unrelated task');
  }
});

await flow('density', 'base reading expanded middle reduced dense', async check => {
  await load('cards');
  // Below the spatial cutoff the compact list replaces zoom. Exercise six
  // distinct cards instead: offline, steps, live, blocked, ended and long title.
  const seen = new Set();
  for (const [scene, delta, id] of [
    ['base', 0, 'long'], ['reading', 1, 'steps'], ['expanded', 1, 'live'],
    ['middle', -4, 'block'], ['reduced', -1, 'done'], ['dense', -4, 'title'],
  ]) {
    if (compact) {
      await click(card(id));
      await check(scene, { panel: stage, cards: 6, hit: `${card(id)}[aria-pressed=true]` });
    } else {
      for (let i = 0; i < Math.abs(delta); i++) await btn(delta > 0 ? 'Zoom in' : 'Zoom out');
      const scale = await page.evaluate(() => document.querySelector('.atlas-scale').innerText);
      if (seen.has(scale)) throw new Error(`.atlas-scale repeated ${scale}`);
      seen.add(scale);
      await check(scene, { panel: stage, cards: 6, hit: button('Fit view') });
    }
  }
});

await flow('map', 'locate', async check => {
  await load('large');
  if (compact) {
    await click(card('sample-239'));
    await check('locate', { panel: stage, hit: `${card('sample-239')}[aria-pressed=true]`, cards: 240 });
  } else {
    await btn('Minimap');
    await ready('.map-find input');
    await click('.map-find input');
    await page.keyboard.insertText('Batch 001');
    await key('Enter');
    await ready('.atlas-node[data-selected=true]');
    await check('locate', { panel: '.atlas-minimap', hit: ['.map-find input', card('sample-0')], cards: true },
      () => document.querySelectorAll('.atlas-minimap-node').length === 240 && document.querySelectorAll('.atlas-node').length < 120 &&
        document.querySelector('.atlas-node[data-selected=true]').dataset.taskId === 'sample-0', 'map expected 240 markers, <120 cards and Batch 001');
  }
});

await flow('workers', 'collapse jump', async check => {
  await load('workers');
  await click('.fleet-fold >> nth=0');
  await check('collapse', { panel: '.fleet-groups', typography: '.fleet-fold, .fleet-jump', hit: ['.fleet-jump', '.fleet-fold'] },
    () => document.querySelectorAll('.worker-section').length === 1, '.worker-section expected only offline worker');
  await click('.fleet-jump');
  await ready('.fleet-jump-menu');
  await page.snapshot();
  await page.keyboard.type('compute-10');
  await key('Enter');
  await gone('.fleet-jump-menu');
  const header = button('Inspect Worker compute-10');
  await check('jump', { panel: '.fleet-groups', hit: header, focus: header },
    () => document.querySelectorAll('.worker-section').length === 12, '.worker-section expected 12 workers');
});

await flow('spans', 'directory zoom crossPage lastSpan', async check => {
  await load('trace');
  await btn('Span directory');
  await ready('.span-menu');
  await check('directory', { panel: '.span-menu', hit: '.span-menu [role=menuitem]:first-child' },
    () => document.querySelectorAll('.span-menu [role=menuitem]').length === 12 && document.querySelectorAll('.activity-wf-row').length === 100,
    'expected 12 sections, 100 mounted spans');
  await click('.span-menu [role=menuitem] >> nth=10');
  await gone('.span-menu');
  await btn('Zoom to 20 spans');
  await check('zoom', { panel: ['.activity-waterfall', '.activity-wf-inspector-head', '.activity-wf-block'],
    hit: ['.span-directory button', '.activity-wf-inspector-head button'] },
    () => document.querySelectorAll('.activity-wf-row').length === 20 && !!document.querySelector('[aria-posinset="1001"][aria-selected=true]'),
    'expected 20 spans starting at #1001');
  await click('.activity-wf-row >> nth=19');
  await key('ArrowDown');
  await check('crossPage', { panel: '.activity-wf-inspector', hit: selected, focus: `${selected}[aria-posinset="1021"]` },
    () => document.querySelector('.activity-wf-inspector').innerText.includes('#1021'), 'inspector should follow focus');
  await key('End');
  await check('lastSpan', { panel: '.activity-wf-list', hit: selected, focus: `${selected}[aria-posinset="1200"]` },
    () => document.querySelector('.activity-wf-inspector').innerText.includes('#1200'), 'End missed final span');
});
