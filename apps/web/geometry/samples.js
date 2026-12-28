import { adminSample } from './admin';
import { HubApiError } from '../src/api/http';
import { emptyRoundStats, makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker, workerDetail } from '../src/test/fixtures';

const now = Date.now();
const usage = { inputTokens: 20000, outputTokens: 3000, cacheWriteTokens: null, cacheReadTokens: 8900, reasoningTokens: null };
const stats = emptyRoundStats({ current: 3, observed: 3, settled: 2, completedSteps: 7, knownSteps: 12, activeMs: 80000, usage });
const title = '检查长任务与并发条件 · Verify ' + 'distributed-build-queue-'.repeat(6);
const running = (id, overrides) => makeSnapshot(id, {
  title, status: 'running', workerOnline: true, claimedWorkerId: 'node0', slotId: 'slot-1',
  executorKind: 'claude', createdAtMs: now - 580000, updatedAtMs: now - 2000, ...overrides,
});
const finished = makeSnapshot('done', { title: 'Archive test results', status: 'finished',
  createdAtMs: now - 800000, updatedAtMs: now - 60000, finishedAtMs: now - 60000 });
export const cards = [
  running('long', { workerOnline: false }), running('steps', { rounds: stats, activityCount: 56 }),
  running('live', { title: 'Inspect release', rounds: stats }), running('block', { workerOnline: false, rounds: stats, handle: 'check-releases' }),
  { ...finished, title }, running('title'),
];
function blocked(id, parent, name) {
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
const artifact = await image();
const actor = { kind: 'admin' };
const role = {
  promptKey: null, spaceId: null, name: 'reviewer', description: 'Verify platform compatibility',
  tags: 'web design review integration build infra frontend charts quality agent narrow workspace macOS Linux dark light'.split(' '),
  routing: { requiredCapabilities: ['node', 'tools'], preferredWorkerId: 'node0' },
  execution: { preferredModel: 'local', completionPolicy: 'manual' }, createdAtMs: now, updatedAtMs: now,
};
function rounds(taskId) {
  const offset = Number(taskId.slice(3)) * 9000 || 0;
  return [1, 2, 3].map(number => ({
    taskId, number, startedAtMs: now - 560000 + offset + (number - 1) * 185000,
    endedAtMs: number === 3 ? null : now - 575000 + offset + number * 180000,
    reason: number === 3 ? null : 'idle', requestId: null, usage: number === 1 ? null : usage,
    completedSteps: 2, knownSteps: 4, hasResult: number < 3, ...(number > 1 && { toolCallCount: number * 2 }),
  }));
}

function edgeRounds(id) {
  const count = id === 'job1' ? 1 : 20;
  return Array.from({ length: count }, (_, i) => {
    const startedAtMs = now - (count - i) * 750000;
    const live = i === count - 1;
    return { ...rounds(id)[0], number: i + 1, startedAtMs, reason: live ? null : 'idle',
      endedAtMs: live ? null : startedAtMs + [10, 720000, 1200, 80000][i % 4],
      usage: i % 3 ? usage : null, hasResult: !live, ...(i % 4 && { toolCallCount: i * 4 }) };
  });
}

export function workspace(count, sample) {
  const empty = sample === 'empty';
  const long = sample === 'long';
  const hash = 'a09cfe16'.repeat(80);
  const link = `https://example.invalid/builds/${hash}`;
  const report = `## Release\n\n| SHA | Build |\n| --- | --- |\n| ${hash} | ${link} |`;
  const activity = long ? [{ ...spans[1000], data: { ...spans[1000].data, input: { ['parameter_' + hash]: link } } },
    ...spans.slice(-11)] : spans;
  let failActivity = sample === 'fault';
  const offline = sample === 'offline';
  const duty = sample === 'duty';
  const extremes = sample === 'extremes' || duty;
  const history = id => extremes && id.startsWith('job') ? edgeRounds(id) : rounds(id);
  const workers = empty ? [] : Array.from({ length: count }, (_, i) => makeWorker(`node${i}`, {
    name: `compute-${String(i + 1).padStart(2, '0')}`, online: i !== count - 1, activeTasks: 1, lastSeenAtMs: now - 5000,
  }));
  const tasks = empty ? [] : workers.map((w, i) => running(`job${i}`, {
    title: long && i === 0 ? '服务端状态核对'.repeat(36) + link : ['Analyze changes', 'Check platform targets', 'Review failure paths', 'Refresh catalog'][i % 4],
    claimedWorkerId: w.workerId, workerOnline: w.online, handle: `work-${i}`, rounds: stats, activityCount: 12,
  }));
  if (!empty) tasks.push(finished, blocked('held', 'job0', 'Publish release notes'), makeSnapshot('queued', { title: 'Verify output', createdAtMs: now - 80000, updatedAtMs: now - 80000 }));
  if (extremes) {
    for (const task of tasks.filter(t => t.status === 'running')) {
      const n = history(task.id).length;
      task.rounds = { ...stats, current: n, observed: n, settled: n - 1 };
      task.createdAtMs = now - n * 750000;
    }
    tasks.push(makeSnapshot('other', { spaceId: 'other', title: 'Check staging', status: 'queued', createdAtMs: now - 80000, updatedAtMs: now - 80000 }));
  }
  if (duty) {
    tasks[0].activityCount = 180;
    tasks.push(running('stage-run', { title: 'Staging smoke test', spaceId: 'other', rounds: stats, slotId: 'slot-2' }));
  }
  if (sample === 'board') tasks.splice(0, tasks.length, ...large);
  const records = new Map(tasks.map(task => [task.id, makeTaskRecord(task.id, {
    ...task, task: { spaceId: task.spaceId, title: task.title, handle: task.handle, prompt: 'Inspect changes and report compatibility.' },
    deliverable: makeDeliverable({ result: { markdown: long ? report : 'Platform checks passed.', recordedAtMs: now, sha256: 'a'.repeat(64) }, artifacts: [artifact.file] }),
  })]));
  let message = {
    id: 'decision', senderWorkerId: 'node0', taskId: 'job0', createdAtMs: now - 1870000, readAtMs: null,
    markdown: 'Choose a branch', decision: { choices: [{ id: 'a', label: 'Main' }, { id: 'b', label: 'Release' }] },
  };
  const prompt = { id: 'hub', name: 'myrlet', createdAtMs: now, updatedAtMs: now, isDefault: true };
  const guidance = '## Release checks\n\nReview platform compatibility and report the verification results.';
  const client = {
    listPrompts: async () => ({ prompts: [{ ...prompt, byteLength: guidance.length }] }),
    getPrompt: async id => {
      if (id !== prompt.id) throw new HubApiError(404, 'NotFound', 'Not configured');
      return { ...prompt, text: guidance };
    },
    getTask: async id => ({ task: records.get(id), related: [], relatedTruncated: false }),
    getTaskRounds: async id => ({ rounds: history(id), nextAfter: null }),
    getTaskRound: async (id, n) => ({ ...history(id)[n - 1], progress: null, result: 'Checked' }),
    getTaskActivity: async (id, after, limit = 200) => {
      // Background observations read 100 items; fail only the first reader page.
      if (failActivity && id === 'job0' && limit === 200) {
        failActivity = false;
        throw new Error('Activity request timed out.');
      }
      const total = duty && id === 'job0' ? 180 : 12;
      const items = activity.slice(-total).map((item, i) => ({ ...item, seq: i + 1, roundNumber: total === 180 ? 20 : 3 }))
        .slice(after ?? 0, (after ?? 0) + limit);
      const nextSeq = items.at(-1)?.seq ?? null;
      return { taskId: id, items, nextSeq, truncated: nextSeq != null && nextSeq < total };
    },
    getTaskArtifact: async () => artifact.blob,
    listRoles: async () => ({ roles: [role] }),
    listSpaceGrants: async () => ({ grants: [] }),
    listSpaceMessages: async spaceId => ({ nextCursor: null, messages: empty ? [] : ['PR 42 ready', 'Check artifacts', 'Review PR 43'].map((markdown, i) => ({
      id: `msg${i}`, spaceId, senderKind: 'task', taskId: 'job0', senderWorkerId: 'node0', markdown: long && i === 0 ? link : markdown, createdAtMs: now - (i + 1) * 60000,
      mentions: [], deliveries: [], inInbox: false, visibility: 'space',
    })) }),
    getDocument: async id => ({ id, spaceId: 'general', revision: 3, markdown: long ? report : '## Release\n\nReview build 3', updatedAtMs: now, updatedBy: actor }),
    listDocumentRevisions: async () => ({ revisions: [2, 1].map(revision => ({
      revision, markdown: `## Release\n\nReview build ${revision}`, savedAtMs: now - (3 - revision) * 60000, updatedBy: actor,
    })) }),
    listInbox: async () => ({ messages: empty ? [] : [message], nextCursor: null }),
    getInboxSummary: async () => ({ tasks: empty ? [] : [{ taskId: 'job0', pendingDecisionCount: message.answer ? 0 : 1, unreadNoticeCount: 0 }], nextCursor: null }),
    setInboxRead: async (_, read) => { message = { ...message, readAtMs: read ? now : null }; },
    answerInboxMessage: async (_, answer) => {
      message = { ...message, answer: { ...answer, answeredAtMs: now, answeredBy: actor, appendResult: {
        taskId: 'job0', operation: 'append', outcome: 'accepted', requestId: 'local', startsRound: true, roundNumber: 4,
      } } };
      return message;
    },
  };
  const source = {
    tasks, workers, records, clientRef: { current: client }, connection: offline ? 'reconnecting' : 'connected', session: { baseUrl: '' },
    refreshRevision: 0, workerRevision: 0, archiveRevision: 0, accessRevision: 0, inboxRevision: 0,
    spaces: extremes ? ['general', 'other'].map((id, i) => ({ id, createdAtMs: 1, updatedAtMs: now,
      name: `Platform / Release Engineering / Dependency Verification / ${i ? 'Staging' : 'Production'}`,
    })) : [{ id: 'general', name: 'General', createdAtMs: 1, updatedAtMs: now }], snapshot: null,
    selectedTree: null, detailLoading: false, detailError: null, lastSyncedAtMs: now,
    fetchWorkerDetail: async id => workerDetail(workers.find(w => w.workerId === id)),
    capabilities: [], settings: { requireWorkerApproval: false }, settingsError: null,
    adminAuthorization: sample === 'restricted' ? 'denied' : 'confirmed',
    logoutError: null, logoutPending: false, notificationAlerts: [], activityHint: null, refresh: async () => {}, refreshSnapshot: async () => {}, failSession: () => {},
  };
  return sample === 'admin' || sample === 'restricted' ? adminSample(source) : source;
}
