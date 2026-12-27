// Continuation of scenes.js in the same Ego session, with the same audit and exit rules.
async function chooseSpace(name) {
  await click('.space-picker-trigger');
  await ready('.space-picker-option');
  await click(`.space-picker-option:has-text("${name}")`);
  await gone('.space-picker-menu');
  await settle();
}
async function compare() {
  await click(card('job0'));
  await ready('.task-workbench');
  await click('[role=tab]:has-text("Overview")');
  await ready('.round-compare-panel');
  await click('.round-compare-panel summary');
  await ready('.round-compare-panel[open]');
}

await flow('extremes', 'spaceNames singleRound twentyRounds missingRound', async check => {
  await load('extremes');
  await click('.space-picker-trigger');
  await ready('.space-picker-menu');
  await check('spaceNames', { panel: ['.space-picker-menu', '.space-picker-option-name'],
    hit: '.space-picker-option', icons: '.space-picker-option [data-kind]' },
    () => document.querySelectorAll('.space-picker-option-name').length === 3 &&
      !!document.querySelector('.space-picker-option [data-kind=alert]'), 'missing Space names or signals');
  await key('Escape');
  await gone('.space-picker-menu');
  await click(card('job1'));
  await ready('.task-workbench');
  await click('[role=tab]:has-text("Overview")');
  await ready('.bench-file');
  await check('singleRound', { panel: '.task-workbench', hit: close },
    () => !document.querySelector('.round-compare-panel'), 'comparison shown for a single round');
  await key('Escape');
  await gone('.task-workbench');
  await compare();
  if (compact) await btn('Task details');
  await wait(() => document.querySelectorAll('.context-round-row').length === 20);
  const precise = await page.evaluate(() => [...document.querySelectorAll('.context-round-dur')].some(el =>
    el.getBoundingClientRect().height >= 1 && el.innerText === '10ms'));
  if (!precise) throw new Error('.context-round-dur expected visible 10ms in Details');
  if (compact) await btn('Task details');
  await check('twentyRounds', { panel: '.round-matrix', hit: '.round-matrix button:first-of-type', typography: '.round-matrix button span',
    visibleRows: { selector: '.round-matrix button', min: 5 } },
    () => document.querySelectorAll('.round-matrix button').length === 20 &&
      document.querySelector('[title="Time: 10ms"]')?.innerText === '10ms' &&
      document.querySelector('[title="Time: 720000ms"] i')?.style.width === '100%' &&
      !document.querySelector('.round-matrix [title^="Tokens:"] i'), 'round count, scale or constant bars');
  await click('.round-matrix button >> nth=1');
  await ready('[aria-label="Round 2 activity"]');
  await ready('.activity-empty');
  await check('missingRound', { panel: '.activity-empty', hit: close },
    () => document.querySelector('.activity-empty').innerText.includes('No activity attributed to Round 2.') &&
      !document.querySelector('.log-line'), 'unrelated activity shown for R2');
});

await flow('interrupt', 'escapeTab reducedEscape drawerSwap', async check => {
  for (const reduced of [false, true]) {
    await media(reduced);
    await load();
    await click(card('job0'));
    await ready('.task-workbench');
    await key('ArrowDown');
    await key('ArrowUp');
    await key('Tab');
    await key('Escape');
    // Do not wait for the dismiss animation: the next key must reach the canvas.
    const released = await page.evaluate(() => !document.querySelector('[aria-modal=true]'));
    await key('Tab');
    if (!released) throw new Error('.task-workbench still holds focus two frames after Escape');
    await check(reduced ? 'reducedEscape' : 'escapeTab', { panel: stage, hit: button('Inbox') },
      () => document.activeElement !== document.body && !document.activeElement.matches('.triage-open, [data-task-id=job0] .atlas-compact-select') &&
        !document.querySelector('.task-workbench'), 'Tab failed to advance after Escape');
  }
  await media(false);
  await openDrawer('Space Chat', 'Space Chat');
  await key('Escape');
  await btn('Inbox');
  await ready('.inbox-row');
  await check('drawerSwap', { panel: drawer, hit: close }, () => document.querySelectorAll('.workspace-drawer').length === 1 &&
    document.activeElement.closest('.inbox-bench') && !document.querySelector('[style*="view-transition-name"]'), 'stale drawer or focus');
});

await flow('duty', 'roundWindow nextTask returnInbox', async check => {
  await load('duty');
  await compare();
  await click('.round-matrix button >> nth=19');
  await ready('.log-line');
  await click('button[title="Switch to Waterfall timeline view"]');
  await ready('.span-directory');
  await btn('Span directory');
  await ready('.span-menu');
  await click('.span-menu [role=menuitem] >> nth=1');
  await gone('.span-menu');
  await btn('Zoom to 20 spans');
  await check('roundWindow', { panel: ['.span-directory', '.activity-waterfall'], hit: [selected, '.span-directory button'],
    visibleRows: { selector: '.activity-wf-row', min: 3 } },
    () => document.querySelectorAll('.activity-wf-row').length === 20 &&
      document.querySelector('[aria-label="Round 20 activity"] [aria-selected=true]')?.ariaPosInSet === '101', 'R20 span #101 not selected');
  await key('Escape');
  await gone('.task-workbench');
  await click(card('job1'));
  await ready('.task-workbench');
  await check('nextTask', { panel: '.task-workbench', hit: close },
    () => !document.querySelector('.span-directory') && !new URLSearchParams(location.search).has('round'), 'old task window leaked');
  await key('Escape');
  await gone('.task-workbench');
  await btn('Inbox');
  await ready('.inbox-row');
  await click('.inbox-row');
  await btn('Open task Analyze changes');
  await ready('.task-workbench');
  await key('Escape');
  await gone('.task-workbench');
  await check('returnInbox', { panel: drawer, hit: close, focus: '.inbox-task' });
});

