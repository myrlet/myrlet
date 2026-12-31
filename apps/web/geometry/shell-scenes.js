// Workspace shell flows: topology, lanes, settings, chat, documents and inbox.

await flow('home', 'topology active indicators handoff history attention', async check => {
  await load();
  const filter = button('Filter Tasks');
  await check('topology', { typography: '.dock-badge', panel: stage, hit: [filter, '.space-picker-trigger', button('Inbox')], cards: 6,
    text: compact ? '.atlas-compact-title' : '.triage-title, .triage-head .task-card-status[data-status=running]' }, () => {
    const group = document.querySelector('.workspace-bar .projection-switch');
    const rail = group.getBoundingClientRect();
    const tabs = [...group.querySelectorAll('[role=tab]')];
    return tabs.length === 2 && rail.height >= (innerWidth < 640 ? 48 : 32) && tabs.every(tab => {
      const r = tab.getBoundingClientRect();
      return [rail.top + 1, rail.bottom - 1].every(y => tab.contains(document.elementFromPoint(r.left + r.width / 2, y)));
    });
  }, 'projection tabs do not cover their rail');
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
  await click('.running-now-trigger');
  await click('.running-now-item >> nth=0');
  await ready('.task-workbench [role=tab]');
  await check('handoff', { panel: '.task-workbench', hit: '.task-workbench [role=tab]' }, () => {
    const tabs = [...document.querySelectorAll('.task-workbench [role=tab]')];
    return document.querySelector('.running-now-trigger').ariaExpanded === 'false' &&
      !document.querySelector('.running-now-popover') && tabs.length === 2 && tabs.every(tab => {
        const r = tab.getBoundingClientRect();
        return [.08, .92].every(x => tab.contains(document.elementFromPoint(r.left + r.width * x, r.top + r.height / 2)));
      });
  }, 'Active tasks still covers the workbench tabs');
  await click(overviewTab);
  await click(activityTab);
  await dismiss('.task-workbench');
  await wait(() => document.activeElement.matches('.running-now-trigger'));
  await click('.history-ledger-toggle');
  await ready('.history-preview-toggle');
  await click('.history-preview-toggle');
  await ready('.history-preview');
  await check('history', { panel: '.history-preview', hit: '.history-preview-toggle', motion: '.history-preview' },
    () => document.querySelector('.history-preview').innerText.includes('Platform checks passed'), '.history-preview missing result');
  await load('attention');
  if (compact) await btn('Return to canvas');
  await ready('.attention-more');
  await check('attention', { panel: '.atlas-cluster-row', hit: '.atlas-cluster-row > button' }, () => {
    const strip = document.querySelector('.signal-strip.attention').getBoundingClientRect();
    const tools = document.querySelector('.atlas-cluster-row').getBoundingClientRect();
    return strip.bottom <= tools.top || strip.left >= tools.right;
  }, 'Needs attention overlaps the camera controls');
});

