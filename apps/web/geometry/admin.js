// Long, non-secret records for the settings workbench. All reads stay in this document.
import { HubApiError } from '../src/api/http';

export function adminSample(source) {
  const now = Date.now();
  const id = 'release'.repeat(9);
  const spaces = [
    ...['general', id].map((id, i) => ({ id, name: `Platform / Release Engineering / Dependency Verification / ${i ? 'Staging' : 'Production'}` })),
    ...Array.from({ length: 18 }, (_, i) => ({ id: `lab-${i}`, name: `Integration lab ${i}` })),
  ].map(space => ({ ...space, createdAtMs: now, updatedAtMs: now }));
  const code = 'build'.repeat(32);
  const markdown = `## Verification\n\nCheck the release manifest against the signed build. Report differences by platform and include the exact revision.\n\n### Artifacts\n\n- Confirm the architecture.\n- Review any missing platform entries.\n\n\`\`\`\n${code}\n\`\`\``;
  const prompts = [
    { id: 'hub', name: 'myrlet', text: markdown, isDefault: true },
    { id: `space:${id}`, name: id, text: `${markdown}\n\n${'Compare with the last successful release. '.repeat(60)}`, isDefault: false },
  ].map(p => ({ ...p, createdAtMs: now, updatedAtMs: now, byteLength: p.text.length }));
  const capabilities = Array.from({ length: 16 }, (_, i) => ({ name: `macos-signing-environment-${i}`,
    description: 'The host can reach the signing service over the private network.', createdAtMs: now }));
  const client = source.clientRef.current;
  const { listRoles, getDocument } = client;
  Object.assign(client, {
    listSpaces: async () => ({ spaces }),
    listSchedules: async () => ({ schedules: [{ id: 'verify', name: 'Release verification', enabled: true,
      nextTriggerAtMs: now + 3600000, repeatEverySeconds: 86400, definition: { title: 'Review', prompt: 'Inspect release artifacts.' } }] }),
    listWebhookDeliveries: async () => ({ deliveries: [] }),
    listWebhooks: async () => ({ webhooks: [] }),
    listAdminCredentials: async () => ({ credentials: [] }),
    listPrompts: async () => ({ prompts }),
    getPrompt: async key => {
      const record = prompts.find(p => p.id === key);
      if (!record) throw new HubApiError(404, 'NotFound', 'Not configured');
      return record;
    },
    listRoles: async () => {
      const { roles } = await listRoles();
      return { roles: [{ ...roles[0], routing: { requiredCapabilities: capabilities.map(c => c.name) } }] };
    },
    getDocument: async key => ({ ...await getDocument(key), revision: 1002, markdown: `## Release\n\nReady for review\n${code}\n${markdown}` }),
    listDocumentRevisions: async () => ({ revisions: [1001, 1000, 999, 998, 997].map(revision => ({
      revision, markdown: `## Release\n\nReview build ${revision}\n${markdown}`, savedAtMs: now - (1002 - revision) * 60000, updatedBy: { kind: 'admin' },
    })) }),
  });
  return { ...source, spaces, capabilities: { capabilities, loading: false, error: null, reload: async () => {},
    remove: async () => { throw new HubApiError(409, 'Conflict', 'In use'); } } };
}
