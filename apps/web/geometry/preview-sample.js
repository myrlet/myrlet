// In-memory files exercise the same byte count and SHA-256 checks as Hub attachments.
const prototype = `<!doctype html><html lang="en"><title>Counter</title>
<style>
body { margin: 0; padding: 24px; font: 14px/1.6 system-ui; }
h1 { margin: 0 0 8px; font-size: 20px; } p { margin: 8px 0 24px; }
button { padding: 8px 16px; border-radius: 8px; border: 1px solid; background: none; color: inherit; cursor: pointer; }
output { margin-left: 16px; font-variant-numeric: tabular-nums; }
</style>
<h1>Batch counter</h1><p>Run a local interaction inside the prototype.</p>
<button>Increment</button><output>Count: 0</output>
<script>
let count = 0;
document.querySelector('button').onclick = () => {
  document.querySelector('output').textContent = 'Count: ' + (++count);
  parent.postMessage({ type: 'preview-count', count }, '*');
};
// Exercise the actual opaque origin, reporting only exception names, never values.
function probe(read) {
  try { read(); return 'accessible'; } catch (error) { return error.name; }
}
const isolation = {
  cookie: probe(() => { void document.cookie; }),
  localStorage: probe(() => { void window.localStorage; }),
  sessionStorage: probe(() => { void window.sessionStorage; }),
  parentDOM: probe(() => { void parent.document; }),
};
parent.postMessage({ type: 'preview-isolation', isolation }, '*');
</script></html>`;

async function sample(id, name, mediaType, text) {
  const blob = new Blob([text], { type: 'application/octet-stream' });
  const hash = await crypto.subtle.digest('SHA-256', await blob.arrayBuffer());
  const sha256 = Array.from(new Uint8Array(hash), x => x.toString(16).padStart(2, '0')).join('');
  return { blob, file: { id, name, mediaType, sizeBytes: blob.size, sha256 } };
}

export const previews = await Promise.all([
  sample('diagram', 'pipeline.svg', 'image/svg+xml', `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 128" width="480" height="128">
    <path stroke="#8592a5" stroke-width="2" d="M64 64H416"/>
    <g fill="#385cbc"><circle cx="64" cy="64" r="32"/><circle cx="240" cy="64" r="32"/><circle cx="416" cy="64" r="32"/></g>
    <g text-anchor="middle" fill="white" font-family="system-ui" font-size="14"><text x="64" y="69">Build</text><text x="240" y="69">Check</text><text x="416" y="69">Ship</text></g></svg>`),
  sample('notes', 'release-notes.md', 'text/markdown', '# Release notes\n\nReview the **platform matrix** before selecting a build.\n\n## Packages\n\n| Target | Architecture | Format |\n| --- | --- | --- |\n| macOS | arm64 | tar.gz |\n| Linux | amd64 | tar.gz |\n\n## Install\n\nUse the package for your host. Run `myrlet version` to check the installed version.'),
  sample('manifest', 'manifest.json', 'application/json', JSON.stringify({ name: 'myrlet', platforms: ['macOS', 'Linux'], artifacts: 2 }, null, 2)),
  sample('prototype', 'counter.html', 'text/html', prototype),
]);
