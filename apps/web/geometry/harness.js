// Executed inside ego-browser nodejs; options is supplied by run.mjs.
// Runtime context, page settling, result accounting and failure diagnostics.
const { theme, group, url, space, zoom = 1 } = options;
// Page-scale emulation is pinch zoom: it does not exercise layout breakpoints.
// Model desktop zoom via its CSS viewport and DPR, without changing user settings.
const width = Math.round(options.width / zoom);
const height = Math.round((options.width === 390 ? 844 : 900) / zoom);
const task = options.create ? await createTaskSpace(space) : await useTaskSpace(space);
const page = task.page('p1');
const compact = width < 840;
const phone = width <= 640;
const result = { total: 0, passed: 0, checks: 0, errors: [], groups: {} };
const media = reduce => page.cdp('Emulation.setEmulatedMedia', { features: [
  { name: 'prefers-color-scheme', value: theme },
  { name: 'prefers-reduced-motion', value: reduce ? 'reduce' : 'no-preference' },
] });
await page.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: zoom, mobile: false });
await page.cdp('Page.bringToFront');
await media(false);
const frames = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))));
async function settle() {
  await frames();
  await page.evaluate(async () => {
    await document.fonts.ready;
    // A lazy reader can replace a transitioning child. Re-query the live
    // animations rather than retaining a detached Animation.finished promise.
    const until = performance.now() + 900;
    while (document.getAnimations().some(a => a.playState === 'running' && a.effect.getComputedTiming().endTime < 800)) {
      if (performance.now() > until) throw new Error('short transition did not settle');
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  });
  await frames();
}
const wait = (fn, arg) => page.waitForFunction(fn, arg, { timeout: 4000 });
async function visible(selector, present) {
  try {
    await wait(([sel, expected]) => !!document.querySelector(sel) === expected, [selector, present]);
  } catch (error) {
    throw new Error(`${selector} expected ${present ? 'present' : 'absent'}: ${error.message}`);
  }
}
const ready = s => visible(s, true);
const gone = s => visible(s, false);

// A failed prerequisite blocks the remainder of that flow, not the other flows.
// Count blocked steps as failures, never silently shrink the denominator.
function sceneLabel(name, scene) {
  const dpr = Number(zoom.toFixed(4));
  return `${name}/${scene} [viewport ${width}x${height} CSS px (requested width ${options.width}px, DPR ${dpr}), theme ${theme}]`;
}
function selectorSummary(spec) {
  const keys = ['shell', 'panel', 'hit', 'text', 'icons', 'typography', 'motion', 'focus'];
  const parts = [];
  for (const key of keys) {
    if (spec[key] == null) continue;
    const values = [spec[key]].flat().filter(value => typeof value === 'string');
    if (values.length) parts.push(`${key}=${values.join(' | ')}`);
  }
  if (typeof spec.cards === 'number') parts.push(`cards=${spec.cards}`);
  if (spec.visibleRows) parts.push(`visibleRows=${spec.visibleRows.selector} (min ${spec.visibleRows.min})`);
  return parts.join(', ');
}
async function flow(name, names, run) {
  if (group && group !== name) return;
  const pending = names.split(' ');
  const groupResult = result.groups[name] ??= { total: 0, passed: 0, checks: 0, errors: 0, scenes: [] };
  groupResult.total += pending.length;
  groupResult.scenes.push(...pending);
  result.total += pending.length;
  let lastPassed = false;
  let lastScene = null;
  let currentSpec = null;
  async function check(scene, spec, expect, detail) {
    if (scene !== pending[0]) throw new Error(`unexpected scene ${scene} in ${name}; expected ${pending[0] ?? '(none)'}`);
    lastScene = scene;
    currentSpec = spec;
    await settle();
    const audit = await page.evaluate(args => window.audit(args), { width, height, theme, ...spec });
    if (expect) {
      audit.checks++;
      if (!await page.evaluate(expect)) {
        const selectors = selectorSummary(spec);
        audit.errors.push(`expectation failed: ${detail ?? 'assertion returned false'}${selectors ? ` [${selectors}]` : ''}`);
      }
    }
    result.checks += audit.checks;
    groupResult.checks += audit.checks;
    if (audit.errors.length) {
      for (const error of audit.errors) result.errors.push(`${sceneLabel(name, scene)} ${error}`);
      groupResult.errors += audit.errors.length;
      lastPassed = false;
    } else {
      result.passed++;
      groupResult.passed++;
      lastPassed = true;
    }
    pending.shift();
    currentSpec = null;
  }
  try {
    await run(check);
    if (pending.length) throw new Error(`missing check for ${pending[0]}`);
  } catch (error) {
    if (/user.control|take.over|ownership|Unexpected preview|closed|disconnected/i.test(error.message)) throw error;
    const faults = await page.evaluate(() => [...new Set(window.faults)].slice(0, 3));
    const hadPending = pending.length > 0;
    const failedScene = hadPending ? pending.shift() : (lastScene ? `${lastScene} (cleanup)` : 'cleanup');
    if (!hadPending && lastPassed) {
      result.passed--;
      groupResult.passed--;
    }
    groupResult.errors++;
    const selectors = currentSpec ? selectorSummary(currentSpec) : '';
    const blocked = pending.length ? `; blocked: ${pending.join(', ')}` : '';
    const faultText = faults.length ? `; window faults: ${faults.join('; ')}` : '';
    result.errors.push(`${sceneLabel(name, failedScene)} flow failed: ${error.message || error.name || String(error)}${selectors ? ` [${selectors}]` : ''}${faultText}${blocked}`);
  }
}
