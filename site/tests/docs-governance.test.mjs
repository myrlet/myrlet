import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';
import { copyBuilder } from './builder-fixture.mjs';

const repoRoot = fileURLToPath(new URL('../..', import.meta.url));
const roots = [];
const config = JSON.parse(await readFile(path.join(repoRoot, 'site/docs-config.json'), 'utf8'));

async function fixture(sections, files, extraConfig = {}) {
  const root = await mkdtemp(path.join(tmpdir(), 'myrlet-docs-governance-'));
  roots.push(root);
  await copyBuilder(root);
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
  for (const section of config.sections) {
    assert.ok(
      section.dir === 'docs/guides' || section.dir.startsWith('docs/guides/'),
      `section ${section.title} escapes the publish allowlist`
    );
  }
  assert.deepEqual(
    config.sections.map((section) => section.locale),
    ['en', 'zh'],
    'both locales must be declared explicitly'
  );
  assert.deepEqual(config.sections[0].exclude, ['zh'], 'English discovery must exclude the Chinese tree');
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
  const full = await readFile(path.join(root, 'site/llms-full.txt'), 'utf8');
  assert.doesNotMatch(full, /Internal|architecture|Not public/);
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
    {
      'docs/guides/start.md': '---\nhidden: true\n---\n# Start\n\n</script>\n\n[Next](next.md#next)\n\n```md\n[Next](next.md)\n```\n',
      'docs/guides/next.md': '# Next\n',
    },
    { siteOrigin: 'https://docs.example.invalid/' }
  );
  build(root);
  const llms = await readFile(path.join(root, 'site/llms.txt'), 'utf8');
  assert.match(llms, /\(https:\/\/docs\.example\.invalid\/docs\/\)/);
  assert.match(llms, /\(https:\/\/docs\.example\.invalid\/docs\/next\)/);
  assert.doesNotMatch(llms, /\(\.[\/]docs\//);
  const full = await readFile(path.join(root, 'site/llms-full.txt'), 'utf8');
  assert.doesNotMatch(full, /hidden: true/);
  assert.ok(full.includes('[Next](https://docs.example.invalid/docs/next#next)'));
  assert.ok(full.includes('```md\n[Next](next.md)\n```'));
  const html = await readFile(path.join(root, 'site/docs/index.html'), 'utf8');
  const json = html.match(/<script type="application\/ld\+json">(.*?)<\/script>/)[1];
  assert.ok(json.includes('\\u003c/script>'));
  assert.equal(JSON.parse(json).description, '</script>');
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

test('a missing per-locale guide fails the build', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'en',
        exclude: ['zh'],
        order: ['getting-started.md', 'tasks.md'],
      },
      {
        title: '指南',
        dir: 'docs/guides/zh',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'zh',
        order: ['getting-started.md'],
      },
    ],
    {
      'docs/guides/getting-started.md': '# Start\n',
      'docs/guides/tasks.md': '# Tasks\n',
      'docs/guides/zh/getting-started.md': '# 开始\n',
    }
  );
  assert.match(buildFailure(root), /must mirror every paired guide slug/);
});

test('an English-only guide without a cross-locale navigation link fails the build', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'en',
        exclude: ['zh'],
        unpaired: ['worker.md'],
      },
      {
        title: '指南',
        dir: 'docs/guides/zh',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'zh',
      },
    ],
    {
      'docs/guides/getting-started.md': '# Start\n',
      'docs/guides/worker.md': '# Worker\n',
      'docs/guides/zh/getting-started.md': '# 开始\n',
    }
  );
  assert.match(
    buildFailure(root),
    /navigation must link to the unpaired "worker" guide/
  );
});

test('an English-only guide is exempt from parity and can be linked with 英文', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'en',
        exclude: ['zh'],
        unpaired: ['worker.md'],
        groups: [
          { title: 'User', files: ['getting-started.md'] },
          { title: 'Agent', files: ['worker.md'] },
        ],
      },
      {
        title: '指南',
        dir: 'docs/guides/zh',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'zh',
        groups: [
          { title: '用户', files: ['getting-started.md'] },
          {
            title: 'Agent',
            files: [],
            links: [{ title: 'Worker（英文）', slug: 'worker', locale: 'en' }],
          },
        ],
      },
    ],
    {
      'docs/guides/getting-started.md': '# Start\n',
      'docs/guides/worker.md': '# Worker\n',
      'docs/guides/zh/getting-started.md': '# 开始\n',
    }
  );
  build(root);
  const zh = await readFile(path.join(root, 'site/docs/zh/index.html'), 'utf8');
  assert.match(zh, /href="\.\.\/worker"[^>]*hreflang="en"[^>]*>Worker（英文）/);
  const worker = await readFile(path.join(root, 'site/docs/worker.html'), 'utf8');
  assert.doesNotMatch(worker, /<nav class="lang-switch"/);
  assert.match(zh, /<html lang="zh-CN">/);
});

