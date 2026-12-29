// Workspace shell flows: topology, lanes, settings, chat, documents and inbox.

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
  await dismiss('.workspace-filter-popover');
  await click('.space-picker-trigger');
  await ready('.space-picker-option');
  await key('ArrowDown');
  await check('indicators', { panel: '.space-picker-menu', hit: '.space-picker-option',
    focus: '.space-picker-option:focus-visible', text: '.space-picker-option [data-kind]', icons: '.space-picker-option [data-kind] svg' },
    () => ['pending', 'running', 'alert'].every((kind, i) => document.querySelector(`.space-picker-option [data-kind=${kind}]`)?.textContent === ['1', '3', '1'][i]), 'Space picker: expected 1 pending, 3 running, 1 alert');
  await dismiss('.space-picker-menu');
  await wait(() => document.activeElement.matches('.space-picker-trigger'));
  await click('.history-ledger-toggle');
  await ready('.history-preview-toggle');
  await click('.history-preview-toggle');
  await ready('.history-preview');
  await check('history', { panel: '.history-preview', hit: '.history-preview-toggle', motion: '.history-preview' },
    () => document.querySelector('.history-preview').innerText.includes('Platform checks passed'), '.history-preview missing result');
});

await flow('lanes', 'worker staging timeline cursor hover backTab fleet', async check => {
  await load();
  await key('2');
  await ready('.worker-section');
  const inspect = button('Inspect Worker compute-01');
  await check('worker', { panel: '.slot-timeline', hit: [inspect, '.worker-staging-toggle'],
    text: '.slot-title, .lane-worker-id, .lane-claim-stat', icons: '.lane-inspect-icon' });
  await click('.worker-staging-toggle');
  await ready('.staging-row');
  await check('staging', { panel: '.staging-row', hit: '.worker-staging-toggle' });
  await click('.worker-staging-toggle');
  await text('Timeline');
  await ready('.timeline-scrub input');
  const wave = { panel: '.timeline-wave', hit: '.timeline-scrub input', text: '.timeline-readout strong' };
  await check('timeline', { ...wave, typography: '.timeline-anchor, .timeline-readout, .timeline-axis time:first-child' }, () =>
    getComputedStyle(document.querySelector('.timeline-key')).columnGap === (innerWidth <= 640 ? '4px' : '8px'),
    'unexpected timeline legend spacing');
  await act('focus', wave.hit);
  await key('Home');
  await key('PageUp');
  await ready('.timeline-crosshair > span');
  await check('cursor', { ...wave, axis: true, focus: wave.hit }, () => document.querySelector('.timeline-scrub input').value === '100', 'range expected 100');
  await act('hover', '.timeline-track >> nth=0');
  await check('hover', { ...wave, axis: true }, () => document.querySelector('.timeline-scrub input').value !== '100', 'range failed to follow pointer');
  // Returning from a later lane must reveal the focused track, even under a wrapped toolbar.
  await act('focus', button('Inspect Worker compute-04'));
  await key('Shift+Tab');
  const track = '.timeline-track:focus-visible';
  await check('backTab', { panel: '.timeline-plot', hit: track, focus: track });
  await click(inspect);
  await ready('.bench');
  await check('fleet', { panel: ['.bench', '.fleet-rail .list-panel-search'], hit: [close, '.fleet-rail .list-panel-search-input'],
    borders: '.fleet-rail .list-panel-search' },
    () => document.querySelector('.bench').innerText.includes('compute-01'), 'worker detail missing');
});

await flow('settings', 'roles tags prompt draft', async check => {
  await load();
  await btn('Settings and theme');
  await ready('.settings-popover');
  await text('Roles');
  await ready('.property-list');
  await check('roles', { panel: '.settings-detail', hit: button('Close Roles') },
    () => document.querySelectorAll('.settings-workbench-nav-item').length === 8 &&
      document.querySelector('.settings-workbench-nav').innerText.includes('Worker Approval Policy'),
    'expected eight settings entries including a separate Worker Approval Policy');
  await check('tags', { panel: '.property-list', hit: button('Refresh Roles'), text: '.property-list .hub-pill' },
    () => document.querySelectorAll('.property-list .hub-pill').length >= 16, 'missing role tags');
  await click('loc=role:button[name="Prompts"]');
  await ready('.prompts-preview-content h2');
  await check('prompt', { panel: ['.prompts-tree', '.prompts-preview'], hit: [button('Refresh Prompts'), editPrompt] });
  await click(editPrompt);
  await ready(promptEditor);
  await page.snapshot();
  await page.fill(promptEditor, 'In-memory draft');
  await key('Escape');
  await ready('.prompts-editor [role=alertdialog]');
  await key('Escape');
  await check('draft', { panel: '.prompts-editor', hit: promptEditor, focus: promptEditor, borders: promptEditor },
    () => document.querySelector('.prompts-editor-textarea').value === 'In-memory draft' && !document.querySelector('[role=alertdialog]'),
    'Escape lost the draft or left a confirmation open');
});

