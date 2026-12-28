// Local-only file bytes, synthetic device labels and a short cursor page.
import { HubApiError } from '../src/api/http';
import { makeDeliverable } from '../src/test/fixtures';
import { artifact, now } from './sample-data';

export function statusSample(source, sample) {
  const client = source.clientRef.current;
  client.listAdminCredentials = async () => {
    if (sample === 'denied') throw new HubApiError(403, 'Forbidden', 'Admin access required.');
    return { credentials: ['Build observer', 'integration-'.repeat(5), 'Office workstation', ''].map((label, i) => ({
      credentialId: `adm_example_device_0${i}`, tier: ['readonly', 'owner', 'admin', 'readonly'][i], label, createdAtMs: now - i * 86400000,
    })) };
  };
  if (sample !== 'status') return source;
  const task = source.records.get('job0');
  task.deliverable.artifacts = [
    { ...artifact.file, name: `核对🧪${'a'.repeat(241)}.png` },
    { ...artifact.file, id: 'second', name: 'comparison.png' },
    ...Array.from({ length: 12 }, (_, i) => ({
      id: `doc${i}`, name: i ? `Platform verification ${i}.pdf` : `${'build'.repeat(48)}-report.md`,
      mediaType: i ? 'application/pdf' : 'text/markdown', sizeBytes: i ? 12400000 : 32,
      sha256: (i ? 'c' : 'a').repeat(64), sourceRoundNumber: 1 + i % 3,
    })),
  ];
  source.records.get('job1').deliverable = makeDeliverable();
  client.getTaskArtifact = async (_, id) => {
    if (id.startsWith('doc')) throw new HubApiError(404, 'NotFound', 'Missing file');
    return artifact.blob;
  };
  const messages = ['[blocked] Waiting on review', '[failed] Verify build', '[merged] Release notes', 'Earlier notice'].map((markdown, i) => ({
    id: `notice${i}`, taskId: 'job0', senderWorkerId: 'node0', markdown, readAtMs: null, createdAtMs: now - (i + 2) * 3600000,
  }));
  const head = client.listInbox;
  client.listInbox = async cursor => {
    if (cursor) return { messages: messages.slice(3), nextCursor: null };
    const [decision] = (await head()).messages;
    decision.decision.choices[1].label = `Release ${'candidate'.repeat(20)}`;
    return { messages: [decision, ...messages.slice(0, 3)], nextCursor: 'older' };
  };
  client.getInboxSummary = async () => ({ tasks: [{ taskId: 'job0', pendingDecisionCount: 1, unreadNoticeCount: 4 }], nextCursor: null });
  client.setInboxRead = async () => { throw new Error('Read marker unavailable'); };
  return source;
}
