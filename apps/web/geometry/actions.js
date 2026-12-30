// Shared page actions and selectors used by every geometry flow file.
const button = name => `button[aria-label="${name}"]`;
const key = async name => { await page.keyboard.press(name); await frames(); };
async function act(action, selector) {
  await page.snapshot();
  await page[action](selector, { timeout: 4000 });
  await frames();
}
const click = selector => act('click', selector);
const btn = name => click(button(name));
const text = name => click(`text="${name}"`);
const card = id => compact ? `[data-task-id="${id}"] .atlas-compact-select` : `.atlas-node[data-task-id="${id}"] .triage-open`;
const stage = compact ? '.atlas-compact-list' : '.atlas-stage';
const close = button('Close workbench');
const selected = '.activity-wf-row[aria-selected=true]';
const drawer = '.workspace-drawer';
const activityFilter = 'select[aria-label="Filter Activity"]';
const activitySearchInput = '.activity-search-input';
const activityTab = '[role=tab]:has-text("Activity")';
const overviewTab = '[role=tab]:has-text("Overview")';
const waterfallToggle = 'button[title="Switch to Waterfall timeline view"]';
const promptEditor = '.prompts-editor-textarea';
const editPrompt = 'button[title="Edit Prompt"]';

async function load(sample = 'desk') {
  await page.goto(`${url}?space=general&sample=${sample}&view=${sample === 'workers' ? 'list&group=worker' : 'topology'}`);
  if (await page.title() !== 'Myrlet geometry fixture') throw new Error('Unexpected preview, stopping');
  const metrics = await page.evaluate(() => [innerWidth, innerHeight, devicePixelRatio]);
  if (metrics[0] !== width || metrics[1] !== height || Math.abs(metrics[2] - zoom) > .001) {
    throw new Error(`Expected ${width}x${height} at DPR ${zoom}; got ${metrics}`);
  }
  await page.snapshot();
  const surfaces = { cold: '.session-restoring', empty: '.atlas-empty', trace: '.span-directory', workers: '.fleet-fold' };
  if (sample === 'workers') await openSlots();
  await ready(surfaces[sample] ?? '.atlas-node');
  // A direct Task link already owns focus; its underlying canvas is inert.
  if (compact && !surfaces[sample] && !sample.includes('&task=')) {
    await btn('Compact list');
    await ready('.atlas-compact-row');
  }
  await settle();
}

async function dismiss(selector) {
  await key('Escape');
  await gone(selector);
}
async function openSurface(name, item, selector) {
  if (phone) {
    await btn('Settings');
    await ready('.browser-preferences');
    await click(`.browser-preferences button:has-text("${item}")`);
  } else await btn(name);
  await ready(selector);
  await settle();
}
const openSpaceChat = () => openSurface('Space Chat', 'Space Chat', drawer);
const openBoardMemory = () => openSurface('Board and Memory', 'Board & Memory', '.workspace-page.docs-pane[role="region"]');
async function chooseSetting(item) {
  if (width > 768) return click(`role:button[name="${item}"]`);
  await page.snapshot();
  await page.selectOption('.settings-workbench-nav select', { label: item });
  await frames();
}
async function openSettings(item) {
  await btn('Settings');
  await ready('.browser-preferences');
  await chooseSetting(item);
}
async function openSlots() {
  await ready('.grouped-toolbar');
  await click('.grouped-toolbar button:has-text("Worker")');
  await btn('Slots and timeline');
}
async function openTask(id, tab) {
  await click(card(id));
  await ready('.task-workbench');
  if (tab) await click(`[role=tab]:has-text("${tab}")`);
}
async function chooseSpace(name) {
  await click('.space-picker-trigger');
  await ready('.space-picker-option');
  await click(`.space-picker-option:has-text("${name}")`);
  await gone('.space-picker-menu');
  // A Space switch remounts the canvas and resets local reading mode.
  if (compact && await page.evaluate(() => !!document.querySelector('.atlas-world'))) await btn('Compact list');
  await settle();
}
async function compare() {
  await openTask('job0', 'Overview');
  await ready('.round-compare-panel');
  await click('.round-compare-panel summary');
  await ready('.round-compare-panel[open]');
}
async function selectActivityFilter(value = 'all') {
  await ready(activityFilter);
  await page.snapshot();
  await page.selectOption(activityFilter, value);
}
