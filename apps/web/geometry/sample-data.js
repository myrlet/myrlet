// Static task, graph, activity and artifact samples shared by the geometry fixture.
import { emptyRoundStats, makeSnapshot } from '../src/test/fixtures';

export const now = Date.now();
export const usage = { inputTokens: 20000, outputTokens: 3000, cacheWriteTokens: null, cacheReadTokens: 8900, reasoningTokens: null };
export const stats = emptyRoundStats({ current: 3, observed: 3, settled: 2, completedSteps: 7, knownSteps: 12, activeMs: 80000, usage });
const title = '检查长任务与并发条件 · Verify ' + 'distributed-build-queue-'.repeat(6);
export const running = (id, overrides) => makeSnapshot(id, {
  title, status: 'running', workerOnline: true, claimedWorkerId: 'node0', slotId: 'slot-1',
  executorKind: 'claude', createdAtMs: now - 580000, updatedAtMs: now - 2000, ...overrides,
});
export const finished = makeSnapshot('done', { title: 'Archive test results', status: 'finished',
  createdAtMs: now - 800000, updatedAtMs: now - 60000, finishedAtMs: now - 60000 });

export const cards = [
  running('long', { workerOnline: false }), running('steps', { rounds: stats, activityCount: 56 }),
  running('live', { title: 'Inspect release', rounds: stats }), running('block', { workerOnline: false, rounds: stats, handle: 'check-releases' }),
  { ...finished, title }, running('title'),
];

export function blocked(id, parent, name) {
  return makeSnapshot(id, { title: name, status: 'held', dependencies: [{ taskId: parent, condition: 'finished' }],
    blockedBy: [{ taskId: parent, status: 'running', condition: 'finished' }], createdAtMs: now - 300000, updatedAtMs: now - 30000 });
}

export const graph = [running('source'), blocked('next', 'source', 'Publish release notes'), makeSnapshot('wait')];

export const large = Array.from({ length: 240 }, (_, i) => {
  const id = `sample-${i}`;
  const name = `Batch ${String(i + 1).padStart(3, '0')} · ${['Analyze inputs', 'Verify artifacts', 'Check queue'][i % 3]}`;
  const task = i % 3 === 1 ? blocked(id, `sample-${i - 1}`, name) : makeSnapshot(id, { title: name, status: i % 3 ? 'queued' : 'running' });
  return { ...task, createdAtMs: now - 100000 - i, updatedAtMs: now - i * 10 };
});

export const spans = Array.from({ length: 1200 }, (_, i) => ({
  kind: 'toolCall', seq: i + 1, timestampMs: now - 1300000 + i * 1000, roundNumber: 1 + Math.floor(i / 120),
  data: { status: 'completed', name: `read ${i + 1}`, input: `sample ${i}`, output: 'Local result',
    isError: i % 113 === 0, durationMs: i % 6 === 0 ? null : 110 + i % 5 * 70 },
}));

// A long unbroken tool label and nested, multiline evidence on a page boundary.
spans[1000].data = { ...spans[1000].data, name: 'inspect_' + 'dependency_'.repeat(18),
  input: { targets: [{ options: { parameters: { path: 'release/'.repeat(240) } } }] },
  output: 'worker completed check\n'.repeat(140),
};

// A real local PNG, including the digest checked by the artifact reader.
async function image() {
  const canvas = document.createElement('canvas');
  canvas.width = 288;
  canvas.height = 100;
  const ctx = canvas.getContext('2d');
  ctx.fillStyle = '#172531';
  ctx.fillRect(0, 0, 288, 100);
  ctx.fillStyle = 'white';
  ctx.font = '16px sans-serif';
  ctx.fillText('Local artifact · 288 × 100 PNG', 18, 56);
  const blob = await new Promise(resolve => canvas.toBlob(resolve));
  const digest = await crypto.subtle.digest('SHA-256', await blob.arrayBuffer());
  const sha256 = Array.from(new Uint8Array(digest), x => x.toString(16).padStart(2, '0')).join('');
  return { blob, file: { id: 'local', name: 'review.png', sizeBytes: blob.size, mediaType: 'image/png', sha256, sourceRoundNumber: 2 } };
}

export const artifact = await image();
