import { audit } from './probe';
import { useCallback, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { AuthenticatedWorkspace } from '../src/components/AuthenticatedWorkspace';
import { TaskGraphView } from '../src/components/TaskGraphView';
import { ActivityWaterfall } from '../src/components/taskDetail/activity/ActivityWaterfall';
import { useWorkspaceStore } from '../src/state/useWorkspaceStore';
import '../src/components/taskDetail/task-workbench.css';
import '../src/components/taskDetail/raw-logs.css';
import { cards, graph, large, spans, workspace } from './samples';

const noop = () => {};
function Desk({ count, sample }) {
  const [source] = useState(() => workspace(count, sample));
  const [selected, select] = useState(null);
  const selectTask = useCallback(async id => select(id), []);
  const hub = { ...source, selectTask, selectedTask: source.records.get(selected) ?? null };
  return <AuthenticatedWorkspace hub={hub} baseUrl="" theme="system" onChangeTheme={noop} notify={noop} />;
}

function Sample({ name }) {
  const tasks = { cards, graph, large }[name];
  if (!tasks && name !== 'trace') return <Desk count={name === 'workers' ? 12 : 4} sample={name} />;
  return <div className="workspace-root">
    <div className="workspace-stage">
      {tasks ? <TaskGraphView tasks={tasks} allTasks={tasks} workers={[]} scopeKey={name}
        filterActive={false} activeStatusLabel={null} onClearFilter={noop} controlsRef={{ current: null }}
        onSelectTask={id => useWorkspaceStore.getState().locateTask(id)} onClearSelection={noop} />
        : <div className="bench-reader detail-body"><ActivityWaterfall items={spans} onLocateInStream={noop} /></div>}
    </div>
  </div>;
}

const root = createRoot(document.getElementById('root'));
const name = new URLSearchParams(location.search).get('sample');
root.render(<Sample name={name} />);

window.audit = audit;
