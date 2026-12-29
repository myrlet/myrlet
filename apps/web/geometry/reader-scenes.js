// Reader flows: activity micro-interactions and long-content containment.

await flow('micro', 'escapeReset searchReset clearQuery escLayers copyDenied copyFeedback returnCurrent copyResult copyStream', async check => {
  await load('duty');
  await click(card('job0'));
  await selectActivityFilter('tools');
  await btn('Search Activity');
  await ready(activitySearchInput);
  const search = async () => {
    await page.snapshot();
    await page.fill(activitySearchInput, 'read 1121');
    await wait(() => document.querySelectorAll('.log-line').length === 1);
  };
  await search();
  await key('Tab');
  await wait(() => document.activeElement.ariaLabel === 'Reset Activity search and filter');
  await key('Escape');
  await check('escapeReset', { panel: '.activity-search-full', hit: activitySearchInput, focus: activitySearchInput }, () =>
    !document.activeElement.value && document.querySelector('select[aria-label="Filter Activity"]').value === 'tools',
    'Escape on Reset closed the reader or cleared the filter');
  await search();
  await btn('Reset Activity search and filter');
  await check('searchReset', { panel: '.activity-search-full', hit: activitySearchInput, focus: activitySearchInput },
    () => document.querySelector('select[aria-label="Filter Activity"]').value === 'all' &&
      !document.activeElement.value && document.querySelectorAll('.log-line').length === 180, 'combined reset failed');
  await search();
  await key('Escape');
  await check('clearQuery', { panel: '.activity-search-full', hit: activitySearchInput, focus: activitySearchInput },
    () => !document.activeElement.value && document.querySelectorAll('.log-line').length === 180, 'first Escape should clear only');
  await key('Escape');
  await check('escLayers', { panel: '.task-workbench', hit: close, focus: button('Search Activity') },
    () => !document.querySelector('.activity-search-full'), 'second Escape should close search');
  await click(waterfallToggle);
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
  await check('returnCurrent', { panel: stage, hit: card('job0'), focus: card('job0') });
  await click(card('job0'));
  await click(overviewTab);
  await ready('.bench-result .bench-copy');
  await btn('Copy Task ID');
  await wait(() => window.lastCopy === 'job0');
  await click('.bench-result .bench-copy');
  await check('copyResult', { panel: '.bench-result', hit: close },
    () => window.lastCopy === 'Platform checks passed.' && document.querySelector('.toast-stack').innerText.includes('Copied Task Result'),
    'wrong result or missing feedback');
  await click(activityTab);
  await selectActivityFilter('all');
  await btn('Search Activity');
  await ready(activitySearchInput);
  await search();
  await click('.log-line');
  await ready('.activity-io-copy');
  await click('.activity-io-copy[aria-label="Copy input"]');
  await check('copyStream', { panel: '.toast-stack', hit: '.toast-dismiss' }, () =>
    window.lastCopy === 'sample 1120' && document.querySelector('.toast-stack').innerText.includes('Copied Tool input') &&
    !document.querySelector('.activity-io-copy').innerText.includes('Copied'), 'stream payload or notice changed');
});