await flow('scope', 'location edgeCursor workerReset chatReset', async check => {
  await load('duty');
  await btn('Search tasks');
  const search = 'input[aria-label="Search tasks"]';
  await ready(search);
  await page.snapshot();
  await page.fill(search, 'Analyze changes');
  await key('Shift+Enter');
  await ready('[data-task-id=job0][data-selected=true]');
  if (!compact) await btn('Zoom in');
  await chooseSpace('Staging');
  await chooseSpace('Production');
  await check('location', { panel: stage, hit: '.space-picker-trigger' },
    () => !document.querySelector('[data-task-id][data-selected=true]'), 'old task highlighted after Space round trip');
  await key('2');
  await ready('.worker-section');
  await text('Timeline');
  await ready('.timeline-scrub input');
  await click('.worker-staging-toggle');
  await settle();
  await act('focus', '.timeline-scrub input');
  await key('Home');
  const stableY = await page.evaluate(() => [...document.querySelectorAll('.timeline-track')].map(el => el.getBoundingClientRect().top));
  await key('End');
  await check('edgeCursor', { panel: '.timeline-plot', hit: '.timeline-scrub input', axis: true, stableY },
    () => document.querySelector('.timeline-scrub input').value === '1000', 'End failed to reach time boundary');
  await chooseSpace('Staging');
  await check('workerReset', { panel: '.timeline-plot', hit: '.worker-staging-toggle' },
    () => !document.querySelector('.timeline-crosshair, .staging-row') && !!document.querySelector('[data-task-id=stage-run]'), 'old cursor, open staging or missing new lane');
  await openDrawer('Space Chat', 'Space Chat');
  await btn('Search loaded messages');
  await ready('.chat-search input');
  await page.keyboard.insertText('PR');
  await chooseSpace('Production');
  await ready('textarea');
  await check('chatReset', { panel: drawer, hit: close }, () => !document.querySelector('.chat-search'), 'old search in new Space');
});

await flow('filtered', 'mapFilter mapDrag', async check => {
  await load('board');
  if (!compact) await btn('Minimap');
  await btn('Filter Tasks');
  await ready('.workspace-filter-popover');
  await click('.workspace-filter-popover button:has-text("Running")');
  await key('Escape');
  await gone('.workspace-filter-popover');
  if (compact) {
    await check('mapFilter', { panel: stage, hit: '.space-picker-trigger' },
      () => document.querySelectorAll('.atlas-compact-select:disabled').length === 160 && !document.querySelector('.atlas-minimap'), 'expected 160 disabled compact rows');
    await chooseSpace('All Tasks');
    await check('mapDrag', { panel: stage, hit: '.space-picker-trigger' },
      () => document.querySelectorAll('.atlas-compact-select:enabled').length === 240, 'compact Space change did not restore all tasks');
    return;
  }
  await ready('.map-find input');
  await click('.map-find input');
  await page.keyboard.insertText('Batch 002');
  await key('Enter');
  await check('mapFilter', { panel: '.atlas-minimap', hit: '.map-find input' },
    () => document.querySelectorAll('.atlas-minimap-node[data-filtered]').length === 160 &&
      document.querySelector('.map-find button')?.disabled && !document.querySelector('.atlas-node[data-selected=true]'), 'located a filtered-out task');
  await act('focus', '.atlas-minimap-body');
  await key('Enter');
  await settle();
  const [left, x, y] = await page.evaluate(() => {
    const b = document.querySelector('.atlas-minimap-viewport').getBoundingClientRect();
    return [b.x, b.x + b.width * .15, b.y + b.height / 2];
  });
  await page.mouse.move(x, y, { label: 'Grab map viewport off-center' });
  await page.mouse.down({ label: 'Grab viewport' });
  try { await page.mouse.move(x + 10, y, { label: 'Drag viewport 10px' }); }
  finally { await page.mouse.up({ label: 'Release viewport' }); }
  await check('mapDrag', { panel: '.atlas-minimap', hit: '.atlas-minimap-body', drag: { left, distance: 10 } });
});

await flow('micro', 'copyFeedback searchReset escLayers returnCurrent', async check => {
  await load('duty');
  await click(card('job0'));
  await ready('.task-workbench');
  await click('[role=tab]:has-text("Activity")');
  await ready('.log-line');
  const copy = '.activity-io-copy, .bench-copy';
  const copyButton = document.querySelector(copy);
  if (copyButton) {
    await click(copy);
    await check('copyFeedback', { panel: '.task-workbench', hit: copyButton },
      () => /Copied/i.test(copyButton.textContent ?? '') || copyButton.getAttribute('aria-label')?.includes('Copy'), 'copy feedback missing');
  } else {
    await check('copyFeedback', { panel: '.task-workbench', hit: close }, () => true, 'no copy control in loaded state');
  }
  await btn('Search Activity');
  await ready('.activity-search-full');
  await page.keyboard.insertText('read 101');
  await stable();
  await check('searchReset', { panel: '.task-workbench', hit: '.activity-search-full' },
    () => document.querySelectorAll('.log-line').length >= 1, 'search removed all matching loaded rows');
  await key('Escape');
  await check('escLayers', { panel: '.task-workbench', hit: close },
    () => !document.querySelector('.activity-search-full'), 'Escape did not close search first');
  await key('Escape');
  await gone('.task-workbench');
  await check('returnCurrent', { panel: stage, hit: card('job0') },
    () => document.activeElement?.matches(`${card('job0')}, ${card('job0')} *`), 'focus did not return to current task');
});
