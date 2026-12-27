// Browser measurements on the actual painted surfaces, not snapshots of class names.
const context = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
function rgba(css) {
  context.clearRect(0, 0, 1, 1);
  context.fillStyle = css;
  context.fillRect(0, 0, 1, 1);
  return context.getImageData(0, 0, 1, 1).data;
}
function over(color, base) {
  const [r, g, b, alpha] = rgba(color);
  return [r, g, b].map((v, i) => (v * alpha + base[i] * (255 - alpha)) / 255);
}
function luminance(rgb) {
  const [r, g, b] = rgb.map(c => c / 255).map(v => v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4);
  return r * .2126 + g * .7152 + b * .0722;
}
// Sample only solid-backed labels/icons. Compose translucent fills through ancestors.
function contrast(node) {
  const ancestors = [];
  for (let el = node; el; el = el.parentElement) ancestors.unshift(getComputedStyle(el));
  const bg = ancestors.reduce((base, style) => over(style.backgroundColor, base), [255, 255, 255]);
  const a = luminance(bg);
  const b = luminance(over(getComputedStyle(node).color, bg));
  return (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
}

const rect = el => el.getBoundingClientRect();
const label = el => el?.ariaLabel || el?.className?.toString() || el?.tagName || 'outside viewport';
const all = selector => [...document.querySelectorAll(selector)];
const one = selector => document.querySelector(selector);
const show = box => [box.x, box.y, box.width, box.height].map(Math.round).join(',');

export function audit({ width, theme, shell = '.workspace-root', panel, hit, text, icons, cards, axis, motion, focus, stableY, visibleRows, drag, typography }) {
  const errors = [];
  let checks = 0;
  function check(pass, selector, reason) {
    checks++;
    if (!pass) errors.push(`${selector}: ${reason}`);
  }
  function required(selector) {
    const nodes = all(selector);
    check(nodes.length, selector, 'missing');
    return nodes;
  }
  check(!window.faults.length, 'window', [...new Set(window.faults)].join('; '));
  check(innerWidth === width && document.documentElement.dataset.theme === theme, 'html', `got ${innerWidth}/${document.documentElement.dataset.theme}`);
  check(!performance.getEntriesByType('resource').some(e => new URL(e.name).pathname.startsWith('/v1/')), 'network', 'Hub request');
  for (const selector of ['html', 'body', '#root', shell, ...[panel].flat()]) {
    for (const el of required(selector)) {
      const box = rect(el);
      check(box.width && box.height && box.left >= -1 && box.right <= width + 1, selector, `viewport bounds [${show(box)}]`);
      // The zoomed world intentionally extends past its clipping stage.
      if (selector === '.atlas-stage') check(getComputedStyle(el).overflowX === 'clip', selector, 'canvas lost clipping');
      else check(el.scrollWidth <= el.clientWidth + 1, selector, `overflow ${el.scrollWidth} > ${el.clientWidth}px`);
    }
  }
  for (const selector of [hit].flat()) {
    for (const el of required(selector)) {
      const box = rect(el);
      const x = box.left + box.width / 2, y = box.top + box.height / 2;
      const target = document.elementFromPoint(x, y);
      const name = `${selector} (${label(el)})`;
      check(box.width >= 24 && box.height >= 24, name, `target <24px [${show(box)}]`);
      check(el.contains(target), name, `center covered by ${label(target)} [${show(box)}]`);
    }
  }
  for (const [selector, ratio] of [[text, 4.5], [icons, 3]]) {
    if (!selector) continue;
    for (const el of required(selector)) {
      const value = contrast(el);
      check(rect(el).width && value >= ratio, `${selector} (${label(el)})`, `contrast ${value.toFixed(2)} < ${ratio}:1 or hidden`);
    }
  }
  if (cards) {
    const compact = width < 840;
    const nodes = required(compact ? '.atlas-compact-row' : '.atlas-node');
    if (typeof cards === 'number') check(nodes.length === cards, 'cards', `${nodes.length} != ${cards}`);
    for (const node of nodes) {
      const box = rect(node);
      for (const selector of compact ? ['.atlas-compact-title', '.compact-references'] : ['.triage-title', '.triage-footer']) {
        const child = node.querySelector(selector);
        const b = child && rect(child);
        check(b && b.height && b.width && b.top >= box.top - 1 && b.bottom <= box.bottom + 1 &&
          b.left >= box.left - 1 && b.right <= box.right + 1, `${node.dataset.taskId} ${selector}`,
          `${b ? show(b) : 'missing'} clipped by card [${show(box)}]`);
      }
    }
  }
  if (visibleRows) {
    const { selector, min } = visibleRows;
    const bottom = rect(one('.bench-split')).bottom;
    const count = required(selector).filter(el => {
      const b = rect(el);
      return b.bottom <= bottom && el.contains(document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2));
    }).length;
    check(count >= min, selector, `${count} complete rows in reader, expected at least ${min}`);
  }
  if (drag) {
    const moved = rect(one('.atlas-minimap-viewport')).left - drag.left;
    check(Math.abs(moved - drag.distance) <= 1, '.atlas-minimap-viewport', `moved ${moved}px for ${drag.distance}px drag`);
  }
  if (typography) {
    for (const el of required(typography)) {
      const style = getComputedStyle(el);
      check(style.fontVariantNumeric.includes('tabular-nums'), `${typography} (${label(el)})`, 'numeric column is not tabular-nums');
      check(el.scrollWidth <= el.clientWidth + 1, `${typography} (${label(el)})`, `text overflows ${el.scrollWidth - el.clientWidth}px`);
    }
  }
  if (stableY) {
    const tracks = required('.timeline-track');
    check(tracks.length === stableY.length, '.timeline-track', 'track count changed while scrubbing');
    tracks.forEach((el, i) => check(Math.abs(rect(el).top - stableY[i]) <= 1, `.timeline-track[${i}]`,
      `track moved from ${stableY[i]} to ${rect(el).top}`));
  }
  if (axis) {
    const wave = rect(one('.timeline-scrub'));
    for (const el of required('.timeline-axis > div, .timeline-track, .timeline-crosshair > span')) {
      const b = rect(el);
      check(Math.abs(b.left - wave.left) <= 1 && Math.abs(b.right - wave.right) <= 1, label(el), `track ${show(b)} vs wave ${show(wave)}`);
    }
    const cursor = rect(one('.timeline-crosshair'));
    check(cursor.top >= wave.top - 1 && cursor.bottom <= wave.bottom + 1, '.timeline-crosshair', 'cursor covers labels');
    const fraction = one('.timeline-scrub input').valueAsNumber / 1000;
    for (const el of required('.timeline-crosshair > span, .timeline-track')) {
      const guide = getComputedStyle(el, '::after');
      const error = Math.abs(parseFloat(guide.left) - Math.min(rect(el).width - 1, fraction * rect(el).width));
      check(guide.content !== 'none' && error <= 1, label(el), `guide drift ${error}px`);
    }
    const lanes = required('.lane-reading');
    const running = lanes.filter(el => el.textContent.startsWith('Running')).length;
    check(lanes.length === 4 && one('.timeline-readout strong').textContent.endsWith(`· ${running} running`), '.lane-reading', `${running} running in ${lanes.length} lanes`);
  }
  if (motion) {
    const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
    for (const el of required(motion)) {
      const style = getComputedStyle(el);
      const ms = Math.max(...[style.transitionDuration, style.animationDuration].flatMap(v => v.split(',').map(s => parseFloat(s) * (s.endsWith('ms') ? 1 : 1000))));
      check(reduced ? ms < 1 : ms > 1 && ms <= 300, motion, `duration ${ms}ms (reduce=${reduced})`);
    }
  }
  if (focus) check(document.activeElement.matches(focus), focus, `focus on ${label(document.activeElement)}`);
  return { checks, errors };
}