await flow('long', 'groupTitle toolName resultTable rawJson longChat boardScroll tableEnd diffLine', async check => {
  await load('long');
  await check('groupTitle', { panel: stage, cards: 6, hit: card('job0') }, () => {
    const name = document.querySelector('[data-task-id=job0] :is(.triage-title,.atlas-compact-title)');
    if (!(name?.title.length > 900 && name.title.includes('核对🧑‍💻'))) return false;
    if (document.querySelector('.atlas-compact-list')) return true;
    const title = document.querySelector('.atlas-group-title');
    const box = title.getBoundingClientRect();
    const head = title.parentElement.getBoundingClientRect();
    return title.title === name.title && box.top >= head.top - 1 && box.bottom <= head.bottom + 1;
  }, 'long group label covers neighboring cards or missing full title');
  await click(card('job0'));
  await selectActivityFilter('all');
  await click(waterfallToggle);
  await ready('.activity-wf-block');
  await check('toolName', { panel: ['.activity-waterfall', '.activity-wf-inspector-head', '.activity-wf-block'], hit: close }, () => {
    const name = document.querySelector('.activity-wf-inspector-head strong');
    return name.title.length > 200 && name.title === name.textContent && name.getBoundingClientRect().height <= 3 * parseFloat(getComputedStyle(name).lineHeight) + 1 &&
      document.querySelector('.activity-wf-block pre').innerText.includes('parameter_');
  }, 'inspector name unbounded or long parameter missing');
  await click(overviewTab);
  await ready('.bench-result table');
  await check('resultTable', {
    panel: ['.bench-result', '.bench-result .result-table-scroll:first-of-type', '.bench-result pre', '.output-files'],
    hit: close, typography: '.bench-file small',
  }, () => {
    const title = document.querySelector('.bench-context h2');
    const wide = document.querySelector('.bench-result .result-wide-table').parentElement;
    const file = document.querySelector('.bench-file span');
    return title.title.length > 900 && document.querySelector('.bench-result td').textContent.length === 640 &&
      wide.querySelectorAll('td').length === 16 &&
      (wide.scrollWidth <= wide.clientWidth + 1 || (wide.tabIndex === 0 && getComputedStyle(wide).overflowX === 'auto')) &&
      document.querySelector('.bench-result pre code').textContent.trim().length === 4096 &&
      new TextEncoder().encode(file.textContent).length === 255 && file.clientWidth > 0 && file.closest('button').title.includes(file.textContent) &&
      document.querySelector('.bench-facts').getBoundingClientRect().bottom <= document.querySelector('.bench-split').getBoundingClientRect().bottom;
  }, 'missing task facts, table cells, code or full artifact name');
  await btn('Task actions');
  await text('Inspect raw JSON');
  await ready('.json-tree');
  await page.evaluate(() => {
    const key = [...document.querySelectorAll('.json-key')].find(el => el.textContent.length > 640);
    key?.scrollIntoView({ block: 'center', inline: 'nearest' });
  });
  await check('rawJson', { panel: ['.task-sheet', '.json-tree'], hit: [button('Close Raw JSON'), '.json-controls button'] }, () => {
    const leaf = [...document.querySelectorAll('.json-string')].find(el => el.textContent.includes('deep-leaf'));
    const key = [...document.querySelectorAll('.json-key')].find(el => el.textContent.length > 640);
    return leaf?.clientWidth >= document.querySelector('.json-tree').clientWidth / 4 &&
      leaf.scrollWidth <= leaf.clientWidth + 1 && key && key.scrollWidth <= key.clientWidth + 1;
  }, 'deep JSON value squeezed or long key missing');
  await dismiss('.task-sheet');
  await key('Escape');
  await gone('.task-workbench');
  await openSpaceChat();
  await ready('.chat-toggle');
  await click('.chat-toggle');
  await check('longChat', { panel: [drawer, '.chat-prose'], hit: close },
    () => !!document.querySelector('.chat-toggle[aria-expanded=true]') && document.querySelector('.chat-feed').innerText.includes('example.invalid'),
    'long message not expandable');
  await key('Escape');
  await gone(drawer);
  if (width <= 768) await page.evaluate(() => {
    const observer = new MutationObserver(() => {
      const panel = document.querySelector('.workspace-page.docs-pane');
      if (!panel) return;
      observer.disconnect();
      const root = document.querySelector('.workspace-root');
      window.documentEntryWidth = root.scrollWidth;
      window.documentEntryLeft = panel.getBoundingClientRect().left;
    });
    observer.observe(document.querySelector('.workspace-stage'), { childList: true, subtree: true });
  });
  await openBoardMemory();
  await ready('.docs-reader table');
  await check('boardScroll', { panel: ['.docs-pane', '.docs-reader'], hit: [button('Revisions'), button('Back')] }, () => {
    const pane = document.querySelector('.docs-pane');
    if (pane.scrollHeight > pane.clientHeight + 1) return false;
    const scroll = document.querySelector('.docs-reader .result-table-scroll');
    if (innerWidth <= 768 && !(window.documentEntryWidth <= innerWidth + 1 && Math.abs(window.documentEntryLeft) <= 1)) return false;
    const wide = document.querySelector('.docs-reader .result-wide-table').parentElement;
    const code = document.querySelector('.docs-reader pre');
    return scroll.querySelectorAll('td').length === 2 && (scroll.scrollWidth <= scroll.clientWidth + 1 || getComputedStyle(scroll).overflowX === 'auto') &&
      code.scrollWidth > code.clientWidth && getComputedStyle(code).overflowX === 'auto' &&
      (innerWidth <= 480
        ? wide.scrollWidth <= wide.clientWidth + 1 && getComputedStyle(wide.querySelector('td[data-column]')).display === 'grid'
        : getComputedStyle(wide.querySelector('table')).display === 'table' &&
          (wide.scrollWidth <= wide.clientWidth + 2 || (wide.tabIndex === 0 && getComputedStyle(wide).overflowX === 'auto')));
  }, 'document overflow during entry or missing cards or local scroll');
  if (width <= 480) await text('Show table');
  const tablePort = '.docs-reader .result-table-scroll:has(.result-wide-table)';
  await ready(`${tablePort}[data-scroll-end=false]`);
  await act('focus', tablePort);
  await page.evaluate(() => {
    const port = document.querySelector('.docs-reader .result-wide-table').parentElement;
    port.scrollLeft = port.scrollWidth;
  });
  await check('tableEnd', { panel: ['.docs-pane', '.docs-reader'], hit: button('Revisions'), focus: tablePort }, () => {
    const port = document.activeElement;
    const last = port.querySelector('td:last-child');
    return port.scrollLeft > 0 && port.dataset.scrollEnd === 'true' && getComputedStyle(port).overflowX === 'auto' &&
      last.dataset.column === '平台 16' && last.getBoundingClientRect().right <= port.getBoundingClientRect().right;
  }, 'last Board column not reachable by local scrolling');
  await btn('Revisions');
  await ready('.docs-diff');
  await check('diffLine', { panel: ['.docs-pane', '.docs-diff', '.docs-diff [data-change]'], hit: button('Back') }, () =>
    [...document.querySelectorAll('.docs-diff [data-change=added]')].some(line => /\S{4096}/.test(line.textContent)),
    'unbroken code line missing from revision diff');
});
