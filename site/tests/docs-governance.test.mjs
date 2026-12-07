import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cp, mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';

const repoRoot = fileURLToPath(new URL('../..', import.meta.url));
const roots = [];

async function fixture(sections, files, extraConfig = {}) {
  const root = await mkdtemp(path.join(tmpdir(), 'myrlet-docs-governance-'));
  roots.push(root);
  await mkdir(path.join(root, 'site'));
  await mkdir(path.join(root, 'assets/brand'), { recursive: true });
  await cp(
    new URL('../../assets/brand/myrlet-mark.svg', import.meta.url),
    path.join(root, 'assets/brand/myrlet-mark.svg')
  );
  await cp(new URL('../build-docs.mjs', import.meta.url), path.join(root, 'site/build-docs.mjs'));
  await writeFile(
    path.join(root, 'site/docs-config.json'),
    JSON.stringify({
      githubRepo: 'https://example.invalid/blob/main',
      ...extraConfig,
      sections,
    })
  );
  for (const [rel, content] of Object.entries(files)) {
    const abs = path.join(root, rel);
    await mkdir(path.dirname(abs), { recursive: true });
    await writeFile(abs, content);
  }
  return root;
}

function build(root) {
  return execFileSync(process.execPath, [path.join(root, 'site/build-docs.mjs')], {
    stdio: 'pipe',
    encoding: 'utf8',
  });
}

function buildFailure(root) {
  try {
    build(root);
  } catch (error) {
    return `${error.stderr || ''}${error.stdout || ''}`;
  }
  assert.fail('expected the docs build to fail');
}

after(async () => {
  for (const root of roots) await rm(root, { recursive: true, force: true });
});

test('the repository publishes only docs/guides', async () => {
  const config = JSON.parse(await readFile(new URL('../docs-config.json', import.meta.url), 'utf8'));
  for (const section of config.sections) {
    assert.equal(section.dir, 'docs/guides', `section ${section.title} escapes the publish allowlist`);
  }
});

test('a configured internal section is rejected', async () => {
  const root = await fixture(
    [{ title: 'Architecture', dir: 'docs/architecture', recursive: true }],
    { 'docs/architecture/secret.md': '# Secret\n' }
  );
  assert.match(buildFailure(root), /Publication allowlist violation/);
});

test('internal documents never appear in generated output or llms.txt', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'getting-started.md',
      },
    ],
    {
      'docs/guides/getting-started.md': '# Start\n\nA public guide.\n',
      'docs/architecture/internal.md': '# Internal\n\nNot public.\n',
    }
  );
  build(root);

  const output = await readdir(path.join(root, 'site/docs'));
  assert.deepEqual(output.sort(), ['index.html', 'search-index.json']);
  const llms = await readFile(path.join(root, 'site/llms.txt'), 'utf8');
  assert.match(llms, /Getting Started|Start/);
  assert.doesNotMatch(llms, /Internal|architecture/);
  const html = await readFile(path.join(root, 'site/docs/index.html'), 'utf8');
  assert.doesNotMatch(html, /docs\/architecture/);

  const guideEntries = llms.split('\n').filter((line) => line.startsWith('- [') && line.includes('source:'));
  assert.equal(guideEntries.length, 1, llms);
  const sidebar = html.match(/<aside class="docs-sidebar"[\s\S]*?<\/aside>/)[0];
  assert.match(sidebar, /href="\.\/"/);
  assert.doesNotMatch(sidebar, /Internal/);
});

