// Task workbench, relations, density, map, workers and span-directory flows.

await flow('task', 'overview rounds artifact stream waterfall trace', async check => {
  await load();
  await openTask('job0', 'Overview');
  await ready('.round-compare-panel');
  await check('overview', { typography: '.bench-file small, .context-round-dur', panel: ['.task-workbench', '.bench-reader[aria-label=Overview]'], hit: [close, '.round-compare-panel summary'], motion: '.task-workbench' });
  await click('.round-compare-panel summary');
  await ready('.round-compare-panel[open]');
  await check('rounds', { panel: '.round-matrix', hit: '.round-matrix button:first-of-type', text: '.round-matrix strong', motion: '.round-matrix' },
    () => document.querySelectorAll('.round-matrix button').length === 3 &&
      ['Tokens: Not reported', 'Tools: Not reported', 'Time: Not reported', 'Files: 1', 'Files: 0'].every(t => document.querySelector(`.round-matrix [title="${t}"]`)),
    '.round-matrix missing measured, unknown or zero states');
  await btn('Preview review.png');
  await wait(() => document.querySelector('.artifact-preview img')?.naturalWidth === 288);
  await act('focus', button('Close preview'));
  await check('artifact', { panel: ['.artifact-preview', '.artifact-preview header'], hit: '.artifact-preview header button' },
    () => document.querySelector('.artifact-preview img').clientWidth >= 288, '.artifact-preview img: local 288px preview was squeezed');
  await btn('Close preview');
  await gone('.artifact-preview img');
  await click(activityTab);
  await selectActivityFilter('all');
  await ready('.log-line');
  await check('stream', { panel: '.bench-reader[aria-label=Activity]', hit: [activityFilter, waterfallToggle],
    borders: activityFilter, fills: '.activity-round-tok-bar i, .activity-duration-track i' },
    () => document.querySelectorAll('.log-line').length === 12, '.log-line expected 12 events');
  await click(waterfallToggle);
  await ready(selected);
  const waterfall = { panel: '.activity-waterfall', hit: selected, text: '.activity-wf-inspector strong' };
  await check('waterfall', waterfall, () => !!document.querySelector('.activity-wf-point'), 'missing unknown duration point');
  await click('.activity-wf-row >> nth=2');
  await key('ArrowDown');
  await check('trace', { ...waterfall, focus: `${selected}[aria-posinset="4"]` });
});

await flow('previews', 'svg markdown json sandbox return', async check => {
  await load('preview');
  await openTask('job0', 'Overview');
  const panel = '.artifact-preview';
  const modal = { panel, hit: `${panel} header button`, focus: button('Close preview'), text: '.artifact-meta' };
  await btn('Preview pipeline.svg');
  await wait(() => document.querySelector('.artifact-image img')?.naturalWidth === 480);
  await check('svg', modal, () => document.querySelector('.artifact-image img').src.startsWith('blob:') &&
    !document.querySelector('.artifact-image svg, .artifact-image object'), 'SVG must stay in an image');
  await dismiss(panel);
  await btn('Preview release-notes.md');
  await ready('.artifact-document table');
  await check('markdown', modal, () => document.querySelector('.artifact-document h1').textContent === 'Release notes',
    'Markdown heading missing');
  await dismiss(panel);
  await btn('Preview manifest.json');
  await ready('pre.artifact-document');
  await check('json', modal, () => {
    const code = document.querySelector('pre.artifact-document');
    const style = getComputedStyle(code);
    return JSON.parse(code.textContent).artifacts === 2 && style.borderWidth === '0px' && parseFloat(style.paddingLeft) % 4 === 0;
  }, 'expected literal JSON without a nested border');
  await dismiss(panel);
  await page.evaluate(() => {
    window.addEventListener('message', event => {
      if (event.origin !== 'null' || event.source !== document.querySelector('.artifact-preview iframe')?.contentWindow) return;
      if (event.data?.type === 'preview-isolation') window.isolation = event.data.isolation;
      if (event.data?.type === 'preview-count') window.counter = event.data.count;
    });
  });
  await btn('Preview counter.html');
  await wait(() => !!window.isolation);
  await click('role:button[name="Increment"]');
  await wait(() => window.counter === 1);
  await check('sandbox', { panel: [panel, `${panel} iframe`], hit: button('Close preview') }, () => {
    const frame = document.querySelector('.artifact-preview iframe');
    return frame.sandbox.value === 'allow-scripts' && !frame.contentDocument && !frame.hasAttribute('src') &&
      ['cookie', 'localStorage', 'sessionStorage', 'parentDOM'].every(key => window.isolation[key] === 'SecurityError');
  }, 'single-file prototype escaped its opaque origin');
  await dismiss(panel);
  const trigger = button('Preview counter.html');
  await check('return', { panel: '.output-files', hit: trigger, focus: trigger });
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
  // Initial fit depends on stage width. Start the zoom stops at 100%.
  if (!compact) await click('.atlas-scale');
  for (const [scene, delta, id, scale, density] of [
    ['base', 0, 'long', 100, 'regular'], ['reading', 1, 'steps', 115, 'regular'], ['expanded', 1, 'live', 130, 'expanded'],
    ['middle', -4, 'block', 75, 'regular'], ['reduced', -1, 'done', 65, 'regular'], ['dense', -3, 'title', 45, 'compact'],
  ]) {
    if (compact) {
      await click(card(id));
      await check(scene, { panel: stage, cards: 6, hit: `${card(id)}[aria-pressed=true]` });
    } else {
      for (let i = 0; i < Math.abs(delta); i++) await btn(delta > 0 ? 'Zoom in' : 'Zoom out');
      await check(scene, { panel: stage, cards: 6, hit: [button('Fit view'), button(`Zoom ${scale}%, reset to 100%`)],
        text: `.atlas-node[data-density=${density}] .triage-title` });
    }
  }
});

await flow('map', 'locate', async check => {
  await load('large');
  if (compact) {
    await click(card('sample-239'));
    await check('locate', { panel: stage, hit: `${card('sample-239')}[aria-pressed=true]`, cards: 240 });
  } else {
    await ready('.atlas-minimap');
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
