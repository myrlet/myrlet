// Cold starts, empty states, access boundaries and deep-linked readers.
await flow('restore', 'connecting timeout signIn', async check => {
  await load('cold');
  const shell = '.session-restoring';
  await check('connecting', { shell, panel: '.session-restoring-title', hit: [], text: '.session-restoring-title' },
    () => !!document.querySelector('.session-restoring[role=status]'), 'no initial status');
  await page.waitForFunction(() => !!document.querySelector('.session-restoring[role=alert]'), null, { timeout: 15000 });
  await check('timeout', { shell, panel: '.session-restoring-card', hit: '.session-restoring-actions button', text: '.session-restoring-sub' },
    () => document.querySelector('.session-restoring-title').innerText.includes('Could not restore the Hub session'), 'restore did not time out');
  await text('Retry');
  await ready('.auth-shell');
  await check('signIn', { shell: '.auth-shell', panel: '.auth-card', hit: '#auth-web-credential' },
    () => document.querySelector('.auth-title')?.innerText === 'Sign in to the Hub', '401 retry did not return to login');
});

await flow('empty', 'tasks fleet inbox chat', async check => {
  await load('empty');
  await check('tasks', { panel: '.atlas-empty', hit: button('Inbox'), text: '.atlas-empty span' },
    () => document.querySelector('.atlas-empty .pane-empty-title')?.textContent === 'No Tasks in this Space' &&
      !!document.querySelector('.atlas-empty-mark svg[aria-hidden=true] rect'), 'missing selected Space guidance or empty canvas artwork');
  await key('2');
  await openSlots();
  await ready('.worker-fleet-empty');
  await check('fleet', { panel: '.worker-fleet-empty', hit: '.worker-fleet-empty button', text: '.worker-fleet-empty p' },
    () => document.querySelector('.worker-fleet-empty').innerText.includes('No workers enrolled'), 'missing enrollment guidance');
  await btn('Inbox');
  await ready('.inbox-empty');
  await check('inbox', { panel: [drawer, '.inbox-empty'], hit: [close, '.inbox-empty button'], text: '.inbox-empty' }, () => {
    const paths = document.querySelectorAll('.inbox-empty svg[aria-hidden=true] path');
    return document.querySelector('.inbox-empty strong')?.textContent === 'No messages' &&
      paths.length === 2 && [...paths].every(path => path.getBoundingClientRect().width > 0 && path.getTotalLength() > 0);
  }, 'confirmed empty Inbox missing tray artwork or recovery');
  await dismiss(drawer);
  await openSpaceChat();
  await ready('.chat-composer');
  await check('chat', { panel: [drawer, '.chat-feed', '.chat-feed .hub-empty-hint'], hit: close, text: '.chat-feed .hub-empty-hint' },
    () => document.querySelector('.chat-feed').innerText.includes('No messages in this Space yet.'), 'empty chat stuck loading');
});

await flow('access', 'offline readOnly restricted retry loaded', async check => {
  await load('offline');
  await openSpaceChat();
  await check('offline', { panel: drawer, hit: close, text: '.drawer-tools[role=status]' }, () => {
    const body = document.querySelector('.workspace-drawer').innerText;
    return body.includes('Waiting for the Hub') && !/Loading Space Chat|Read only/.test(body) &&
      document.querySelector('[aria-label="Refresh Space Chat"]')?.disabled && !document.querySelector('.chat-composer');
  }, 'stale loading state or offline actions enabled');
  await load('readonly');
  await btn('Inbox');
  await ready('.inbox-row');
  await click('.inbox-row');
  await ready('.inbox-content');
  await check('readOnly', { panel: '.inbox-content', hit: close },
    () => !document.querySelector('.inbox-decision-form, .inbox-quick-read:enabled'), 'write action available in read-only mode');
  await load('restricted');
  await openSpaceChat();
  await ready('.chat-message');
  await check('restricted', { panel: drawer, hit: close }, () =>
    !document.querySelector('button[aria-label=Inbox], .chat-composer') && document.querySelector('.workspace-drawer').innerText.includes('Read only'),
    'restricted identity exposed write or Inbox');
  await load('fault');
  await click(card('job0'));
  const alert = '.task-activity-tab-pane [role=alert]';
  await ready(alert);
  await check('retry', { panel: alert, hit: `${alert} button` },
    () => document.querySelector('.task-activity-tab-pane [role=alert]').innerText.includes('timed out'), 'missing actionable timeout');
  await click(`${alert} button`);
  await gone(alert);
  await selectActivityFilter('all');
  await ready('.log-line');
  await check('loaded', { panel: '.task-workbench', hit: close },
    () => document.querySelectorAll('.log-line').length === 12, 'retry lost Activity rows');
});

await flow('reader', 'direct summary populated step', async check => {
  await load('duty&task=job0&tab=activity&round=2');
  const summary = button('Plan and result for Round 2');
  await ready(summary);
  await ready('.activity-empty');
  await check('direct', { panel: '.activity-controls', hit: [summary, close] },
    () => !!document.querySelector('[aria-label="Round 2 activity"]') && !document.querySelector('.log-line'), 'deep link lost R2 scope');
  await click(summary);
  await wait(() => document.querySelector('.activity-round-summary-result')?.innerText.includes('Checked'));
  await check('summary', { panel: '.activity-round-summary-panel', hit: summary },
    () => document.querySelector('[aria-label="Round 2 summary"]')?.innerText.includes('Checked') && !!document.querySelector('.activity-empty'),
    'no result when the selected round has zero attributed events');
  // A direct link has no canvas order. Open from the canvas to exercise stepping.
  await load('duty');
  await compare();
  await click('.round-matrix button >> nth=19');
  await ready('.log-line');
  await btn('Plan and result for Round 20');
  await wait(() => document.querySelector('.activity-round-summary-result')?.innerText.includes('Checked'));
  await check('populated', { panel: '.activity-round-summary-panel', hit: button('Next task') }, () =>
    !!document.querySelector('[aria-label="Round 20 summary"]') && document.querySelectorAll('.log-line').length === 180,
    'round content or events lost');
  // Step in-place; closing first would clear the URL and mask stale scope.
  await btn('Next task');
  await wait(() => new URLSearchParams(location.search).get('task') !== 'job0' && !!document.querySelector('.bench-split:not([inert])'));
  await check('step', { panel: '.task-workbench', hit: close }, () => {
    const params = new URLSearchParams(location.search);
    // Compact rows and canvas cards have different reading orders.
    const id = params.get('task');
    const active = document.querySelector('.task-workbench [role=tab][aria-selected=true]')?.innerText;
    const live = /^job[123]$/.test(id);
    return (live || ['held', 'queued'].includes(id)) && !params.has('round') &&
      params.get('tab') === (live ? 'activity' : null) && active?.includes(live ? 'Activity' : 'Overview') &&
      !document.querySelector('.task-activity-tab-pane[aria-label^=Round], .activity-round-summary-panel');
  }, 'next task inherited previous round or tab');
});
