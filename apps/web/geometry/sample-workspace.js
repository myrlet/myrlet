// In-memory Hub source and client used by the workspace geometry fixture.
import { previews } from './preview-sample';
import { statusSample } from './status-sample';
import { adminSample } from './admin';
import { HubApiError } from '../src/api/http';
import { makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker, workerDetail } from '../src/test/fixtures';
import { artifact, blocked, finished, large, now, running, spans, stats, usage } from './sample-data.js';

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

function longContent(hash, link) {
  let input = { evidence: `deep-leaf 🧑‍💻 核对 ${hash}`, [`parameter_${hash}`]: 'verified' };
  for (let i = 0; i < 64; i++) input = { child: input };
  const columns = Array.from({ length: 16 }, (_, i) => `平台 ${i + 1}`);
  const report = [
    '## Release',
    `| SHA | Build |\n| --- | --- |\n| ${hash} | ${link} |`,
    '```\n' + 'a09cfe16'.repeat(512) + '\n```',
    [columns, columns.map(() => '---'), columns.map(() => '检查通过 🧪')].map(row => row.join(' | ')).join('\n'),
  ].join('\n\n');
  const file = { ...artifact.file, name: `核对🧪${'a'.repeat(241)}.png` }; // 255 UTF-8 bytes
  return { input, report, file };
}

export function workspace(count, sample) {
  const empty = sample === 'empty';
  const long = sample === 'long';
  const hash = 'a09cfe16'.repeat(80);
  const link = `https://example.invalid/builds/${hash}`;
  const content = long ? longContent(hash, link) : null;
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
    title: long && i === 0 ? '服务端状态核对🧑‍💻'.repeat(36) + link : ['Analyze changes', 'Check platform targets', 'Review failure paths', 'Refresh catalog'][i % 4],
    claimedWorkerId: w.workerId, workerOnline: w.online, handle: `work-${i}`, rounds: stats, activityCount: 12,
  }));
  const done = sample === 'metrics' ? { ...finished, rounds: { ...stats, current: null, observed: 2 } } : finished;
  if (!empty) tasks.push(done, blocked('held', 'job0', 'Publish release notes'), makeSnapshot('queued', { title: 'Verify output', createdAtMs: now - 80000, updatedAtMs: now - 80000 }));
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
  if (sample === 'preview') tasks[0].title = 'Review release packages';
  if (sample === 'attention') {
    for (let i = 1; i <= 4; i++) tasks.push({ ...finished, id: `failed-${i}`, rootTaskId: `failed-${i}`,
      title: `Check platform ${i}`, handle: `platform-verification-${i}` });
  }
  if (sample === 'board') tasks.splice(0, tasks.length, ...large);
  const records = new Map(tasks.map(task => [task.id, makeTaskRecord(task.id, {
    ...task, task: {
      spaceId: task.spaceId, title: task.title, handle: task.handle, prompt: 'Inspect changes and report compatibility.',
      ...(content && { input: content.input }),
    },
    deliverable: makeDeliverable({
      result: { markdown: content?.report ?? 'Platform checks passed.', recordedAtMs: now, sha256: 'a'.repeat(64) },
      artifacts: [content?.file ?? artifact.file],
    }),
  })]));
  if (sample === 'attention') {
    for (const record of records.values()) {
      if (!record.id.startsWith('failed-')) continue;
      record.run = { executorKind: 'codex', model: null, sessionId: null, startedAtMs: record.createdAtMs,
        endedAtMs: record.finishedAtMs, endOutcome: 'failed' };
      record.deliverable = makeDeliverable();
    }
  }
  if (sample === 'preview') {
    records.get('job0').deliverable.artifacts.push(...previews.map(row => row.file));
  }
  let message = {
    id: 'decision', senderWorkerId: 'node0', taskId: 'job0', createdAtMs: now - 1870000, readAtMs: null,
    markdown: 'Choose a branch', decision: { choices: [{ id: 'a', label: 'Main' }, { id: 'b', label: 'Release' }] },
  };
  const prompt = { id: 'hub', name: 'myrlet', createdAtMs: now, updatedAtMs: now, isDefault: true };
  const guidance = '## Release checks\n\nReview platform compatibility and report the verification results.';
  const board = revision => `## Release\n\nReview build ${revision}\n\n## Checks\n\n${'Verify the platform.\n\n'.repeat(32)}### Artifacts\n\nReview checksums.`;
  const deliveries = [
    [{ target: 'task:job1', outcome: 'appended' }, { target: 'task:missing', outcome: 'rejected' }],
    [{ target: 'task:job2', outcome: 'appended' }],
    [],
  ];
  if (sample === 'metrics') {
    const record = records.get(done.id);
    record.claimedAtMs = now - 600000;
    record.task.role = 'dev';
    // Usage goes through the JSON transport directly, not a HubClient method.
    window.fetch = async url => {
      if (url !== '/v1/stats/usage?spaceId=general') throw new Error(`Unexpected request: ${url}`);
      return Response.json({ spaceId: 'general', generatedAtMs: now, tasks: { total: tasks.length },
        rounds: { total: 14, durationMs: { median: 160000 } }, tokens: { cacheHitRate: .5 } });
    };
  }
  const client = {
    baseUrl: '',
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
    getTaskArtifact: async (_, id) => previews.find(row => row.file.id === id)?.blob ?? artifact.blob,
    listRoles: async () => ({ roles: [role] }),
    listSpaceGrants: async () => ({ grants: [] }),
    listSpaceMessages: async spaceId => ({ nextCursor: null, messages: empty ? [] : ['PR 42 ready', 'Check artifacts', 'Review PR 43'].map((markdown, i) => ({
      id: `msg${i}`, spaceId, senderKind: 'task', taskId: 'job0', senderWorkerId: 'node0', markdown: long && i === 0 ? link : markdown, createdAtMs: now - (i + 1) * 60000,
      mentions: deliveries[i].map(d => d.target), deliveries: deliveries[i], inInbox: false, visibility: 'space',
    })) }),
    getDocument: async id => ({ id, spaceId: 'general', revision: 3, markdown: content?.report ?? board(3), updatedAtMs: now, updatedBy: actor }),
    listDocumentRevisions: async () => ({ revisions: [2, 1].map(revision => ({
      revision, markdown: board(revision), savedAtMs: now - (3 - revision) * 60000, updatedBy: actor,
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
    })) : [{ id: 'general', name: 'General', createdAtMs: 1, updatedAtMs: now }],
    snapshot: { tasks, workers, generatedAtMs: now, tasksTruncated: false, totalTasks: tasks.length },
    selectedTree: null, detailLoading: false, detailError: null, lastSyncedAtMs: now,
    fetchWorkerDetail: async id => workerDetail(workers.find(w => w.workerId === id)),
    capabilities: [], settings: { requireWorkerApproval: false }, settingsError: null,
    adminAuthorization: sample === 'restricted' ? 'denied' : 'confirmed',
    logoutError: null, logoutPending: false, notificationAlerts: [], activityHint: null, refresh: async () => {}, refreshSnapshot: async () => {}, failSession: () => {},
  };
  if (['status', 'readonly', 'denied'].includes(sample)) return statusSample(source, sample);
  return sample === 'admin' || sample === 'restricted' ? adminSample(source) : source;
}