await flow('chat', 'chat phone return reducedMotion reducedTask', async check => {
  await load();
  await openSpaceChat();
  await btn('Search loaded messages');
  await ready('.chat-search input');
  await page.keyboard.insertText('PR');
  await btn('Next match');
  await check('chat', { panel: [drawer, '.chat-search'], hit: [button('Next match'), close], motion: drawer },
    () => document.querySelector('.chat-ledger').offsetWidth === document.querySelector('.workspace-stage').clientWidth &&
      document.querySelector('.chat-search').innerText.includes('2 / 2'), 'expected full-width ledger at second hit');
  await page.snapshot();
  await page.fill('.chat-search input', 'zz_no_results');
  await check('phone', { panel: '.chat-search', hit: button('Close search') },
    () => document.querySelector('.chat-search').innerText.includes('No matches'), '.chat-search missing empty state');
  await dismiss('.chat-search');
  await dismiss(drawer);
  const trigger = button(phone ? 'Settings and theme' : 'Space Chat');
  await check('return', { panel: stage, hit: trigger, focus: trigger });
  await media(true);
  try {
    await openSpaceChat();
    await check('reducedMotion', { panel: drawer, hit: close, motion: drawer },
      () => matchMedia('(prefers-reduced-motion: reduce)').matches, 'expected reduced motion');
    await btn('Close workbench');
    await gone(drawer);
    await openTask('job0', 'Overview');
    await ready('.round-compare-panel');
    await click('.round-compare-panel summary');
    await check('reducedTask', { panel: '.round-matrix', hit: close, motion: '.task-workbench, .round-matrix' });
  } finally { await media(false); }
});

await flow('documents', 'board diff doc768', async check => {
  await load();
  await openBoardMemory();
  await ready('.docs-reader h2');
  await check('board', { panel: ['.docs-pane', '.docs-reader'], hit: [button('Revisions'), button('Back')], text: '.docs-reader h2' });
  await btn('Revisions');
  await ready('.docs-diff');
  await click('.docs-revisions button >> nth=1');
  const diff = { panel: ['.docs-pane', '.docs-revisions'], hit: ['.docs-revisions button', button('Back')], text: '.docs-diff' };
  await check('diff', diff, () => document.querySelector('.docs-diff').innerText.includes('build 1'), '.docs-diff expected revision 1');
  await check('doc768', diff, () => document.querySelector('.docs-pane').getBoundingClientRect().width >= innerWidth * .9, 'document history does not fill the stage');
});

await flow('inbox', 'inbox folded pending receipt', async check => {
  await load();
  await btn('Inbox');
  await ready('.inbox-row');
  await btn('All');
  await ready('.inbox-content');
  await text('Mark read for all');
  await wait(() => document.querySelector('.inbox-quick-read').textContent === 'Mark unread for all');
  await check('inbox', { panel: drawer, hit: [button('Minimize Inbox'), close, '.inbox-quick-read'], text: '.inbox-triage button' },
    () => document.querySelector('.inbox-bench').offsetWidth === Math.min(680, document.querySelector('.workspace-stage').clientWidth),
    'expected a single feed capped at 680px');
  await btn('Minimize Inbox');
  await ready(button('Restore Inbox'));
  await check('folded', { panel: stage, hit: button('Restore Inbox') });
  await btn('Restore Inbox');
  await btn('Pending Decisions');
  if (!await page.evaluate(() => !!document.querySelector('.inbox-item[data-open]'))) await click('.inbox-row');
  await ready('input[type=radio]');
  await act('focus', '.inbox-row');
  await key('2');
  await check('pending', { panel: ['.inbox-content', '.inbox-pending-age'], hit: '.inbox-decision-actions button', text: '.inbox-state' },
    () => document.querySelector('input:checked')?.value === 'b', 'radio shortcut 2 did not choose Release');
  await click('.inbox-decision-actions button[type=submit]');
  await ready('[aria-label="Review answer"]');
  await wait(() => document.activeElement.textContent === 'Go back' && !document.querySelector('.inbox-append-facts'));
  await text('Confirm');
  await ready('.inbox-append-facts');
  await check('receipt', { panel: '.inbox-append-facts', hit: close, text: '.inbox-append-facts dd' },
    () => /Append accepted.*Starts round.*Yes/s.test(document.querySelector('.inbox-append-facts').innerText), 'missing append receipt');
});
