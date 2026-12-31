// Node-side suite manifest, matrix planning and result validation.
// The browser fragments read the same manifest through `options.manifest`.

export const WIDTHS = [1920, 1440, 768, 390];
export const THEMES = ['light', 'dark'];
export const ZOOM_RATIOS = [0.9, 1.1, 1.25];
export const LONG_GROUP = 'long';

export const GROUPS = [
  { name: 'home', scenes: ['topology', 'active', 'indicators', 'handoff', 'history', 'attention'] },
  { name: 'lanes', scenes: ['worker', 'staging', 'timeline', 'cursor', 'hover', 'backTab', 'fleet'] },
  { name: 'metrics', scenes: ['open', 'wall', 'rounds', 'rework', 'efficiency', 'capacity', 'return'] },
  { name: 'settings', scenes: ['disconnect', 'roles', 'tags', 'prompt', 'draft'] },
  { name: 'chat', scenes: ['handoffs', 'chat', 'phone', 'return', 'reducedMotion', 'reducedTask'] },
  { name: 'documents', scenes: ['board', 'outline', 'diff', 'doc768'] },
  { name: 'inbox', scenes: ['inbox', 'folded', 'pending', 'receipt'] },
  { name: 'motion', scenes: ['view', 'filter'] },
  { name: 'task', scenes: ['overview', 'rounds', 'artifact', 'stream', 'waterfall', 'trace'] },
  { name: 'previews', scenes: ['svg', 'markdown', 'json', 'sandbox', 'return'] },
  { name: 'relations', scenes: ['graph', 'edge', 'isolated'] },
  { name: 'density', scenes: ['base', 'reading', 'expanded', 'middle', 'reduced', 'dense'] },
  { name: 'map', scenes: ['locate'] },
  { name: 'workers', scenes: ['collapse', 'jump'] },
  { name: 'spans', scenes: ['directory', 'zoom', 'crossPage', 'lastSpan'] },
  { name: 'extremes', scenes: ['spaceNames', 'singleRound', 'twentyRounds', 'missingRound'] },
  { name: 'interrupt', scenes: ['escapeTab', 'reducedEscape', 'drawerSwap'] },
  { name: 'duty', scenes: ['roundWindow', 'nextTask', 'returnInbox'] },
  { name: 'scope', scenes: ['location', 'edgeCursor', 'workerReset', 'chatReset'] },
  { name: 'filtered', scenes: ['mapFilter', 'mapDrag'] },
  { name: 'micro', scenes: ['escapeReset', 'searchReset', 'clearQuery', 'escLayers', 'copyDenied', 'copyFeedback', 'returnCurrent', 'copyResult', 'copyStream'] },
  { name: 'long', scenes: ['groupTitle', 'toolName', 'resultTable', 'rawJson', 'longChat', 'boardScroll', 'tableEnd', 'diffLine'] },
  { name: 'restore', scenes: ['connecting', 'timeout', 'signIn'] },
  { name: 'empty', scenes: ['tasks', 'fleet', 'inbox', 'chat'] },
  { name: 'access', scenes: ['offline', 'readOnly', 'restricted', 'retry', 'loaded'] },
  { name: 'reader', scenes: ['direct', 'summary', 'populated', 'step'] },
  { name: 'status', scenes: ['files', 'preview', 'missing', 'noOutput', 'confirm', 'cancel', 'readonly', 'denied', 'choices', 'quickRetry', 'lastPage'] },
  { name: 'admin', scenes: [
    'picker', 'blueprint', 'schedule', 'spaces', 'access', 'webhooks', 'capabilities', 'confirm', 'cancel', 'refused', 'restricted',
    'effective', 'discard', 'resume', 'revisions', 'edit', 'return', 'pairing', 'short',
  ] },
];

// Concatenated in this order inside the Ego session. Runtime and actions first,
// then the flow files in their manifest order.
export const SCRIPT_FILES = [
  'harness.js',
  'actions.js',
  'shell-scenes.js',
  'task-scenes.js',
  'inspection.js',
  'reader-scenes.js',
  'resilience.js',
  'status-scenes.js',
  'admin-scenes.js',
];

export const GROUP_NAMES = GROUPS.map(group => group.name);

