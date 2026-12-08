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
  const architecture = path.join(root, 'docs/architecture');
  await mkdir(site);
  await mkdir(guides, { recursive: true });
  await mkdir(path.join(root, 'assets/brand'), { recursive: true });
  await mkdir(architecture, { recursive: true });
  await writeFile(path.join(architecture, 'context.md'), '# Context fixture\n');
  await cp(new URL('../build-docs.mjs', import.meta.url), path.join(site, 'build-docs.mjs'));
  // The fixture stays single-language; locale-specific behavior is covered by
  // docs-governance.test.mjs and docs-locale.test.mjs.
  await writeFile(
    path.join(site, 'docs-config.json'),
    JSON.stringify({
      githubRepo: 'https://github.com/myrlet/myrlet/blob/main',
      sections: [
        {
          title: 'Guides',
          dir: 'docs/guides',
          recursive: true,
          indexFile: 'getting-started.md',
          order: ['getting-started.md', 'next.md'],
        },
      ],
    })
  );
  await cp(
    new URL('../../assets/brand/myrlet-mark.svg', import.meta.url),
    path.join(root, 'assets/brand/myrlet-mark.svg')
  );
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
[Titled](next.md#details "Guide title").
[Query](https://example.com/?a=1&b=2).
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
  assert.match(article, /href="\.\/next#details">Next<\/a>/);
  assert.match(article, /href="https:\/\/github\.com\/myrlet\/myrlet\/blob\/main\/docs\/architecture\/context\.md"/);
});

test('internal documentation links use clean URLs and canonical sidebar titles', () => {
  assert.match(pageHtml, /<a class="side-link is-active" href="\.\/" aria-current="page">Fixture<\/a>/);
  assert.match(pageHtml, /<a class="side-link" href="\.\/next">Next<\/a>/);
  assert.doesNotMatch(pageHtml, /href="\.\/[^"]*\.html"/);
});

test('search index and search UI are generated', async () => {
  const index = JSON.parse(
    await readFile(path.join(root, 'site/docs/search-index.json'), 'utf8')
  );
  assert.deepEqual(
    index.pages.map((page) => page.slug).sort(),
    ['index', 'next']
  );

  assert.match(pageHtml, /id="search-open"/);
  assert.match(pageHtml, /id="search-dialog"/);
  assert.match(pageHtml, /src="\.\.\/search\.js" defer/);
});

test('brand mark is inlined once per page and matches the approved asset', async () => {
  const asset = await readFile(
    new URL('../../assets/brand/myrlet-mark.svg', import.meta.url),
    'utf8'
  );
  const pathData = asset.match(/<path[^>]*\sd="([^"]+)"/)[1];
  const landing = await readFile(new URL('../index.html', import.meta.url), 'utf8');

  for (const html of [pageHtml, landing]) {
    assert.equal((html.match(/<symbol id="myrlet-mark"/g) || []).length, 1);
    assert.match(html, /<symbol id="myrlet-mark" viewBox="170 110 684 804">/);
    assert.ok(html.includes(pathData), 'the inlined path matches the brand asset');
    assert.match(html, /<svg class="brand-mark[^"]*"[^>]*><use href="#myrlet-mark"><\/use><\/svg>/);
    assert.doesNotMatch(html, /class="brand-mark[^"]*"[^>]*><\/span>/);
  }
});

test('the public site uses one teal accent in both themes', async () => {
  const css = await readFile(new URL('../styles.css', import.meta.url), 'utf8');
  assert.match(css, /--accent: #0f766e;/);
  assert.equal((css.match(/--accent: #2dd4bf;/g) || []).length, 2);
  assert.doesNotMatch(css, /#5b4fcf/);
});

test('queued and finished use distinct status glyphs', async () => {
  const html = await readFile(new URL('../index.html', import.meta.url), 'utf8');
  assert.match(html, /pill-queued"><span class="pill-glyph">◌<\/span>queued/);
  assert.match(html, /pill-finished"><span class="pill-glyph">◎<\/span>finished/);
  assert.doesNotMatch(html, /pill-finished"><span class="pill-glyph">○</);
});

test('a titled Markdown link keeps the title out of its href', () => {
  assert.match(article, /<a href="\.\/next#details" title="Guide title">Titled<\/a>/);
  assert.doesNotMatch(article, /href="[^"]*Guide title[^"]*"/);
});

test('a URL query string is escaped exactly once', () => {
  assert.match(article, /href="https:\/\/example\.com\/\?a=1&amp;b=2"/);
  assert.doesNotMatch(article, /&amp;amp;/);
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

