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
    hit: '.space-picker-option', text: '.space-picker-option [data-kind]', icons: '.space-picker-option [data-kind] svg' },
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

await flow('micro', 'escapeReset searchReset clearQuery escLayers copyDenied copyFeedback returnCurrent copyResult copyStream', async check => {
  await load('duty');
  await click(card('job0'));
  const filter = 'select[aria-label="Filter Activity"]';
  await ready(filter);
  await page.snapshot();
  await page.selectOption(filter, 'tools');
  await btn('Search Activity');
  const input = '.activity-search-input';
  await ready(input);
  const search = async () => {
    await page.snapshot();
    await page.fill(input, 'read 1121');
    await wait(() => document.querySelectorAll('.log-line').length === 1);
  };
  await search();
  await key('Tab');
  await wait(() => document.activeElement.ariaLabel === 'Reset Activity search and filter');
  await key('Escape');
  await check('escapeReset', { panel: '.activity-search-full', hit: input, focus: input }, () =>
    !document.activeElement.value && document.querySelector('select[aria-label="Filter Activity"]').value === 'tools',
    'Escape on Reset closed the reader or cleared the filter');
  await search();
  await btn('Reset Activity search and filter');
  await check('searchReset', { panel: '.activity-search-full', hit: input, focus: input },
    () => document.querySelector('select[aria-label="Filter Activity"]').value === 'all' &&
      !document.activeElement.value && document.querySelectorAll('.log-line').length === 180, 'combined reset failed');
  await search();
  await key('Escape');
  await check('clearQuery', { panel: '.activity-search-full', hit: input, focus: input },
    () => !document.activeElement.value && document.querySelectorAll('.log-line').length === 180, 'first Escape should clear only');
  await key('Escape');
  await check('escLayers', { panel: '.task-workbench', hit: close, focus: button('Search Activity') },
    () => !document.querySelector('.activity-search-full'), 'second Escape should close search');
  await click('button[title="Switch to Waterfall timeline view"]');
  const copy = button('Copy input');
  await ready(copy);
  await page.evaluate(selector => {
    // Never touch the operator's clipboard, including on successful writes.
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
      writeText: async value => {
        if (!window.allowCopy) throw new Error('denied');
        window.lastCopy = value;
      },
    } });
    window.copyWidth = document.querySelector(selector).getBoundingClientRect().width;
  }, copy);
  await click(copy);
  await check('copyDenied', { panel: '.toast-stack', hit: '.toast-dismiss' },
    () => document.querySelector('.toast[data-tone=error] .toast-message')?.textContent === 'Could not copy Activity input' &&
      !document.querySelector('.activity-wf-block').innerText.includes('Copied') &&
      document.querySelector('[aria-label="Copy input"]').getBoundingClientRect().width === window.copyWidth, 'false success or shifted button');
  await page.evaluate(() => { window.allowCopy = true; });
  await click(copy);
  await check('copyFeedback', { panel: '.toast-stack', hit: '.toast-dismiss' },
    () => window.lastCopy === 'sample 1020' && document.querySelector('.toast[data-tone=neutral] .toast-message')?.textContent === 'Copied Activity input',
    'wrong payload or missing success notice');
  await key('Escape');
  await gone('.task-workbench');
  await check('returnCurrent', { panel: stage, hit: card('job0'), focus: compact ? card('job0') : `${card('job0')} .triage-open` });
  await click(card('job0'));
  await click('[role=tab]:has-text("Overview")');
  await ready('.bench-result .bench-copy');
  await btn('Copy Task ID');
  await wait(() => window.lastCopy === 'job0');
  await click('.bench-result .bench-copy');
  await check('copyResult', { panel: '.bench-result', hit: close },
    () => window.lastCopy === 'Platform checks passed.' && document.querySelector('.toast-stack').innerText.includes('Copied Task Result'),
    'wrong result or missing feedback');
  await click('[role=tab]:has-text("Activity")');
  await ready(filter);
  await page.snapshot();
  await page.selectOption(filter, 'all');
  await btn('Search Activity');
  await ready(input);
  await search();
  await click('.log-line');
  await ready('.activity-io-copy');
  await click('.activity-io-copy[aria-label="Copy input"]');
  await check('copyStream', { panel: '.toast-stack', hit: '.toast-dismiss' }, () =>
    window.lastCopy === 'sample 1120' && document.querySelector('.toast-stack').innerText.includes('Copied Tool input') &&
    !document.querySelector('.activity-io-copy').innerText.includes('Copied'), 'stream payload or notice changed');
});

