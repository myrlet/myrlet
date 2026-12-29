import { audit } from './probe';
import { useCallback, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { ToastStack } from '../src/components/ToastStack';
import { useToasts } from '../src/state/useToasts';
import { AuthenticatedWorkspace } from '../src/components/AuthenticatedWorkspace';
import { TaskGraphView } from '../src/components/TaskGraphView';
import { ActivityWaterfall } from '../src/components/taskDetail/activity/ActivityWaterfall';
import { useWorkspaceStore } from '../src/state/useWorkspaceStore';
// Match the built chunk order: the shared dialog defaults precede the phone workbench sizing.
import '../src/shared/ui/panel-layout.css';
import '../src/components/taskDetail/task-workbench.css';
import '../src/components/taskDetail/raw-logs.css';
import { cards, graph, large, spans } from './sample-data';
import { workspace } from './sample-workspace';

const noop = () => {};
function Desk({ count, sample }) {
  const [source] = useState(() => workspace(count, sample));
  const [selected, select] = useState(null);
  const selectTask = useCallback(async id => select(id), []);
  const hub = { ...source, selectTask, selectedTask: source.records.get(selected) ?? null };
  const { toasts, dismissToast, pauseToast, resumeToast, notify } = useToasts();
  return <>
    <AuthenticatedWorkspace hub={hub} baseUrl="" theme="system" onChangeTheme={noop} notify={notify} />
    <ToastStack toasts={toasts} onDismiss={dismissToast} onPause={pauseToast} onResume={resumeToast} />
  </>;
}

function Sample({ name }) {
  const tasks = { cards, graph, large }[name];
  if (!tasks && name !== 'trace') return <Desk count={name === 'workers' ? 12 : 4} sample={name} />;
  return <div className="workspace-root">
    <div className="workspace-stage">
      {tasks ? <TaskGraphView tasks={tasks} allTasks={tasks} workers={[]} scopeKey={name}
        filterActive={false} activeStatusLabel={null} onClearFilter={noop} controlsRef={{ current: null }}
        onSelectTask={id => useWorkspaceStore.getState().locateTask(id)} onClearSelection={noop} />
        : <div className="bench-reader detail-body"><ActivityWaterfall items={spans} onCopyText={noop} onLocateInStream={noop} /></div>}
    </div>
  </div>;
}

const root = createRoot(document.getElementById('root'));
const name = new URLSearchParams(location.search).get('sample');
if (name === 'readonly') {
  const meta = document.createElement('meta');
  meta.name = 'myrlet-read-only';
  meta.content = 'true';
  document.head.append(meta);
}
if (name === 'cold') {
  // Exercise App's actual restore timeout and retry without touching a Hub.
  const { default: App } = await import('../src/App');
  let first = true;
  window.fetch = async (url, init) => {
    const path = new URL(url, location.href).pathname;
    if (path === '/v1/events') {
      if (first) {
        first = false;
        return new Promise((_, reject) => init.signal.addEventListener('abort', () => reject(init.signal.reason), { once: true }));
      }
      return new Response(null, { status: 401 });
    }
    throw new Error(`Unexpected request: ${path}`);
  };
  root.render(<App />);
} else {
  root.render(<Sample name={name} />);
}

window.audit = audit;
