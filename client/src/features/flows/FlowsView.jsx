import { useCallback, useEffect, useMemo, useState } from 'react';
import { Bot, ChevronDown, GitFork, LayoutDashboard, Play, Plus, Save, Square, Trash2, WandSparkles } from 'lucide-react';
import { api } from '../../lib/api';
import AgentLibraryPanel from './AgentLibraryPanel';
import FlowCanvas from './FlowCanvas';
import FlowPropertiesPanel from './FlowPropertiesPanel';
import FlowRunOverlay from './FlowRunOverlay';
import PromptToFlowPanel from './PromptToFlowPanel';
import { layoutGraph, validateGraph } from './lib/flowGraph';

const EMPTY = { nodes: [], edges: [], viewport: { x: 0, y: 0, zoom: 1 } };
const button = 'inline-flex items-center gap-1.5 rounded-lg px-3 py-2 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40';

export default function FlowsView({ projectId, tasks = [], onViewDetail }) {
  const [flows, setFlows] = useState([]);
  const [agents, setAgents] = useState([]);
  const [selectedId, setSelectedId] = useState(null);
  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [graph, setGraph] = useState(EMPTY);
  const [selection, setSelection] = useState(null);
  const [showAgents, setShowAgents] = useState(false);
  const [run, setRun] = useState(null);
  const [runNodes, setRunNodes] = useState([]);
  const [message, setMessage] = useState('');
  const [showPrompt, setShowPrompt] = useState(false);
  const [proposal, setProposal] = useState(null);
  const desktop = typeof api.saveFlow === 'function';

  const reload = useCallback(async () => {
    const [nextFlows, nextAgents, runs] = await Promise.all([
      api.listFlows?.(projectId) || [], api.listFlowAgents?.(projectId) || [], api.listFlowRuns?.(projectId) || [],
    ]);
    setFlows(Array.isArray(nextFlows) ? nextFlows : []);
    setAgents(Array.isArray(nextAgents) ? nextAgents : []);
    const active = (Array.isArray(runs) ? runs : []).find((item) => item.status === 'active');
    if (active) setRun(active);
  }, [projectId]);

  useEffect(() => { reload().catch((error) => setMessage(error.message)); }, [reload]);

  const selectFlow = (flow) => {
    setSelectedId(flow.id); setName(flow.name); setDescription(flow.description || '');
    setGraph(flow.graph || EMPTY); setSelection(null); setMessage('');
  };
  const newFlow = () => {
    setSelectedId(null); setName('Untitled flow'); setDescription(''); setGraph(EMPTY); setSelection(null); setRun(null); setRunNodes([]);
  };
  const addNode = (agent, kind = 'work') => {
    const id = `node-${Date.now()}-${graph.nodes.length + 1}`;
    const next = { id, kind, agentId: agent.id, title: kind === 'review' ? `Review ${agent.name}` : `${agent.name} step`, description: '', taskType: 'feature', acceptanceCriteria: '', model: '', thinkingEffort: '', position: { x: 80 + graph.nodes.length * 36, y: 90 + graph.nodes.length * 28 } };
    setGraph((current) => ({ ...current, nodes: [...current.nodes, next] }));
    setSelection({ type: 'node', id });
  };
  const validation = useMemo(() => validateGraph(graph), [graph]);
  const save = async () => {
    if (!name.trim()) return setMessage('Give this flow a name before saving.');
    if (proposal) {
      const result = await api.approveFlowPlan(projectId, { ...proposal, name: name.trim(), description, graph }, false);
      setProposal(null); selectFlow(result.flow); setMessage('Generated flow saved.'); await reload(); return;
    }
    const remote = await api.validateFlow(projectId, graph);
    if (remote.errors?.length) return setMessage(remote.errors.join(' · '));
    const saved = await api.saveFlow(selectedId, { projectId, name: name.trim(), description: description.trim(), graph });
    setSelectedId(saved.id); setMessage('Flow saved.'); await reload();
  };
  const remove = async () => {
    if (!selectedId) return;
    await api.deleteFlow(selectedId); newFlow(); setMessage('Flow deleted.'); await reload();
  };
  const start = async () => {
    if (!selectedId) { setMessage('Save this flow before running it.'); return; }
    const next = await api.startFlowRun(selectedId); setRun(next); setMessage('Flow is running.');
  };
  const stop = async () => { if (run) setRun(await api.stopFlowRun(run.id)); };
  const useProposal = async (next, startNow) => {
    if (startNow) {
      const result = await api.approveFlowPlan(projectId, next, true);
      setShowPrompt(false); setProposal(null); selectFlow(result.flow); setRun(result.run); await reload(); return;
    }
    setProposal(next); setSelectedId(null); setName(next.name); setDescription(next.description || ''); setGraph(next.graph);
    setAgents((current) => [...current, ...next.agents.filter((agent) => agent.tempId < 0).map((agent) => ({ ...agent, id: agent.tempId, thinkingEffort: agent.thinkingEffort || 'medium' }))]);
    setShowPrompt(false); setMessage('Draft loaded. Edit it, then save when ready.');
  };
  const openTask = (taskId) => {
    const task = tasks.find((item) => item.id === taskId);
    if (task) onViewDetail?.(task);
  };

  return (
    <div className="relative flex h-full min-h-0 overflow-hidden rounded-xl border border-surface-800 bg-surface-950">
      <aside className="flex w-64 shrink-0 flex-col border-r border-surface-800 bg-surface-900/70">
        <div className="border-b border-surface-800 p-4">
          <div className="flex items-center justify-between"><div><div className="text-[10px] uppercase tracking-[0.18em] text-claude">Orchestration desk</div><h2 className="mt-1 text-base font-semibold text-surface-100">Agent flows</h2></div><div className="flex gap-1"><button aria-label="Generate flow" title="Draft with Claude" onClick={() => setShowPrompt(true)} className="rounded-lg bg-violet-500/15 p-2 text-violet-300 hover:bg-violet-500/25"><WandSparkles size={15} /></button><button aria-label="New flow" onClick={newFlow} className="rounded-lg bg-claude p-2 text-white hover:bg-claude-light"><Plus size={15} /></button></div></div>
        </div>
        <div className="border-b border-surface-800 p-3">
          <div className="mb-2 text-[10px] uppercase tracking-widest text-surface-600">Saved flows</div>
          <div className="max-h-36 space-y-1 overflow-auto">
            {flows.length === 0 && <button onClick={newFlow} className="w-full rounded-lg border border-dashed border-surface-700 p-3 text-left text-xs text-surface-500 hover:border-claude/60">No flows yet. Start one.</button>}
            {flows.map((flow) => <button key={flow.id} onClick={() => selectFlow(flow)} className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-xs ${selectedId === flow.id ? 'bg-claude/15 text-claude' : 'text-surface-400 hover:bg-surface-800 hover:text-surface-200'}`}><GitFork size={12} /><span className="truncate">{flow.name}</span></button>)}
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-auto p-3">
          <div className="mb-2 flex items-center justify-between"><span className="text-[10px] uppercase tracking-widest text-surface-600">Operators</span><button onClick={() => setShowAgents((value) => !value)} className="text-[10px] text-surface-500 hover:text-claude">Manage</button></div>
          <div className="space-y-2">
            {agents.map((agent) => <div key={agent.id} className="rounded-lg border border-surface-800 bg-surface-900 p-2.5"><div className="flex items-center gap-2"><span className="h-2 w-2 rounded-full" style={{ backgroundColor: agent.color }} /><span className="min-w-0 flex-1 truncate text-xs text-surface-200">{agent.name}</span></div><div className="mt-2 flex gap-1"><button onClick={() => addNode(agent)} className="flex-1 rounded bg-surface-800 px-2 py-1 text-[10px] text-surface-400 hover:text-surface-100">+ Work</button><button onClick={() => addNode(agent, 'review')} className="flex-1 rounded bg-violet-500/10 px-2 py-1 text-[10px] text-violet-300">+ Review</button></div></div>)}
            {agents.length === 0 && <button onClick={() => setShowAgents(true)} className="w-full rounded-lg border border-dashed border-surface-700 p-3 text-xs text-surface-500"><Bot size={14} className="mb-2" />Create an operator first</button>}
          </div>
        </div>
      </aside>

      <main className="relative min-w-0 flex-1 bg-[#181410]">
        <div className="absolute inset-x-0 top-0 z-10 flex items-center gap-2 border-b border-surface-800 bg-surface-950/90 px-3 py-2 backdrop-blur">
          <input aria-label="Flow name" value={name} onChange={(e) => setName(e.target.value)} placeholder="Name this flow" className="min-w-0 flex-1 bg-transparent text-sm font-semibold text-surface-100 outline-none placeholder:text-surface-600" />
          <button onClick={() => setGraph(layoutGraph(graph))} className={`${button} text-surface-400 hover:bg-surface-800 hover:text-surface-100`}><LayoutDashboard size={13} />Arrange</button>
          <button onClick={save} disabled={!desktop || graph.nodes.length === 0} className={`${button} bg-surface-800 text-surface-200 hover:bg-surface-700`}><Save size={13} />Save</button>
          {run?.status === 'active' ? <button onClick={stop} className={`${button} border border-red-500/30 bg-red-500/10 text-red-300`}><Square size={12} />Stop</button> : <button onClick={start} disabled={!desktop || !selectedId || validation.errors.length > 0} className={`${button} bg-claude text-white hover:bg-claude-light`}><Play size={12} fill="currentColor" />Run flow</button>}
        </div>
        <div className="absolute inset-0 pt-12">
          {graph.nodes.length ? <FlowCanvas graph={graph} agents={agents} runNodes={runNodes} onChange={setGraph} onSelect={setSelection} onOpenTask={openTask} /> : <div className="grid h-full place-items-center"><div className="max-w-sm text-center"><div className="mx-auto grid h-12 w-12 place-items-center rounded-2xl border border-claude/30 bg-claude/10 text-claude"><WandSparkles size={20} /></div><h3 className="mt-4 text-sm font-semibold text-surface-100">Put your first operator on the canvas</h3><p className="mt-2 text-xs leading-5 text-surface-500">Choose “Work” or “Review” in the operator rail, then connect the handles to set the handoff order.</p></div></div>}
        </div>
        {message && <div role="status" className="absolute bottom-4 left-1/2 z-20 -translate-x-1/2 rounded-full border border-surface-700 bg-surface-900 px-4 py-2 text-xs text-surface-200 shadow-xl">{message}</div>}
      </main>

      <aside className="w-72 shrink-0 overflow-auto border-l border-surface-800 bg-surface-900/70">
        <div className="border-b border-surface-800 p-4"><div className="text-[10px] uppercase tracking-widest text-surface-600">Flow brief</div><textarea aria-label="Flow description" value={description} onChange={(e) => setDescription(e.target.value)} placeholder="What outcome does this flow deliver?" className="mt-2 w-full resize-none bg-transparent text-xs leading-5 text-surface-300 outline-none placeholder:text-surface-600" rows={3} /></div>
        <FlowPropertiesPanel graph={graph} selection={selection} agents={agents} onChange={setGraph} />
        {selectedId && <div className="border-t border-surface-800 p-4"><button onClick={remove} className="flex items-center gap-2 text-xs text-surface-500 hover:text-red-400"><Trash2 size={13} />Delete flow</button></div>}
      </aside>

      {showAgents && <div className="absolute inset-0 z-40 grid place-items-center bg-black/70 p-6 backdrop-blur-sm"><div className="max-h-[88vh] w-full max-w-3xl overflow-auto rounded-2xl border border-surface-700 bg-surface-900 p-5 shadow-2xl"><button onClick={() => { setShowAgents(false); reload(); }} className="mb-4 flex items-center gap-1 text-xs text-surface-400 hover:text-surface-100"><ChevronDown size={13} />Close operator library</button><AgentLibraryPanel projectId={projectId} /></div></div>}
      {showPrompt && <PromptToFlowPanel projectId={projectId} onClose={() => setShowPrompt(false)} onUseProposal={useProposal} />}
      <FlowRunOverlay runId={run?.id} onNodes={setRunNodes} onRunChange={setRun} />
    </div>
  );
}
