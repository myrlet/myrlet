// DOM measurement helpers shared by the geometry audit checks.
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
export function measureContrast(node) {
  const ancestors = [];
  for (let el = node; el; el = el.parentElement) ancestors.unshift(getComputedStyle(el));
  const background = ancestors.reduce((base, style) => over(style.backgroundColor, base), [255, 255, 255]);
  const style = getComputedStyle(node);
  const a = luminance(background);
  const b = luminance(over(style.color, background));
  return {
    ratio: (Math.max(a, b) + .05) / (Math.min(a, b) + .05),
    color: style.color,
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
