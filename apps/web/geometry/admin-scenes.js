// Settings, document history and inline Worker tools, using only the in-memory client.

await flow('admin', 'picker blueprint schedule spaces access webhooks capabilities confirm cancel refused restricted', async check => {
  await load('admin');
  await click('.space-picker-trigger');
  await ready('.space-picker-menu');
  await key('End');
  await wait(() => document.activeElement.matches('.space-picker-option:last-child'));
  await key('ArrowUp');
  await wait(() => document.activeElement.matches('.space-picker-option:nth-last-child(2)'));
  await key('ArrowDown');
  await check('picker', { panel: '.space-picker-menu', hit: '.space-picker-option:focus-visible',
    focus: '.space-picker-option:last-child', text: '.space-picker-option-name' }, () =>
    document.querySelectorAll('.space-picker-option[data-active=true] [data-kind]').length === 3,
  'missing simultaneous pending, running or alert signals');
  await key('Escape');
  await wait(() => document.activeElement.matches('.space-picker-trigger'));
  await openSettings('Roles');
  await ready('.property-list');
  await check('blueprint', { panel: '.settings-detail', hit: button('Close Roles') }, () => {
    const list = document.querySelector('.settings-list');
    const constraints = document.querySelector('.settings-detail section .property-list');
    return (innerWidth > 768 || list.parentElement.clientHeight <= list.offsetHeight + 1) &&
      constraints.querySelectorAll('.hub-pill').length === 16 && constraints.firstElementChild.clientWidth === constraints.clientWidth;
  }, 'single Role left an empty rail or required capabilities used only half a row');
  for (const [scene, item, target] of [
    ['schedule', 'Schedules', '.schedule-ruler-track'], ['spaces', 'Spaces', '.settings-rows'],
    ['access', 'Admin access', '[aria-label="Issue CLI credential"]'], ['webhooks', 'Webhooks', '.webhook-body'],
    ['capabilities', 'Capabilities', '[data-capability]'],
  ]) {
    await chooseSetting(item);
    await ready(target);
    await check(scene, { panel: '.settings-workbench-pane', hit: '.settings-workbench-nav-item[aria-current], .settings-workbench-nav select',
      text: '.dialog-description' }, () => {
      const item = document.querySelector('.settings-workbench-nav-item[aria-current], .settings-workbench-nav select').getBoundingClientRect();
      const nav = document.querySelector('.settings-workbench-nav').getBoundingClientRect();
      return item.left >= nav.left - 1 && item.right <= nav.right + 1;
    }, 'current settings section clipped');
  }
  const row = '[data-capability]:last-child';
  const remove = `${row} button[aria-label^="Remove capability"]`;
  await click(remove);
  await check('confirm', { panel: '.settings-row-confirm', hit: '.settings-row-confirm button', focus: '.settings-row-confirm button:first-child' });
  await dismiss('.settings-row-confirm');
  await check('cancel', { panel: '.settings-rows', hit: remove, focus: remove });
  await click(remove);
  await click('.settings-row-confirm button >> nth=1');
  await ready(`${row} [role=alert]`);
  await check('refused', { panel: ['.settings-rows', row], text: `${row} [role=alert]`, hit: `${row} button` }, () =>
    !document.querySelector('.capability-add [aria-invalid=true]') && document.querySelectorAll('[data-capability]').length === 16,
  'removal refusal invalidated the add form or lost the row');
  await load('restricted');
  await openSettings('Capabilities');
  await ready('[data-capability]');
  await check('restricted', { panel: '.settings-rows', hit: button('Close Capabilities'), text: '.settings-row-description' }, () =>
    !document.querySelector('.capability-add, [data-capability] button') && !!document.querySelector('.dialog-body [role=status]'),
  'restricted capability catalog exposed writes or lost the explanation');
});

await flow('admin', 'effective discard resume revisions', async check => {
  await load('admin');
  await openSettings('Prompts');
  const scope = '[aria-label="Space prompts"] button:has([data-configured])';
  await ready(scope);
  await click(scope);
  await ready(editPrompt);
  await text('Effective preview');
  await ready('.prompts-preview-content section:nth-child(2) pre');
  await check('effective', { panel: ['.prompts-preview', '.prompts-preview-content', '.prompts-preview-name'],
    hit: [scope, editPrompt], text: '.prompts-preview-content section header' }, () =>
    [...document.querySelectorAll('.prompts-preview-content pre')].some(p => p.scrollWidth > p.clientWidth),
  'long code lost local scrolling');
  await click(editPrompt);
  await ready(promptEditor);
  await page.keyboard.insertText('Draft');
  await key('Escape');
  const warning = '.prompts-editor [role=alertdialog]';
  await ready(warning);
  await check('discard', { panel: warning, hit: `${warning} button`, focus: `${warning} button:first-child` }, () => {
    const box = document.querySelector('.prompts-confirm-actions').getBoundingClientRect();
    return box.bottom <= document.querySelector('.prompts-preview').getBoundingClientRect().bottom;
  }, 'discard actions clipped');
  await key('Escape');
  await check('resume', { panel: '.prompts-editor', hit: promptEditor, focus: promptEditor }, () =>
    document.querySelector('.prompts-editor-textarea').value.includes('Draft'), 'lost unsaved text');
  await load('admin');
  await openBoardMemory();
  await ready('.docs-reader pre');
  await btn('Revisions');
  await ready('.docs-diff');
  await click('.docs-revisions button >> nth=4');
  await check('revisions', { panel: ['.docs-pane', '.docs-revisions', '.docs-diff'], hit: '.docs-revisions button',
    text: '.docs-diff [data-change], .docs-revisions button' }, () =>
    document.querySelector('.docs-diff [data-change=removed]')?.textContent.includes('997') &&
    document.querySelector('.docs-diff [data-change=added]')?.textContent.includes('Ready for review'),
  'comparison missing oldest or current text');
});

await flow('admin', 'edit return pairing short', async check => {
  await load('admin');
  await openSettings('Manage workers');
  const edit = '.worker-edit-action';
  await ready(edit);
  await click(edit);
  await check('edit', { panel: '.worker-inline-panel', hit: ['.worker-edit-form input', '.worker-edit-actions button'], focus: '.worker-edit-form input' });
  await key('Escape');
  await check('return', { panel: '.fleet-main', hit: edit, focus: edit });
  await text('Pair worker');
  await ready('.pairing-controls');
  await click('.pairing-controls [role=group] button >> nth=1');
  await key('ArrowDown');
  await key('Escape');
  await gone('.pairing-card');
  await check('pairing', { panel: '.fleet-main', hit: '.fleet-rail header .button', focus: '.fleet-rail header .button' }, () =>
    document.querySelector('.fleet-name h2').innerText.includes('compute-01'), 'pairing navigation changed hidden Worker');
  const resize = height => page.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: zoom, mobile: false });
  try {
    await resize(390);
    await text('Pair worker');
    await ready('.pairing-controls');
    await page.snapshot();
    await page.fill('.pairing-controls input[type=number]', '0');
    await key('Enter');
    await ready('.pairing-controls [role=alert]');
    await check('short', { panel: '.worker-pair-panel', hit: '.pairing-action button', text: '.pairing-controls [role=alert]' }, () =>
      document.querySelector('.pairing-action').getBoundingClientRect().bottom <= document.querySelector('.bench').getBoundingClientRect().bottom,
    'short pairing form clipped after validation');
  } finally { await resize(height); }
});