test('generated navigation matches the published Guide set', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        order: ['one.md', 'two.md'],
      },
    ],
    {
      'docs/guides/one.md': '# One\n',
      'docs/guides/two.md': '# Two\n',
    }
  );
  build(root);
  const html = await readFile(path.join(root, 'site/docs/one.html'), 'utf8');
  const sidebar = html.match(/<aside class="docs-sidebar"[\s\S]*?<\/aside>/)[0];
  assert.match(sidebar, /href="\.\/one"/);
  assert.match(sidebar, /href="\.\/two"/);
  assert.equal((sidebar.match(/class="side-link/g) || []).length, 2);
  const llms = await readFile(path.join(root, 'site/llms.txt'), 'utf8');
  const entries = llms.split('\n').filter((line) => line.startsWith('- [') && line.includes('source:'));
  assert.equal(entries.length, 2, llms);
});

test('llms.txt uses absolute links when a site origin is configured', async () => {
  const root = await fixture(
    [{ title: 'Guides', dir: 'docs/guides', recursive: true, indexFile: 'start.md' }],
    { 'docs/guides/start.md': '# Start\n', 'docs/guides/next.md': '# Next\n' },
    { siteOrigin: 'https://docs.example.invalid/' }
  );
  build(root);
  const llms = await readFile(path.join(root, 'site/llms.txt'), 'utf8');
  assert.match(llms, /\(https:\/\/docs\.example\.invalid\/docs\/\)/);
  assert.match(llms, /\(https:\/\/docs\.example\.invalid\/docs\/next\)/);
  assert.doesNotMatch(llms, /\(\.[\/]docs\//);
});

test('a broken guide link fails the build', async () => {
  const root = await fixture(
    [{ title: 'Guides', dir: 'docs/guides', recursive: true }],
    { 'docs/guides/guide.md': '# Guide\n\n[Missing](missing.md)\n' }
  );
  assert.match(buildFailure(root), /missing link target missing\.md/);
});

test('a broken guide anchor fails the build', async () => {
  const root = await fixture(
    [{ title: 'Guides', dir: 'docs/guides', recursive: true }],
    {
      'docs/guides/one.md': '# One\n\n[Two](two.md#nope)\n',
      'docs/guides/two.md': '# Two\n',
    }
  );
  assert.match(buildFailure(root), /missing anchor #nope/);
});

test('every worker.yaml example with executors includes the required hub', async () => {
  const guides = path.join(repoRoot, 'docs/guides');
  for (const name of await readdir(guides)) {
    if (!name.endsWith('.md')) continue;
    const markdown = await readFile(path.join(guides, name), 'utf8');
    for (const match of markdown.matchAll(/```yaml\n([\s\S]*?)```/g)) {
      const block = match[1];
      if (!/^executors:/m.test(block)) continue;
      assert.match(block, /^hub:\s+\S+/m, `${name}: worker.yaml example is missing hub`);
    }
  }
});

test('the myrlet Agent Skill is self-contained', async () => {
  const skillRoot = path.join(repoRoot, 'skills/myrlet');
  const skillRootWithSeparator = `${skillRoot}${path.sep}`;
  for (const file of await markdownFiles(skillRoot)) {
    const markdown = await readFile(file, 'utf8');
    for (const href of markdownLinks(markdown)) {
      if (/^(https?:|mailto:|#)/.test(href)) continue;
      const target = path.resolve(path.dirname(file), href.split('#')[0]);
      assert.ok(
        target.startsWith(skillRootWithSeparator),
        `${path.relative(repoRoot, file)}: link escapes the Skill directory: ${href}`
      );
    }
  }
});

function githubSlugify(text) {
  return text
    .toLowerCase()
    .replace(/<[^>]+>/g, '')
    .replace(/[`*]/g, '')
    .replace(/[^\p{L}\p{N}\s_-]/gu, '')
    .trim()
    .replace(/\s+/g, '-');
}

function headingIds(markdown) {
  const used = new Map();
  const ids = new Set();
  let inFence = false;
  for (const line of markdown.replace(/\r\n/g, '\n').split('\n')) {
    if (/^```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const match = line.match(/^(#{1,6})\s+(.+)$/);
    if (!match) continue;
    const base = githubSlugify(match[2].trim());
    const count = used.get(base) || 0;
    used.set(base, count + 1);
    ids.add(count === 0 ? base : `${base}-${count}`);
  }
  return ids;
}

function markdownLinks(markdown) {
  const withoutFences = markdown.replace(/^```[\s\S]*?^```/gm, '');
  const withoutInlineCode = withoutFences.replace(/`[^`\n]*`/g, '');
  return [...withoutInlineCode.matchAll(/\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g)].map(
    (match) => match[1]
  );
}

async function markdownFiles(dir, files = []) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    if (entry.name === '.git' || entry.name === 'target' || entry.name === 'node_modules') continue;
    if (entry.name === 'docs' && path.basename(dir) === 'site') continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      await markdownFiles(full, files);
    } else if (entry.name.endsWith('.md')) {
      files.push(full);
    }
  }
  return files;
}

test('every repository Markdown link resolves to an existing file and anchor', async () => {
  const errors = [];
  for (const file of await markdownFiles(repoRoot)) {
    const markdown = await readFile(file, 'utf8');
    const ownIds = headingIds(markdown);
    for (const href of markdownLinks(markdown)) {
      if (/^(https?:|mailto:)/.test(href)) continue;
      const [rawPath, hash] = href.split('#');
      const anchor = hash ? decodeURIComponent(hash) : '';
      const relFile = path.relative(repoRoot, file);
      if (!rawPath) {
        if (anchor && !ownIds.has(anchor)) errors.push(`${relFile}: missing anchor #${anchor}`);
        continue;
      }
      const target = path.resolve(path.dirname(file), rawPath);
      let info;
      try {
        info = await stat(target);
      } catch {
        errors.push(`${relFile}: missing link target ${rawPath}`);
        continue;
      }
      if (info.isDirectory()) continue;
      const content = await readFile(target, 'utf8');
      if (anchor && target.endsWith('.md') && !headingIds(content).has(anchor)) {
        errors.push(
          `${relFile}: missing anchor #${anchor} in ${path.relative(repoRoot, target)}`
        );
      }
    }
  }
  assert.deepEqual(errors, []);
});
