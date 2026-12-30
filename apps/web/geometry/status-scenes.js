// Stress the real controls with long names and short, local-only Inbox pages.
await flow('status', 'files preview missing noOutput', async check => {
  await load('status');
  await openTask('job0', 'Overview');
  const first = '.output-files li:first-child';
  const preview = `${first} .task-section-link`;
  await ready('.bench-result .result-markdown');
  await act('focus', preview);
  await check('files', { panel: ['.output-files', '.bench-file'], hit: [preview, `${first} .bench-file`], text: '.bench-file small' }, () => {
    const file = document.querySelector('.bench-filename');
    return document.querySelectorAll('.bench-file').length === 14 && file.textContent.endsWith('.png') &&
      file.firstElementChild.clientWidth > 0 && file.firstElementChild.scrollWidth > file.firstElementChild.clientWidth &&
      file.closest('button').title.includes(file.textContent);
  }, 'missing files, clipped extension or missing full download name');
  await key('Enter');
  await wait(() => document.querySelector('.artifact-preview img')?.naturalWidth === 288);
  await check('preview', { panel: '.artifact-preview', hit: '.artifact-preview header button', focus: button('Close preview') }, () =>
    document.querySelector('.artifact-preview img').getBoundingClientRect().bottom <= innerHeight &&
    document.querySelector('.artifact-preview h2').textContent === document.querySelector('.bench-filename').textContent,
  'preview clipped the image or lost the full filename');
  await key('Escape');
  await wait(selector => document.activeElement.matches(selector), preview);
  await click('.output-files li:nth-child(3) .bench-file');
  await ready('.output-files [role=alert]');
  await act('focus', '.output-files [role=alert] button');
  await check('missing', { panel: ['.output-files', '.output-files [role=alert]'], hit: '.output-files [role=alert] button' }, () =>
    !!document.querySelector('.bench-file[data-unavailable]') && document.querySelectorAll('.bench-file').length === 14,
  'unavailable download lost its metadata');
  await load('status');
  await openTask('job1', 'Overview');
  await wait(() => document.querySelector('.bench-column')?.innerText.includes('No deliverable captured yet.'));
  await check('noOutput', { panel: '.bench-column', hit: close }, () => !document.querySelector('.bench-outputs'), 'invented empty deliverable');
});

await flow('status', 'confirm cancel readonly denied', async check => {
  await load('status');
  await openSettings('Admin access');
  const revoke = '.settings-row:first-child > button';
  await ready(revoke);
  await act('focus', revoke);
  await key('Enter');
  await ready('.settings-row-confirm');
  await check('confirm', { panel: ['.settings-rows', '.settings-row-confirm'], hit: '.settings-row-confirm button',
    focus: '.settings-row-confirm button:first-child', text: '.settings-row-description' });
  await key('Escape');
  await check('cancel', { panel: '.credential-tier', hit: revoke, focus: revoke });
  for (const sample of ['readonly', 'denied']) {
    await load(sample);
    await openSettings('Admin access');
    await ready(sample === 'denied' ? '.admin-access [role=alert]' : '.admin-access .settings-row');
    await check(sample, { panel: '.admin-access', hit: button('Close Admin access'), text: '.admin-access > [role=status]' }, () => {
      const denied = !!document.querySelector('.admin-access [role=alert]');
      return !document.querySelector('.admin-access form, .settings-row button') &&
        (denied ? !document.querySelector('.settings-row') : document.querySelectorAll('.settings-row').length === 4);
    }, 'writes exposed or restricted credentials visible');
  }
});

await flow('status', 'choices quickRetry lastPage', async check => {
  await load('status');
  await btn('Inbox');
  await ready('.inbox-row');
  for (const name of ['Notices', 'History', 'Pending Decisions', 'Shared Unread']) {
    await btn(name);
    await wait(label => {
      const rail = document.querySelector('.inbox-triage');
      const active = rail.querySelector('button[aria-pressed=true]');
      const r = active.getBoundingClientRect(), bounds = rail.getBoundingClientRect();
      return active.ariaLabel === label && r.left >= bounds.left && r.right <= bounds.right &&
        active.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    }, name);
  }
  // Toggling the last filter off must reveal All without a manual scroll.
  await btn('Shared Unread');
  await wait(() => document.activeElement.matches('.inbox-triage button:first-of-type[aria-pressed=true]'));
  const row = '.inbox-item:first-child .inbox-row';
  await click(row);
  await ready('.inbox-choice-btn');
  await key('2');
  await check('choices', { panel: [drawer, '.inbox-choice-btn'], hit: ['.inbox-triage button[aria-pressed=true]', '.inbox-decision-actions button'],
    focus: '.inbox-choice-btn input:checked' }, () => {
    const rail = document.querySelector('.inbox-triage');
    const filters = [...rail.querySelectorAll('button')];
    return filters.length === 5 && rail.scrollLeft === 0 && filters.every(b =>
      b.offsetTop === 0 && b.offsetHeight === rail.clientHeight && b.offsetHeight >= (innerWidth < 640 ? 48 : 32));
  }, 'Inbox filters must occupy one row and reveal the active filter');
  await click(row);
  await click('.inbox-item:first-child .inbox-quick-read');
  await ready('.inbox-marker-error');
  await check('quickRetry', { panel: '.inbox-marker-error', hit: '.inbox-marker-error button', focus: '.inbox-quick-read' });
  await click('.inbox-more');
  await gone('.inbox-more');
  await check('lastPage', { panel: '.inbox-list', focus: '.inbox-item:last-child .inbox-row', hit: '.inbox-item:last-child .inbox-row' }, () =>
    document.querySelectorAll('.inbox-row').length === 5 && document.querySelector('.inbox-triage [aria-label="Shared Unread"] [aria-hidden]').textContent === '5',
  'wrong final page or loaded unread count');
});
