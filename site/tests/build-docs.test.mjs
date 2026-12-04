import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';

let root;
let article;
let pageHtml;
before(async () => {
  root = await mkdtemp(path.join(tmpdir(), 'myrlet-docs-'));
  const site = path.join(root, 'site');
  const guides = path.join(root, 'docs/guides');
  await mkdir(site);
  await mkdir(guides, { recursive: true });
  for (const file of ['build-docs.mjs', 'docs-config.json']) {
    await cp(new URL(`../${file}`, import.meta.url), path.join(site, file));
  }
  await writeFile(path.join(guides, 'getting-started.md'), `# Fixture

1. First
2. Follow up
   - Read the result
     and summary
     1. Check the commit
   - Retry
3. Close

| Name | Command |
| --- | --- |
| CLI | \`myrlet\` |

\`\`\`sh
printf '<sample>'
- keep literal
\`\`\`

[Next](next.md#details) and [contract](../architecture/context.md).
`);
  await writeFile(path.join(guides, 'next.md'), '# Next\n\n## Details\n');
  execFileSync(process.execPath, [path.join(site, 'build-docs.mjs')]);
  pageHtml = await readFile(path.join(site, 'docs/index.html'), 'utf8');
  article = pageHtml.match(/<article\b[^>]*>([\s\S]*?)<\/article>/)[1];
});
after(async () => { if (root) await rm(root, { recursive: true, force: true }); });

test('ordered siblings and mixed nested lists retain their hierarchy', () => {
  const compact = article.replace(/>\s+</g, '><').replace(/<\/?p>/g, '').trim();
  assert.ok(compact.includes('<ol><li>First</li><li>Follow up<ul><li>Read the result and summary<ol><li>Check the commit</li></ol></li><li>Retry</li></ul></li><li>Close</li></ol>'));
});

test('table headers, rows and inline code survive the build', () => {
  assert.match(article, /<thead><tr><th>Name<\/th><th>Command<\/th><\/tr><\/thead>/);
  assert.match(article, /<tbody><tr><td>CLI<\/td><td><code>myrlet<\/code><\/td><\/tr><\/tbody>/);
});

test('a fenced code block preserves literal Markdown and escapes HTML', () => {
  assert.match(article, /<pre><code>printf '&lt;sample&gt;'\n- keep literal<\/code><\/pre>/);
});

test('published links retain fragments and repository references point to GitHub', () => {
  assert.match(article, /href="\.\/next\.html#details">Next<\/a>/);
  assert.match(article, /href="https:\/\/github\.com\/myrlet\/myrlet\/blob\/main\/docs\/architecture\/context\.md"/);
});

test('generated guides carry the shared adaptive theme contract', () => {
  assert.match(pageHtml, /<meta name="color-scheme" content="light dark">/);
  assert.match(pageHtml, /href="\.\.\/assets\/favicon-light\.svg" media="\(prefers-color-scheme: light\)"/);
  assert.match(pageHtml, /href="\.\.\/assets\/favicon-dark\.svg" media="\(prefers-color-scheme: dark\)"/);
  assert.equal((pageHtml.match(/data-theme-choice=/g) || []).length, 3);
  assert.match(pageHtml, /const key = 'myrlet\.theme';/);
  assert.match(pageHtml, /const storageKey = 'myrlet\.theme';/);
  assert.match(pageHtml, /localStorage\.setItem\(storageKey/);
  assert.ok(
    pageHtml.indexOf("localStorage.getItem(key)") < pageHtml.indexOf('href="../styles.css"'),
    'the inline theme resolver must run before the stylesheet'
  );
});

test('the landing page shares the generated guides theme contract', async () => {
  const html = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  assert.match(html, /<meta name="color-scheme" content="light dark">/);
  assert.match(html, /href="assets\/favicon-light\.svg" media="\(prefers-color-scheme: light\)"/);
  assert.match(html, /href="assets\/favicon-dark\.svg" media="\(prefers-color-scheme: dark\)"/);
  assert.equal((html.match(/data-theme-choice=/g) || []).length, 3);
  assert.match(html, /const storageKey = 'myrlet\.theme';/);
  assert.match(html, /prefers-color-scheme: dark/);
  assert.match(html, /localStorage\.setItem\(storageKey/);
  assert.ok(
    html.indexOf('localStorage.getItem(key)') < html.indexOf('href="styles.css"'),
    'the inline theme resolver must run before the stylesheet'
  );
});

test('theme favicons preserve the approved ant path and favicon viewBox', async () => {
  for (const file of ['favicon-light.svg', 'favicon-dark.svg']) {
    const svg = await readFile(new URL(`../assets/${file}`, import.meta.url), 'utf8');
    assert.match(svg, /viewBox="170 110 684 804"/);
    assert.match(svg, /M 223 504 C 221\.38 520\.96/);
  }
  const light = await readFile(new URL('../assets/favicon-light.svg', import.meta.url), 'utf8');
  const dark = await readFile(new URL('../assets/favicon-dark.svg', import.meta.url), 'utf8');
  assert.match(light, /fill="#111827"/);
  assert.match(dark, /fill="#edf0f5"/);
});

