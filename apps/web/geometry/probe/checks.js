// Focused audit checks. Each function owns one measurement concern and reports
// selector plus the measured values needed to reproduce a failure.
import { all, describeNode, measureContrast, one, rect, round2, show } from './dom.js';

export function createAuditor() {
  const errors = [];
  let checks = 0;
  function check(pass, selector, reason) {
    checks++;
    if (!pass) errors.push(`${selector}: ${reason}`);
  }
  function required(selector) {
    const nodes = all(selector);
    check(nodes.length > 0, selector, 'missing (expected at least one element, found 0)');
    return nodes;
  }
  return { check, required, errors, get checks() { return checks; } };
}

export function checkRuntime({ check }, { width, theme }) {
  check(!window.faults.length, 'window', `window faults: ${[...new Set(window.faults)].join('; ')}`);
  const actualTheme = document.documentElement.dataset.theme;
  check(innerWidth === width && actualTheme === theme, 'html',
    `expected ${width}px/${theme} theme, got ${innerWidth}x${innerHeight}/${actualTheme} (DPR ${devicePixelRatio})`);
  const hubRequests = performance.getEntriesByType('resource')
    .map(entry => new URL(entry.name).pathname)
    .filter(pathname => pathname.startsWith('/v1/'));
  check(!hubRequests.length, 'network', `unexpected Hub request(s): ${hubRequests.join(', ')}`);
}

export function checkLayout({ check, required }, { width, shell = '.workspace-root', panel, overflowTolerance = 1 }) {
  for (const selector of ['html', 'body', '#root', shell, ...[panel].flat()]) {
    for (const el of required(selector)) {
      const box = rect(el);
      check(box.width && box.height && box.left >= -overflowTolerance && box.right <= width + overflowTolerance, selector,
        `viewport bounds [${show(box)}] in width ${width}px (expected non-empty within ${-overflowTolerance}..${width + overflowTolerance})`);
      // The zoomed world intentionally extends past its clipping stage.
      if (selector === '.atlas-stage') {
        const overflowX = getComputedStyle(el).overflowX;
        check(overflowX === 'clip', selector, `canvas lost clipping (overflow-x=${overflowX})`);
      } else {
        check(el.scrollWidth <= el.clientWidth + overflowTolerance, selector,
          `overflow ${el.scrollWidth} > ${el.clientWidth}px (+${el.scrollWidth - el.clientWidth}px)`);
      }
    }
  }
}

export function checkHitTargets({ check, required }, { hit }) {
  for (const selector of [hit].flat()) {
    for (const el of required(selector)) {
      const box = rect(el);
      const x = box.left + box.width / 2, y = box.top + box.height / 2;
      const target = document.elementFromPoint(x, y);
      const name = `${selector} (${describeNode(el)})`;
      check(box.width >= 24 && box.height >= 24, name,
        `target ${show(box)} is smaller than 24x24`);
      check(el.contains(target), name,
        `center (${round2(x)}, ${round2(y)}) covered by ${describeNode(target)} [${target ? show(rect(target)) : 'outside viewport'}] for box [${show(box)}]`);
    }
  }
}

export function checkContrast({ check, required }, { text, icons, borders, fills }) {
  for (const [selector, ratio, property] of [
    [text, 4.5, 'color'], [icons, 3, 'color'], [borders, 3, 'borderTopColor'], [fills, 3, 'backgroundColor'],
  ]) {
    if (!selector) continue;
    for (const el of required(selector)) {
      const box = rect(el);
      const name = `${selector} (${describeNode(el)})`;
      if (!box.width) {
        check(false, name, `hidden [${show(box)}]`);
        continue;
      }
      const measured = measureContrast(el, property);
      check(measured.ratio >= ratio, name,
        `${property} contrast ${measured.ratio.toFixed(2)} < ${ratio}:1 (color ${measured.color}, background ${measured.background}, box [${show(box)}])`);
    }
  }
}

export function checkCards({ check, required }, { width, cards }) {
  const compact = width < 840;
  const nodes = required(compact ? '.atlas-compact-row' : '.atlas-node');
  if (typeof cards === 'number') check(nodes.length === cards, 'cards', `${nodes.length} cards != expected ${cards}`);
  for (const node of nodes) {
    const box = rect(node);
    const parts = compact ? ['.atlas-compact-title', '.task-card-status', '.atlas-compact-signal, .atlas-compact-decision']
      : node.querySelector('.atlas-summary') ? ['.triage-title', '.status-icon'] : ['.triage-title', '.triage-footer'];
    if (compact) check(getComputedStyle(node).boxShadow === 'none', '.atlas-compact-row', 'compact row has a card shadow');
    for (const selector of parts) {
      const child = node.querySelector(selector);
      const b = child && rect(child);
      const inside = b && b.height && b.width && b.top >= box.top - 1 && b.bottom <= box.bottom + 1 &&
        b.left >= box.left - 1 && b.right <= box.right + 1;
      const reason = !child ? 'missing child'
        : !b.height || !b.width ? `empty box [${show(b)}] in card [${show(box)}]`
        : `box [${show(b)}] clipped by card [${show(box)}]`;
      check(inside, `${node.dataset.taskId} ${selector}`, reason);
    }
  }
}

