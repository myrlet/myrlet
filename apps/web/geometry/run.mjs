import { execFile } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { SCRIPT_FILES, formatRunLabel, helpText, resolvePlan, validateRunResult } from './suite.mjs';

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

async function loadScript() {
  const fragments = await Promise.all(SCRIPT_FILES.map(file => readFile(new URL(file, import.meta.url), 'utf8')));
  return fragments.join('\n');
}

async function run() {
  const { values } = parseArgs({ options: {
    width: { type: 'string' }, zoom: { type: 'string' }, theme: { type: 'string' }, group: { type: 'string' }, help: { type: 'boolean' },
  } });
  if (values.help) {
    console.log(helpText());
    return 0;
  }
  const plan = resolvePlan(values);
  const script = await loadScript();
  await ego('skill');
  const server = await preview();
  let total = 0, passed = 0, checks = 0;
  try {
    for (const run of plan.runs) {
      const label = formatRunLabel(run);
      const options = { space, url, ...run, create: !reuse && !total };
      const output = await ego('nodejs', `const options = ${JSON.stringify(options)};\n${script}\nconsole.log('GEOMETRY ' + JSON.stringify(result));`);
      const line = output.split('\n').find(line => line.startsWith('GEOMETRY '));
      if (!line) throw new Error(`Missing Ego result for ${label}: ${output.slice(-400)}`);
      const result = JSON.parse(line.slice('GEOMETRY '.length));
      validateRunResult(run, result, label);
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
