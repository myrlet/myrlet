/**
 * Resolve every internal `href`/`src` in the landing page and generated guides.
 *
 * Run `node site/build-docs.mjs` first; without generated pages the test skips with a
 * clear message. External URLs are ignored. Internal targets must be existing files under
 * `site/`, and a fragment must name an `id` (or `<a name>`) in the target HTML.
 */

import assert from 'node:assert/strict';
import { readFile, readdir, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const siteRoot = fileURLToPath(new URL('..', import.meta.url));
const { siteOrigin } = JSON.parse(await readFile(path.join(siteRoot, 'docs-config.json'), 'utf8'));
const docsRoot = path.join(siteRoot, 'docs');

const attribute = /\b(?:href|src)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
const elementId = /\bid\s*=\s*(?:"([^"]+)"|'([^']+)')/g;
const anchorName = /<a\b[^>]*\bname\s*=\s*(?:"([^"]+)"|'([^']+)')/g;

function decodeEntities(value) {
  return value
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

function isExternal(value) {
  return /^[a-z][a-z0-9+.-]*:/i.test(value) || value.startsWith('//');
}

async function exists(target) {
  try {
    return await stat(target);
  } catch {
    return null;
  }
}

const anchorCache = new Map();
async function anchorsFor(target) {
  if (!anchorCache.has(target)) {
    const html = await readFile(target, 'utf8');
    const anchors = new Set();
    for (const match of html.matchAll(elementId)) anchors.add(match[1] ?? match[2]);
    for (const match of html.matchAll(anchorName)) anchors.add(match[1] ?? match[2]);
    anchorCache.set(target, anchors);
  }
  return anchorCache.get(target);
}

async function resolveTarget(pageFile, rawPath) {
  const decoded = decodeEntities(rawPath).split('?')[0];
  let target = decoded.startsWith('/') ? path.resolve(siteRoot, `.${decoded}`) : path.resolve(path.dirname(pageFile), decoded);
  let info = null;
  if (decoded.endsWith('/')) {
    // `./` and `../` are directory references served by their `index.html`.
    target = path.join(target, 'index.html');
    info = await exists(target);
  } else {
    info = await exists(target);
    if (info?.isDirectory()) {
      target = path.join(target, 'index.html');
      info = await exists(target);
    } else if (!info && path.extname(decoded) === '') {
      // Generated guide links are extensionless (`./next` serves `next.html`).
      target = `${target}.html`;
      info = await exists(target);
    }
  }
  return { target, info };
}

// Generated pages live at site/docs/*.html and site/docs/<locale>/*.html.
async function collectHtml(dir, prefix = '') {
  const pages = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) pages.push(...(await collectHtml(full, rel)));
    else if (entry.name.endsWith('.html')) pages.push(rel);
  }
  return pages.sort();
}

let pages = [];
try {
  pages = await collectHtml(docsRoot);
} catch {
  pages = [];
}

test(
  'landing page and generated guide links resolve to existing site files and anchors',
  {
    skip:
      pages.length === 0
        ? 'site/docs has no generated pages; run `node site/build-docs.mjs` first'
        : false,
  },
  async () => {
    const errors = [];
    for (const name of ['index.html', '404.html', ...pages.map(page => `docs/${page}`)]) {
      const pageFile = path.join(siteRoot, name);
      const html = await readFile(pageFile, 'utf8');
      const pageAnchors = await anchorsFor(pageFile);
      for (const match of html.matchAll(attribute)) {
        let value = decodeEntities(match[1] ?? match[2] ?? '').trim();
        if (siteOrigin && value.startsWith(`${siteOrigin}/`)) value = value.slice(siteOrigin.length);
        if (!value || isExternal(value)) continue;
        const [rawPath, hash = ''] = value.split('#');
        let anchor = '';
        if (hash) {
          try {
            anchor = decodeURIComponent(hash);
          } catch {
            anchor = hash;
          }
        }

        if (!rawPath) {
          if (anchor && !pageAnchors.has(anchor)) {
            errors.push(`${name}: missing anchor #${anchor}`);
          }
          continue;
        }

        const { target, info } = await resolveTarget(pageFile, rawPath);
        const relative = path.relative(siteRoot, target);
        if (relative.startsWith('..') || path.isAbsolute(relative)) {
          errors.push(`${name}: ${value} escapes site/`);
          continue;
        }
        if (!info?.isFile()) {
          errors.push(`${name}: ${value} does not resolve to a file (${relative})`);
          continue;
        }
        if (anchor && target.endsWith('.html')) {
          const anchors = await anchorsFor(target);
          if (!anchors.has(anchor)) {
            errors.push(`${name}: missing anchor #${anchor} in ${relative}`);
          }
        }
      }
    }
    assert.deepEqual(errors, []);
  }
);