test('a broken Chinese guide anchor fails the build', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'one.md',
        locale: 'en',
        exclude: ['zh'],
      },
      {
        title: '指南',
        dir: 'docs/guides/zh',
        recursive: true,
        indexFile: 'one.md',
        locale: 'zh',
      },
    ],
    {
      'docs/guides/one.md': '# One\n',
      'docs/guides/two.md': '# Two\n',
      'docs/guides/zh/one.md': '# 一\n\n[二](two.md#不存在)\n',
      'docs/guides/zh/two.md': '# 二\n',
    }
  );
  assert.match(buildFailure(root), /missing anchor #不存在/);
});

test('Chinese outline headings get focusable Unicode anchors with repetition suffixes', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'en',
        exclude: ['zh'],
      },
      {
        title: '指南',
        dir: 'docs/guides/zh',
        recursive: true,
        indexFile: 'getting-started.md',
        locale: 'zh',
      },
    ],
    {
      'docs/guides/getting-started.md': '# Start\n',
      'docs/guides/zh/getting-started.md':
        '# 开始\n\n## 安装\n\n[一](#安装)\n\n## 安装\n\n[二](#安装-1)\n\n### 配置\n\n#### 选项\n',
    }
  );
  build(root);
  const html = await readFile(path.join(root, 'site/docs/zh/index.html'), 'utf8');
  assert.match(html, /<h2 id="安装" tabindex="-1">/);
  assert.match(html, /<h2 id="安装-1" tabindex="-1">/);
  assert.match(html, /<h4 id="选项" tabindex="-1">/);
  assert.match(html, /href="#安装-1"/);
});

test('navigation groups must cover every guide', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        order: ['one.md', 'two.md'],
        groups: [{ title: 'Only one', files: ['one.md'] }],
      },
    ],
    {
      'docs/guides/one.md': '# One\n',
      'docs/guides/two.md': '# Two\n',
    }
  );
  assert.match(buildFailure(root), /navigation groups omit: two\.md/);
});

test('a Technical Reference to a missing source fails the build', async () => {
  const root = await fixture(
    [{ title: 'Guides', dir: 'docs/guides', recursive: true, order: ['one.md'] }],
    { 'docs/guides/one.md': '# One\n' },
    {
      locales: {
        en: {
          reference: {
            title: 'Technical Reference',
            links: [{ title: 'Missing', path: 'docs/architecture/missing.md' }],
          },
        },
      },
    }
  );
  assert.match(buildFailure(root), /Technical Reference points at a missing source/);
});

