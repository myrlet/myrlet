import assert from 'node:assert/strict';
import { access, readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import {
  GROUPS, GROUP_NAMES, LONG_GROUP, SCRIPT_FILES, expectedResult, formatRunLabel,
  helpText, resolvePlan, validateRunResult,
} from './suite.mjs';

test('suite manifest preserves every geometry scenario group', () => {
  assert.equal(GROUPS.length, 24);
  assert.equal(new Set(GROUP_NAMES).size, GROUPS.length);
  assert.equal(expectedResult({}).total, 111);
  assert.equal(expectedResult({ group: 'long' }).total, 5);
  assert.equal(expectedResult({ group: 'admin' }).total, 17);
  for (const group of GROUPS) {
    assert.equal(new Set(group.scenes).size, group.scenes.length, group.name);
  }
  assert.ok(helpText().includes(GROUP_NAMES.join(', ')));
});

test('default plan keeps the full matrix and zoomed long runs', () => {
  const plan = resolvePlan({});
  assert.equal(plan.runs.length, 14);
  assert.deepEqual(plan.runs.slice(0, 8).map(run => `${run.width}/${run.theme}/${run.zoom}/${run.group ?? ''}`), [
    '1920/light/1/', '1920/dark/1/', '1440/light/1/', '1440/dark/1/',
    '768/light/1/', '768/dark/1/', '390/light/1/', '390/dark/1/',
  ]);
  assert.deepEqual(plan.runs.slice(8).map(formatRunLabel), [
    '1440/light @90%', '1440/dark @90%', '1440/light @110%',
    '1440/dark @110%', '1440/light @125%', '1440/dark @125%',
  ]);
});

test('filters resolve to the requested matrix without adding zoom reruns', () => {
  assert.deepEqual(resolvePlan({ width: '768', theme: 'dark', group: 'task' }).runs,
    [{ width: 768, theme: 'dark', zoom: 1, group: 'task' }]);
  assert.equal(resolvePlan({ zoom: '1.1' }).runs.length, 8);
  assert.equal(resolvePlan({ group: LONG_GROUP }).runs.length, 8);
});

test('invalid arguments keep the existing diagnostics', () => {
  assert.throws(() => resolvePlan({ group: 'unknown' }), /Unknown --group\. See --help\./);
  assert.throws(() => resolvePlan({ zoom: '3' }), /Expected --zoom between \.5 and 2/);
  assert.throws(() => resolvePlan({ width: '500' }), /Expected --width 1920\|1440\|768\|390 and --theme light\|dark/);
  assert.throws(() => resolvePlan({ theme: 'sepia' }), /Expected --width 1920\|1440\|768\|390 and --theme light\|dark/);
});

test('result validation accepts the manifest and reports exact differences', () => {
  const long = expectedResult({ group: LONG_GROUP });
  const valid = { total: 5, groups: { [LONG_GROUP]: { scenes: [...long.groups[LONG_GROUP]] } } };
  assert.equal(validateRunResult({ group: LONG_GROUP }, valid, '1440/light'), valid);

  assert.throws(() => validateRunResult({ group: LONG_GROUP }, { total: 4, groups: {} }, '1440/light'),
    /1440\/light incomplete scenario manifest: 4\/5 \(total 4 != 5; long: missing group\)/);
  const missingScene = { total: 5, groups: { [LONG_GROUP]: { scenes: long.groups[LONG_GROUP].slice(1) } } };
  assert.throws(() => validateRunResult({ group: LONG_GROUP }, missingScene, '1440/light'),
    /long: missing groupTitle/);
  const reordered = { total: 5, groups: { [LONG_GROUP]: { scenes: [...long.groups[LONG_GROUP]].reverse() } } };
  assert.throws(() => validateRunResult({ group: LONG_GROUP }, reordered, '1440/light'), /long: order expected/);
  const extraGroup = { total: 5, groups: { [LONG_GROUP]: { scenes: [...long.groups[LONG_GROUP]] }, extra: { scenes: ['x'] } } };
  assert.throws(() => validateRunResult({ group: LONG_GROUP }, extraGroup, '1440/light'), /extra: unexpected group/);

  // Older aggregate-only result objects still follow the original total rules.
  assert.equal(validateRunResult({}, { total: 111 }, '1440/light').total, 111);
  assert.throws(() => validateRunResult({}, { total: 110 }, '1440/light'), /incomplete scenario manifest: 110/);
  assert.equal(validateRunResult({ group: LONG_GROUP }, { total: 5 }, '1440/light').total, 5);
});

test('script fragments exist in load order', async () => {
  assert.deepEqual(SCRIPT_FILES.slice(0, 2), ['harness.js', 'actions.js']);
  for (const file of SCRIPT_FILES) {
    await access(fileURLToPath(new URL(file, import.meta.url)));
    assert.ok((await readFile(new URL(file, import.meta.url), 'utf8')).length > 0, file);
  }
});
