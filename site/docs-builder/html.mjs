export function escapeHtml(str) {
  return str
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

// A literal < in an embedded JSON string could end the surrounding script.
export function scriptJson(value) {
  return JSON.stringify(value).replace(/</g, '\\u003c');
}
