import { execFile } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const url = 'http://127.0.0.1:5192/geometry/';
const root = fileURLToPath(new URL('../', import.meta.url));
const reuse = process.env.MYRLET_EGO_SPACE;
const space = reuse || `Myrlet geometry ${process.pid}`;

function ego(command, input = '') {
  return new Promise((resolve, reject) => {
    const proc = execFile('ego-browser', [command], { maxBuffer: 1024 * 1024 }, (error, stdout, stderr) => {
      if (error) reject(new Error(`${stdout}${stderr}`.slice(-1500) || error.message));
      else resolve(stdout + stderr);
    });
    proc.stdin.end(input);
  });
}

async function preview() {
  let response;
  try {
    response = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(3000) });
  } catch (error) {
    if (error.cause?.code !== 'ECONNREFUSED') throw error;
    const { createServer } = await import('vite');
    const server = await createServer({ root, server: { host: '127.0.0.1', port: 5192, strictPort: true } });
    await server.listen();
    return server;
  }
  if (!response.ok || !(await response.text()).includes('<title>Myrlet geometry fixture</title>')) {
    throw new Error(`Port 5192 is not the Myrlet geometry preview. Leave the existing service untouched.`);
  }
}

async function run() {
  const { values } = parseArgs({ options: {
    width: { type: 'string' }, zoom: { type: 'string' }, theme: { type: 'string' }, group: { type: 'string' }, help: { type: 'boolean' },
  } });
  const groups = ['home', 'lanes', 'settings', 'chat', 'documents', 'inbox', 'task', 'relations', 'density', 'map', 'workers', 'spans',
    'extremes', 'interrupt', 'duty', 'scope', 'filtered', 'micro', 'long', 'restore', 'empty', 'access', 'reader', 'admin'];
  if (values.help) {
    console.log(`npm run test:geometry [-- --width 1920|1440|768|390 --zoom .9|1.1|1.25 --theme light|dark --group NAME]
--zoom models the effective CSS viewport and DPR, not browser chrome or pinch zoom.
Requires installed Web dependencies, Ego Lite and ego-browser on PATH.
Reuses the 127.0.0.1:5192 Vite preview or starts a temporary one. No Hub required.
Unfiltered runs also repeat the long-text group at 90%, 110% and 125% on 1440px.
Runs all groups unless filtered: ${groups.join(', ')}.
Exit 0: passed; 1: scenario failed or blocked; 2: invalid arguments or environment.`);
    return 0;
  }
  if (values.group != null && !groups.includes(values.group)) throw new Error('Unknown --group. See --help.');
  const zoom = values.zoom ? Number(values.zoom) : 1;
  if (!Number.isFinite(zoom) || zoom < .5 || zoom > 2) throw new Error('Expected --zoom between .5 and 2');
  const widths = [1920, 1440, 768, 390].filter(w => !values.width || String(w) === values.width);
  const themes = ['light', 'dark'].filter(t => !values.theme || t === values.theme);
  if (!widths.length || !themes.length) throw new Error('Expected --width 1920|1440|768|390 and --theme light|dark');
  const files = ['scenes.js', 'inspection.js', 'resilience.js', 'admin-scenes.js'];
  const script = (await Promise.all(files.map(file => readFile(new URL(file, import.meta.url), 'utf8')))).join('\n');
  await ego('skill');
  const server = await preview();
  let total = 0, passed = 0, checks = 0;
  try {
    const runs = widths.flatMap(width => themes.map(theme => ({ width, theme, zoom, group: values.group })));
    if (!values.group && !values.width && !values.theme && !values.zoom) {
      for (const ratio of [.9, 1.1, 1.25]) {
        for (const theme of themes) runs.push({ width: 1440, theme, zoom: ratio, group: 'long' });
      }
    }
    for (const run of runs) {
      const label = `${run.width}/${run.theme}${run.zoom === 1 ? '' : ` @${Number((run.zoom * 100).toFixed(2))}%`}`;
      const options = { space, url, ...run, create: !reuse && !total };
      const output = await ego('nodejs', `const options = ${JSON.stringify(options)};\n${script}\nconsole.log('GEOMETRY ' + JSON.stringify(result));`);
      const line = output.split('\n').find(line => line.startsWith('GEOMETRY '));
      if (!line) throw new Error(`Missing Ego result for ${label}: ${output.slice(-400)}`);
      const result = JSON.parse(line.slice('GEOMETRY '.length));
      if (!result.total || (!run.group && result.total !== 111) || (run.group === 'long' && result.total !== 5)) {
        throw new Error(`${label} incomplete scenario manifest: ${result.total}`);
      }
      console.log(`${label}: ${result.passed}/${result.total} scenes, ${result.checks} checks`);
      for (const error of result.errors) console.error(`${label} ${error}`);
      total += result.total;
      passed += result.passed;
      checks += result.checks;
    }
    console.log(`Geometry: ${passed}/${total} scenes, ${checks} checks`);
    if (!reuse) await ego('nodejs', `const task = await useTaskSpace(${JSON.stringify(space)}); await task.finish({keep: []});`);
    return passed === total ? 0 : 1;
  } finally {
    await server?.close();
  }
}

try {
  process.exitCode = await run();
} catch (error) {
  console.error('Geometry environment:', error.message);
  process.exitCode = 2;
}