export function helpText() {
  return `npm run test:geometry [-- --width 1920|1440|768|390 --zoom .9|1.1|1.25 --theme light|dark --group NAME]
--zoom models the effective CSS viewport and DPR, not browser chrome or pinch zoom.
Requires installed Web dependencies, Ego Lite and ego-browser on PATH.
Reuses the 127.0.0.1:5192 Vite preview or starts a temporary one. No Hub required.
Unfiltered runs also repeat the long-text group at 90%, 110% and 125% on 1440px.
Runs all groups unless filtered: ${GROUP_NAMES.join(', ')}.
Exit 0: passed; 1: scenario failed or blocked; 2: invalid arguments or environment.`;
}

export function groupDefinition(name) {
  return GROUPS.find(group => group.name === name);
}

export function expectedResult(run) {
  const groups = run.group ? [groupDefinition(run.group)] : GROUPS;
  return {
    groups: Object.fromEntries(groups.map(group => [group.name, group.scenes])),
    total: groups.reduce((sum, group) => sum + group.scenes.length, 0),
  };
}

export function resolvePlan(values) {
  if (values.group != null && !GROUP_NAMES.includes(values.group)) throw new Error('Unknown --group. See --help.');
  const zoom = values.zoom ? Number(values.zoom) : 1;
  if (!Number.isFinite(zoom) || zoom < .5 || zoom > 2) throw new Error('Expected --zoom between .5 and 2');
  const widths = WIDTHS.filter(width => !values.width || String(width) === values.width);
  const themes = THEMES.filter(theme => !values.theme || theme === values.theme);
  if (!widths.length || !themes.length) throw new Error('Expected --width 1920|1440|768|390 and --theme light|dark');
  const runs = widths.flatMap(width => themes.map(theme => ({ width, theme, zoom, group: values.group })));
  if (!values.group && !values.width && !values.theme && !values.zoom) {
    for (const ratio of ZOOM_RATIOS) {
      for (const theme of themes) runs.push({ width: 1440, theme, zoom: ratio, group: LONG_GROUP });
    }
  }
  return { widths, themes, zoom, runs };
}

export function formatRunLabel(run) {
  return `${run.width}/${run.theme}${run.zoom === 1 ? '' : ` @${Number((run.zoom * 100).toFixed(2))}%`}`;
}

function describeScenesDiff(name, expected, actual) {
  const missing = expected.filter(scene => !actual.includes(scene));
  const extra = actual.filter(scene => !expected.includes(scene));
  const parts = [];
  if (missing.length) parts.push(`missing ${missing.join(', ')}`);
  if (extra.length) parts.push(`unexpected ${extra.join(', ')}`);
  if (!parts.length && expected.join(' ') !== actual.join(' ')) parts.push(`order expected ${expected.join(', ')}; got ${actual.join(', ')}`);
  return `${name}: ${parts.join('; ')}`;
}

// Validate both the aggregate count and every selected group's scenario order.
// A broken flow manifest is an environment error (exit 2), not a scenario failure.
export function validateRunResult(run, result, label) {
  if (!result || typeof result !== 'object') throw new Error(`${label} incomplete scenario manifest: missing result`);
  const expected = expectedResult(run);
  if (!result.groups) {
    if (result.total !== expected.total) throw new Error(`${label} incomplete scenario manifest: ${result.total}`);
    return result;
  }
  const problems = [];
  if (!result.total) throw new Error(`${label} incomplete scenario manifest: ${result.total}`);
  if (result.total !== expected.total) problems.push(`total ${result.total} != ${expected.total}`);
  const actualGroups = result.groups;
  for (const [name, scenes] of Object.entries(expected.groups)) {
    const actual = actualGroups[name]?.scenes;
    if (!Array.isArray(actual)) problems.push(`${name}: missing group`);
    else if (actual.join(' ') !== scenes.join(' ')) problems.push(describeScenesDiff(name, scenes, actual));
  }
  for (const name of Object.keys(actualGroups)) {
    if (!(name in expected.groups)) problems.push(`${name}: unexpected group`);
  }
  if (problems.length) throw new Error(`${label} incomplete scenario manifest: ${result.total}/${expected.total} (${problems.join('; ')})`);
  return result;
}