test('locales must list the same Technical Reference sources', async () => {
  const root = await fixture(
    [
      {
        title: 'Guides',
        dir: 'docs/guides',
        recursive: true,
        indexFile: 'one.md',
        locale: 'en',
        exclude: ['zh'],
      },
      {
        title: '指南',
        dir: 'docs/guides/zh',
        recursive: true,
        indexFile: 'one.md',
        locale: 'zh',
      },
    ],
    {
      'docs/guides/one.md': '# One\n',
      'docs/guides/zh/one.md': '# 一\n',
      'docs/architecture/a.md': '# A\n',
      'docs/architecture/b.md': '# B\n',
    },
    {
      locales: {
        en: {
          reference: {
            title: 'Technical Reference',
            links: [{ title: 'A', path: 'docs/architecture/a.md' }],
          },
        },
        zh: {
          reference: {
            title: '技术参考',
            links: [{ title: 'B', path: 'docs/architecture/b.md' }],
          },
        },
      },
    }
  );
  assert.match(buildFailure(root), /Technical Reference must list the same sources/);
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

test('paired English and Chinese guides keep matching structural blocks', async () => {
  const guides = path.join(repoRoot, 'docs/guides');
  const exceptions = new Set(config.sections.find(section => section.locale === 'en').unpaired);
  const english = (await readdir(guides, { withFileTypes: true }))
    .filter(
      (entry) =>
        entry.isFile() &&
        entry.name.endsWith('.md') &&
        !exceptions.has(entry.name)
    )
    .map((entry) => entry.name)
    .sort();
  assert.ok(english.length, 'expected paired guides in docs/guides');

  function structure(markdown) {
    const headings = [];
    let fences = 0;
    let links = 0;
    let paragraphs = 0;
    let paragraphLines = 0;
    let inFence = false;
    for (const line of markdown.replace(/\r\n/g, '\n').split('\n')) {
      if (/^```/.test(line)) {
        if (paragraphLines > 0) {
          paragraphs += 1;
          paragraphLines = 0;
        }
        fences += 1;
        inFence = !inFence;
        continue;
      }
      if (inFence) continue;
      const trimmed = line.trim();
      if (!trimmed) {
        if (paragraphLines > 0) {
          paragraphs += 1;
          paragraphLines = 0;
        }
        continue;
      }
      const inlineStripped = line.replace(/`[^`\n]*`/g, '');
      links += (inlineStripped.match(/\[[^\]]*\]\([^)]*\)/g) || []).length;
      const heading = trimmed.match(/^(#{1,6})\s+/);
      if (heading) headings.push(heading[1].length);
      if (/^(#{1,6}\s|[-*]\s|\d+\.\s|\|)/.test(trimmed)) {
        if (paragraphLines > 0) {
          paragraphs += 1;
          paragraphLines = 0;
        }
      } else {
        paragraphLines += 1;
      }
    }
    if (paragraphLines > 0) paragraphs += 1;
    return { headings, fences, links, paragraphs };
  }

  for (const name of english) {
    const en = await readFile(path.join(guides, name), 'utf8');
    const zh = await readFile(path.join(guides, 'zh', name), 'utf8');
    assert.deepEqual(
      structure(zh),
      structure(en),
      `docs/guides/zh/${name}: structural parity drifted from docs/guides/${name}`
    );
  }
});

test('the MCP tool catalog matches architecture and Owner guides', async () => {
  const protocol = await readFile(path.join(repoRoot, 'crates/protocol/src/mcp.rs'), 'utf8');
  const match = protocol.match(/const TOOLS_JSON: &str = r#"([\s\S]*?)"#;/);
  assert.ok(match, 'could not parse TOOLS_JSON from crates/protocol/src/mcp.rs');
  const tools = JSON.parse(match[1]);
  const names = tools.map((tool) => tool.name);
  const readOnly = tools
    .filter((tool) => tool.annotations?.readOnlyHint === true)
    .map((tool) => tool.name)
    .sort();

  const hubApi = await readFile(path.join(repoRoot, 'docs/architecture/hub-api.md'), 'utf8');
  const readOnlyLine = hubApi
    .split('\n')
    .find((line) => line.includes('`read_only` (default) exposes only'));
  assert.ok(readOnlyLine, 'hub-api.md is missing the read_only tool list');
  const documentedReadOnly = [...readOnlyLine.matchAll(/`(myrlet_[a-z_]+)`/g)]
    .map((entry) => entry[1])
    .sort();
  assert.deepEqual(
    documentedReadOnly,
    readOnly,
    'hub-api.md read_only tool list drifted from the shared MCP catalog'
  );

  for (const relative of [
    'docs/guides/agent-integration.md',
    'docs/guides/zh/agent-integration.md',
    'skills/myrlet/references/cli.md',
  ]) {
    const text = await readFile(path.join(repoRoot, relative), 'utf8');
    const missing = names.filter((name) => !text.includes(name));
    assert.deepEqual(missing, [], `${relative}: missing MCP tools ${missing.join(', ')}`);
  }

});

const retiredSpec = /\b(?:openapi\.ya?ml|docs\/api\/openapi)\b/i;

test('distinguishes retired spec references from general OpenAPI prose', () => {
  assert.match('[spec](../api/openapi.yaml#tasks)', retiredSpec);
  assert.match('href="/docs/api/openapi"', retiredSpec);
  assert.doesNotMatch('No published OpenAPI specification. See OpenAPI', retiredSpec);
});

test('removed OpenAPI spec references do not remain in documentation or the landing page', async () => {
  const files = [...(await markdownFiles(repoRoot)), path.join(repoRoot, 'site/index.html')];
  const errors = [];
  for (const file of files) {
    const text = await readFile(file, 'utf8');
    if (retiredSpec.test(text)) {
      errors.push(path.relative(repoRoot, file));
    }
  }
  assert.deepEqual(errors, [], `stale OpenAPI references: ${errors.join(', ')}`);
});

test('MCP initialize guidance to read Space memory and board is documented', async () => {
  // The Hub and CLI MCP suites exercise the actual initialize replies.
  for (const doc of [
    'docs/architecture/hub-api.md',
    'docs/architecture/platform.md',
    'docs/guides/agent-integration.md',
    'docs/guides/zh/agent-integration.md',
    'skills/myrlet/references/cli.md',
  ]) {
    const text = await readFile(path.join(repoRoot, doc), 'utf8');
    assert.match(text, /initialize/i, `${doc}: missing initialize guidance`);
    assert.match(text, /doc:space:<id>:memory/, `${doc}: missing Space memory guidance`);
    assert.match(text, /doc:space:<id>:board/, `${doc}: missing Space board guidance`);
  }
});

test('owner guides and landing page cover read-only Schedules and CLI maintenance commands', async () => {
  const tasks = await readFile(path.join(repoRoot, 'docs/guides/tasks.md'), 'utf8');
  const zhTasks = await readFile(path.join(repoRoot, 'docs/guides/zh/tasks.md'), 'utf8');
  assert.match(tasks, /Web UI only monitors standalone Schedules read-only/);
  assert.match(zhTasks, /Web UI 只对独立 Schedule 提供只读监控/);
  assert.match(tasks, /\| `failed` \|/);
  assert.match(zhTasks, /\| `failed` \|/);

  for (const file of ['docs/guides/operations.md', 'docs/guides/zh/operations.md']) {
    const text = await readFile(path.join(repoRoot, file), 'utf8');
    for (const term of ['doctor', 'version']) {
      assert.ok(text.includes(term), `${file}: missing ${term}`);
    }
  }
  for (const file of ['docs/guides/backup-and-recovery.md', 'docs/guides/zh/backup-and-recovery.md']) {
    const text = await readFile(path.join(repoRoot, file), 'utf8');
    assert.match(text, /prune/);
    assert.match(text, /restore/);
  }

  const readme = await readFile(path.join(repoRoot, 'README.md'), 'utf8');
  const landing = await readFile(path.join(repoRoot, 'site/index.html'), 'utf8');
  for (const term of ['OAuth 2.1', 'doctor', 'version', 'prune', 'restore']) {
    assert.ok(readme.includes(term), `README.md: missing ${term}`);
    assert.ok(landing.includes(term), `site/index.html: missing ${term}`);
  }
  assert.match(readme, /Web UI monitors Schedules read-only/);
  assert.match(landing, /Space Memory and Board/);
  assert.match(landing, /Remote MCP supports optional OAuth 2\.1/);
  assert.match(landing, /Task and Schedule monitor/);
});

test('every repository Markdown link resolves to an existing file and anchor', async () => {
  const errors = [];
  for (const file of await markdownFiles(repoRoot)) {
    const markdown = await readFile(file, 'utf8');
    const ownIds = headingIds(markdown);
    for (const link of markdownLinks(markdown)) {
      const prefix = [config.githubRepo, config.githubRepo.replace('/blob/', '/tree/')]
        .find(base => link.startsWith(`${base}/`));
      if (!prefix && /^(https?:|mailto:)/.test(link)) continue;
      const href = prefix ? link.slice(prefix.length + 1) : link;
      const [rawPath, hash] = href.split('#');
      const anchor = hash ? decodeURIComponent(hash) : '';
      const relFile = path.relative(repoRoot, file);
      if (!rawPath) {
        if (anchor && !ownIds.has(anchor)) errors.push(`${relFile}: missing anchor #${anchor}`);
        continue;
      }
      const target = path.resolve(prefix ? repoRoot : path.dirname(file), rawPath);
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

/// Documents in `docs` that the index Markdown does not link, resolved relative to `baseDir`.
export function unlinkedDocuments(baseDir, indexMarkdown, docs) {
  const linked = new Set(
    markdownLinks(indexMarkdown)
      .filter((href) => !/^(https?:|mailto:|#)/.test(href))
      .map((href) => path.resolve(baseDir, href.split('#')[0]))
  );
  return docs.filter((file) => !linked.has(path.resolve(file)));
}

test('every architecture document is reachable from the contract index', async () => {
  const dir = path.join(repoRoot, 'docs/architecture');
  const index = await readFile(path.join(dir, 'README.md'), 'utf8');
  const docs = (await readdir(dir))
    .filter((name) => name.endsWith('.md') && name !== 'README.md')
    .map((name) => path.join(dir, name));
  assert.ok(docs.length > 0, 'docs/architecture must contain documents');
  assert.deepEqual(
    unlinkedDocuments(dir, index, docs).map((file) => path.relative(repoRoot, file)),
    []
  );
});

test('the architecture index check rejects an orphan document', () => {
  const dir = path.join('/repo', 'docs/architecture');
  const missing = unlinkedDocuments(
    dir,
    '[Task model](task-model.md)',
    [path.join(dir, 'task-model.md'), path.join(dir, 'orphan.md')]
  );
  assert.deepEqual(missing, [path.join(dir, 'orphan.md')]);
});

test('architecture invariants and the authorization matrix agree on the four fixed tiers', async () => {
  const dir = path.join(repoRoot, 'docs/architecture');
  const index = await readFile(path.join(dir, 'README.md'), 'utf8');
  const auth = await readFile(path.join(dir, 'authorization.md'), 'utf8');
  const protocol = path.join(repoRoot, 'crates/protocol/src');
  const api = await readFile(path.join(protocol, 'admin.rs'), 'utf8');
  const worker = await readFile(path.join(protocol, 'trust.rs'), 'utf8');
  const variants = (body) => [...body.matchAll(/^\s*([A-Z]\w*),/gm)].map((m) => m[1].toLowerCase());
  const tiers = new Set([
    ...variants(api.match(/pub enum ApiCredentialTier \{([^}]+)\}/)[1]),
    ...variants(worker.match(/pub enum PermissionTier \{([^}]+)\}/)[1]),
  ]);
  const matrix = auth.split('## Principals and Permission Tiers')[1].split('\n## ')[0];
  const rows = [...matrix.matchAll(/^\| `([a-z]+)` \|/gm)].map((m) => m[1]);
  const fixed = index.split('\n').find((line) => line.includes('only fixed'));
  assert.equal(tiers.size, 4);
  assert.deepEqual(rows.sort(), [...tiers].sort());
  assert.deepEqual([...fixed.matchAll(/`([a-z]+)`/g)].map((m) => m[1]).sort(), rows);
  assert.match(index, /Four-tier authorization.*authorization\.md#principals-and-permission-tiers/);
  assert.doesNotMatch(index, /three-tier authorization/i);
});

test('navigation rejects repeated sources and colliding destinations before publication', async () => {
  const section = { title: 'Guides', dir: 'docs/guides', recursive: true, indexFile: 'start.md' };
  for (const [sections, files, error] of [
    [[section, section], ['start.md'], /Duplicate guide source/],
    [[{ ...section, order: ['start.md', 'start.md'] }], ['start.md'], /repeats a navigation file/],
    [[section], ['start.md', 'index.md'], /Duplicate guide output index.html/],
    [[section], ['a-b.md', 'a/b.md'], /Duplicate guide output a-b.html/],
  ]) {
    const root = await fixture(sections, Object.fromEntries(files.map(f => [`docs/guides/${f}`, '# Test'])));
    assert.match(buildFailure(root), error);
  }
});

test('landing handoff presets reference checked-in documentation and the standalone Skill', async () => {
  const html = await readFile(path.join(repoRoot, 'site/index.html'), 'utf8');
  const js = await readFile(path.join(repoRoot, 'site/main.js'), 'utf8');
  const sources = `${html}\n${js}`.match(/(?:docs\/[\w./-]+\.md|skills\/[\w/-]+)/g) || [];
  assert.ok(sources.length, 'no handoff sources found');
  for (const name of sources) {
    const file = name.startsWith('skills/') ? `${name}/SKILL.md` : name;
    assert.ok((await stat(path.join(repoRoot, file))).isFile(), file);
  }
  assert.doesNotMatch(html, /href="\.\/docs\/[^"#]+\.html/);
});