await flow('lanes', 'worker staging timeline cursor hover backTab fleet', async check => {
  await load();
  await key('2');
  await openSlots();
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

await flow('metrics', 'open wall rounds rework efficiency capacity return', async check => {
  await load('metrics');
  const trigger = `.workspace-bar-right ${button('Metrics')}`;
  const bench = '.metrics-bench[role=dialog]';
  const tabs = '.metrics-tabs [role=tab]';
  const view = { panel: [bench, '.metrics-bench .bench-bar', '.metrics-tabs', '#metrics-panel', tabs, '.metrics-row'], overflowTolerance: 0,
    hit: [tabs, button('Refresh metrics'), close] };
  await click(trigger);
  await ready('.metrics-plot [role=slider]');
  await check('open', { ...view, focus: bench }, () =>
    document.querySelector('.metrics-body').innerText.includes('Space totals · 7 tasks') &&
    document.querySelectorAll('.metrics-plot [role=slider] rect').length >= 3,
    'missing Space totals or wall-time bars');
  await click('.metrics-row >> nth=0');
  await check('wall', { ...view, focus: '.metrics-row[aria-pressed=true]' }, () =>
    document.querySelector('.metrics-records code')?.textContent === 'done', 'pin did not reveal the finished task');
  await act('focus', `${tabs}[aria-selected=true]`);
  for (const [scene, heading] of [
    ['rounds', 'Round escalation'], ['rework', 'Rework & handoffs'],
    ['efficiency', 'Role efficiency'], ['capacity', 'Capacity snapshot'],
  ]) {
    await key('ArrowRight');
    await wait(title => document.querySelector('#metrics-panel h2')?.textContent === title, heading);
    await check(scene, { ...view, focus: `${tabs}[aria-selected=true]` });
  }
  await dismiss(bench);
  await check('return', { panel: '.workspace-bar', hit: trigger, focus: `${trigger}[aria-expanded=false]`, overflowTolerance: 0 });
});

await flow('settings', 'disconnect roles tags prompt draft', async check => {
  await load();
  await btn('Settings');
  await ready('.browser-preferences');
  const disconnect = '.browser-preferences .preference-row:last-child button';
  await act('focus', disconnect);
  await check('disconnect', { panel: '.browser-preferences', hit: disconnect, focus: disconnect }, () =>
    document.querySelector('.preference-row:last-child button').innerText === 'Disconnect' &&
      !document.querySelector('.preference-row:last-child kbd'), 'Disconnect lost its separate row');
  await chooseSetting('Roles');
  await ready('.property-list');
  await check('roles', { panel: '.settings-detail', hit: button('Close Roles') }, () => {
    const nav = document.querySelector('.settings-workbench-nav');
    return nav.querySelectorAll('.settings-workbench-group, optgroup').length === 3 &&
      nav.querySelectorAll('button, option').length === 10 && nav.textContent.includes('Worker Approval Policy');
  }, 'expected three groups with a separate Worker Approval Policy');
  await check('tags', { panel: '.property-list', hit: button('Refresh Roles'), text: '.property-list .hub-pill' },
    () => document.querySelectorAll('.property-list .hub-pill').length >= 16, 'missing role tags');
  await chooseSetting('Prompts');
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

await flow('chat', 'handoffs chat phone return reducedMotion reducedTask', async check => {
  await load();
  await openSpaceChat();
  await ready('.chat-delivery');
  await check('handoffs', { panel: '.chat-msg-header', hit: button('Locate recipient @work-1'),
    icons: '.chat-connector, .chat-receipt[data-outcome=rejected] svg' }, () => {
    const path = id => document.querySelector(`[data-message="${id}"] .chat-connector path`)?.getBoundingClientRect();
    const fork = path('msg0'), arrow = path('msg1'), stop = path('msg2');
    const rejected = document.querySelector('[data-message=msg0] [data-outcome=rejected]');
    return fork?.height > 30 && arrow?.height > 0 && arrow.width > stop?.width && stop.height > 0 &&
      document.querySelector('[data-message=msg0] [data-outcome=appended]')?.parentElement.innerText.includes('@work-1') &&
      rejected?.parentElement.innerText.includes('@task:missing') && rejected.querySelector('svg path')?.getTotalLength() > 0;
  }, 'missing fork, arrow, stop bar or target-specific rejection mark');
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
  const trigger = button(phone ? 'Settings' : 'Space Chat');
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

await flow('documents', 'board outline diff doc768', async check => {
  await load();
  await openBoardMemory();
  const rail = width >= 1280;
  await ready('.docs-rail');
  await check('board', { panel: ['.docs-pane', '.docs-reader'], hit: [button('Revisions'), close,
    rail ? '.docs-rail button' : button('Document outline')], text: '.docs-reader h2' });
  if (!rail) await btn('Document outline');
  await click(`${rail ? '.docs-rail button' : '.report-outline-item'}:has-text("Artifacts")`);
  await wait(() => document.activeElement.matches('.docs-reader h3'));
  await check('outline', { panel: '.docs-reader', hit: button('Revisions'), focus: '.docs-reader h3' }, () => {
    const reader = document.querySelector('.docs-reader');
    const heading = document.activeElement.getBoundingClientRect();
    return reader.scrollTop > 0 && heading.top >= reader.getBoundingClientRect().top &&
      heading.bottom <= reader.getBoundingClientRect().bottom && document.activeElement.textContent === 'Artifacts' &&
      document.querySelector('.docs-rail [aria-current=location]')?.textContent === 'Artifacts';
  }, 'outline did not reveal and focus the selected heading');
  await btn('Revisions');
  await ready('.docs-diff');
  await btn('Compare revision 1 with revision 3');
  const diff = { panel: ['.docs-pane', '.docs-revisions', '.docs-diff'], hit: ['.docs-revisions button', close], text: '.docs-diff' };
  await check('diff', diff, () => document.querySelector('.docs-diff [data-change=removed]')?.textContent.includes('Review build 1') &&
    document.querySelector('.docs-diff [data-change=added]')?.textContent.includes('Review build 3'), 'wrong revision or reversed diff');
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
  await check('pending', { panel: ['.inbox-content', '.inbox-pending-age'], hit: ['.inbox-choice-btn', '.inbox-decision-actions button'],
    focus: '.inbox-choice-btn input[value=b]:checked', text: '.inbox-state' }, () => {
    const choices = document.querySelectorAll('[role=radiogroup] label:has(input[type=radio])');
    return choices.length === 2 && [...choices].every(row => {
      const style = getComputedStyle(row);
      return style.borderBottomWidth === '1px' && style.borderTopWidth === '0px' &&
        style.borderInlineWidth === '0px' && style.borderRadius === '0px';
    });
  }, 'expected two flat radio rows with bottom dividers');
  await click('.inbox-decision-actions button[type=submit]');
  await ready('[aria-label="Review answer"]');
  await wait(() => document.activeElement.textContent === 'Go back' && !document.querySelector('.inbox-append-facts'));
  await text('Confirm');
  await ready('.inbox-append-facts');
  await check('receipt', { panel: '.inbox-append-facts', hit: close, text: '.inbox-append-facts dd' },
    () => /Append accepted.*Starts round.*Yes/s.test(document.querySelector('.inbox-append-facts').innerText), 'missing append receipt');
});

await flow('motion', 'view filter', async check => {
  await media(true);
  try {
    await load();
    // Sample during the switch, before check() waits for animations to finish.
    const switchTo = async selector => {
      await click(selector);
      const active = await page.evaluate(() => document.getAnimations()
        .filter(a => a.pending || a.playState === 'running')
        .map(a => a.animationName ?? a.transitionProperty ?? 'Web Animation'));
      if (active.length) throw new Error(`${selector} animated under reduced motion: ${active.join(', ')}`);
    };
    await switchTo('#projection-list');
    await ready('.grouped-task-row');
    await check('view', { panel: '.grouped-body', hit: '#projection-list', focus: '#projection-list[aria-selected=true]' },
      () => matchMedia('(prefers-reduced-motion: reduce)').matches, 'reduced motion not enabled');
    await btn('Inbox');
    await ready('.inbox-row');
    await settle();
    await switchTo(button('History'));
    await check('filter', { panel: '.inbox-empty', hit: button('History'), focus: `${button('History')}[aria-pressed=true]` },
      () => !document.querySelector('.filter-exit, .filter-enter, .inbox-row') &&
        document.querySelector('.inbox-empty strong')?.textContent === 'No answered or withdrawn decisions',
      'History did not switch directly to its empty state');
  } finally { await media(false); }
});