export function checkVisibleRows({ check, required }, { visibleRows }) {
  const { selector, min } = visibleRows;
  const bottom = rect(one('.bench-split')).bottom;
  const count = required(selector).filter(el => {
    const b = rect(el);
    return b.bottom <= bottom && el.contains(document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2));
  }).length;
  check(count >= min, selector, `${count} complete rows in reader, expected at least ${min} (reader bottom ${round2(bottom)})`);
}

export function checkDrag({ check }, { drag }) {
  const moved = rect(one('.atlas-minimap-viewport')).left - drag.left;
  check(Math.abs(moved - drag.distance) <= 1, '.atlas-minimap-viewport',
    `moved ${round2(moved)}px for ${drag.distance}px drag (tolerance 1px)`);
}

export function checkTypography({ check, required }, { typography }) {
  for (const el of required(typography)) {
    const style = getComputedStyle(el);
    const name = `${typography} (${describeNode(el)})`;
    check(style.fontVariantNumeric.includes('tabular-nums'), name,
      `numeric column is not tabular-nums (font-variant-numeric=${style.fontVariantNumeric})`);
    check(el.scrollWidth <= el.clientWidth + 1, name,
      `text overflows ${el.scrollWidth - el.clientWidth}px (${el.scrollWidth} > ${el.clientWidth})`);
  }
}

export function checkStableY({ check, required }, { stableY }) {
  const tracks = required('.timeline-track');
  check(tracks.length === stableY.length, '.timeline-track',
    `track count ${tracks.length} != expected ${stableY.length} while scrubbing`);
  tracks.forEach((el, i) => {
    const top = rect(el).top;
    check(Math.abs(top - stableY[i]) <= 1, `.timeline-track[${i}]`,
      `track moved from ${round2(stableY[i])} to ${round2(top)} (tolerance 1px)`);
  });
}

export function checkAxis({ check, required }, { axis }) {
  const wave = rect(one('.timeline-scrub'));
  for (const el of required('.timeline-axis > div, .timeline-track, .timeline-crosshair > span')) {
    const b = rect(el);
    check(Math.abs(b.left - wave.left) <= 1 && Math.abs(b.right - wave.right) <= 1, describeNode(el),
      `track [${show(b)}] vs wave [${show(wave)}] (tolerance 1px)`);
  }
  const cursor = rect(one('.timeline-crosshair'));
  check(cursor.top >= wave.top - 1 && cursor.bottom <= wave.bottom + 1, '.timeline-crosshair',
    `cursor [${show(cursor)}] extends outside wave [${show(wave)}]`);
  const fraction = one('.timeline-scrub input').valueAsNumber / 1000;
  for (const el of required('.timeline-crosshair > span, .timeline-track')) {
    const guide = getComputedStyle(el, '::after');
    const width = rect(el).width;
    const expected = Math.min(width - 1, fraction * width);
    const actual = parseFloat(guide.left);
    const error = Math.abs(actual - expected);
    check(guide.content !== 'none' && error <= 1, describeNode(el),
      `guide left=${guide.left} expected=${round2(expected)} drift=${error}px content=${guide.content}`);
  }
  const lanes = required('.lane-reading');
  const running = lanes.filter(el => el.textContent.startsWith('Running')).length;
  const readout = one('.timeline-readout strong').textContent;
  check(lanes.length === 4 && readout.endsWith(`· ${running} running`), '.lane-reading',
    `${running} running in ${lanes.length} lanes (expected 4 lanes and readout ending "· ${running} running", got "${readout}")`);
}

export function checkMotion({ check, required }, { motion }) {
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
  for (const el of required(motion)) {
    const style = getComputedStyle(el);
    const ms = Math.max(...[style.transitionDuration, style.animationDuration].flatMap(v => v.split(',').map(s => parseFloat(s) * (s.endsWith('ms') ? 1 : 1000))));
    check(reduced ? ms < 1 : ms > 1 && ms <= 300, `${motion} (${describeNode(el)})`,
      `duration ${ms}ms (reduce=${reduced}, transition=${style.transitionDuration}, animation=${style.animationDuration})`);
  }
}

export function checkFocus({ check }, { focus }) {
  const active = document.activeElement;
  check(active.matches(focus), focus, `focus on ${describeNode(active)} (expected match for ${focus})`);
}
