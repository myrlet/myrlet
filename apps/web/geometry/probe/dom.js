// DOM measurement helpers shared by the geometry audit checks.
const context = document.createElement('canvas').getContext('2d', { willReadFrequently: true });

function rgba(css) {
  context.clearRect(0, 0, 1, 1);
  context.fillStyle = css;
  context.fillRect(0, 0, 1, 1);
  return context.getImageData(0, 0, 1, 1).data;
}
function blend(rgb, base, opacity) {
  return base.map((v, i) => v + (rgb[i] - v) * opacity);
}
function over(color, base) {
  const ink = rgba(color);
  return blend(ink, base, ink[3] / 255);
}
function luminance(rgb) {
  const [r, g, b] = rgb.map(c => c / 255).map(v => v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4);
  return r * .2126 + g * .7152 + b * .0722;
}

// Compare the same solid-backed pixel with and without the foreground.
// Group opacity (e.g. an offline Worker header) affects both paints.
export function measureContrast(node, property = 'color') {
  const color = getComputedStyle(node)[property];
  const ancestors = [];
  for (let el = node; el; el = el.parentElement) ancestors.unshift(el);
  function paint(index, base) {
    const el = ancestors[index];
    if (!el) return [base, over(color, base)];
    const style = getComputedStyle(el);
    const surface = el === node && property === 'backgroundColor' ? base : over(style.backgroundColor, base);
    return paint(index + 1, surface).map(rgb => blend(rgb, base, Number(style.opacity)));
  }
  const [background, foreground] = paint(0, [255, 255, 255]);
  const a = luminance(background);
  const b = luminance(foreground);
  return {
    ratio: (Math.max(a, b) + .05) / (Math.min(a, b) + .05),
    color,
    background: `rgb(${background.map(Math.round).join(', ')})`,
  };
}

export const rect = el => el.getBoundingClientRect();
export function describeNode(el) {
  if (!el) return 'outside viewport';
  const aria = el.getAttribute?.('aria-label') || el.ariaLabel;
  const className = typeof el.className === 'string' ? el.className.trim() : el.className?.toString?.() ?? '';
  const id = el.id ? `#${el.id}` : '';
  const classes = className ? `.${className.split(/\s+/).join('.')}` : '';
  const tag = el.tagName?.toLowerCase() ?? 'node';
  return `${aria ? `"${aria}" ` : ''}${tag}${id}${classes}`;
}
export const label = describeNode;
export const all = selector => [...document.querySelectorAll(selector)];
export const one = selector => document.querySelector(selector);
export function round2(value) {
  const rounded = Math.round(value * 100) / 100;
  return Object.is(rounded, -0) ? 0 : rounded;
}
export const show = box => [box.x, box.y, box.width, box.height].map(round2).join(',');