await flow('long', 'groupTitle toolName resultTable longChat boardScroll', async check => {
  await load('long');
  await check('groupTitle', { panel: stage, cards: 6, hit: card('job0') }, () => {
    const name = document.querySelector('[data-task-id=job0] :is(.triage-title,.atlas-compact-title)');
    if (!(name?.title.length > 900)) return false;
    if (document.querySelector('.atlas-compact-list')) return true;
    const title = document.querySelector('.atlas-group-title');
    const box = title.getBoundingClientRect();
    const head = title.parentElement.getBoundingClientRect();
    return title.title === name.title && box.top >= head.top - 1 && box.bottom <= head.bottom + 1;
  }, 'long group label covers neighboring cards or missing full title');
  await click(card('job0'));
  const filter = 'select[aria-label="Filter Activity"]';
  await ready(filter);
  await page.snapshot();
  await page.selectOption(filter, 'all');
  await click('button[title="Switch to Waterfall timeline view"]');
  await ready('.activity-wf-block');
  await check('toolName', { panel: ['.activity-waterfall', '.activity-wf-inspector-head', '.activity-wf-block'], hit: close }, () => {
    const name = document.querySelector('.activity-wf-inspector-head strong');
    return name.title.length > 200 && name.title === name.textContent && name.getBoundingClientRect().height <= 3 * parseFloat(getComputedStyle(name).lineHeight) + 1 &&
      document.querySelector('.activity-wf-block pre').innerText.includes('parameter_');
  }, 'inspector name unbounded or long parameter missing');
  await click('[role=tab]:has-text("Overview")');
  await ready('.bench-result table');
  await check('resultTable', { panel: ['.bench-result', '.bench-result .result-table-scroll'], hit: close }, () => {
    const title = document.querySelector('.bench-context h2');
    return title.title.length > 900 && document.querySelector('.bench-result td').textContent.length === 640 &&
      document.querySelector('.bench-facts').getBoundingClientRect().bottom <= document.querySelector('.bench-split').getBoundingClientRect().bottom;
  }, 'task facts pushed out of reader or long SHA missing');
  await key('Escape');
  await gone('.task-workbench');
  await openDrawer('Space Chat', 'Space Chat');
  await ready('.chat-toggle');
  await click('.chat-toggle');
  await check('longChat', { panel: [drawer, '.chat-prose'], hit: close },
    () => !!document.querySelector('.chat-toggle[aria-expanded=true]') && document.querySelector('.chat-feed').innerText.includes('example.invalid'),
    'long message not expandable');
  await key('Escape');
  await gone(drawer);
  // The drawer covers the stage on narrow screens. Sample during its entrance,
  // not just after settling, to catch a transient strip of horizontal overflow.
  if (width <= 768) await page.evaluate(() => {
    const observer = new MutationObserver(() => {
      const panel = document.querySelector('.workspace-drawer.docs-pane');
      if (!panel) return;
      observer.disconnect();
      const root = document.querySelector('.workspace-root');
      window.drawerEntryWidth = root.scrollWidth;
      window.drawerEntryLeft = panel.getBoundingClientRect().left;
    });
    observer.observe(document.querySelector('.workspace-stage'), { childList: true, subtree: true });
  });
  await openDrawer('Board and Memory', 'Board & Memory');
  await ready('.docs-reader table');
  await check('boardScroll', { panel: [drawer, '.docs-reader'], hit: [button('Revisions'), close] }, () => {
    const scroll = document.querySelector('.docs-reader .result-table-scroll');
    if (innerWidth <= 768 && !(window.drawerEntryWidth <= innerWidth + 1 && Math.abs(window.drawerEntryLeft) <= 1)) return false;
    return scroll.querySelectorAll('td').length === 2 && (scroll.scrollWidth <= scroll.clientWidth + 1 || getComputedStyle(scroll).overflowX === 'auto');
  }, 'drawer overflow during entry or missing local table scroll');
});
