import { useEffect, useState } from 'react';
import { LoaderCircle, Sparkles, X } from 'lucide-react';
import { api } from '../../lib/api';
import { tauriListen } from '../../lib/tauriEvents';
import { PlanLogFeed } from '../planning/PlanLogFeed';

export default function PromptToFlowPanel({ projectId, onClose, onUseProposal }) {
  const [request, setRequest] = useState('');
  const [active, setActive] = useState(false);
  const [logs, setLogs] = useState([]);
  const [proposal, setProposal] = useState(null);
  const [error, setError] = useState('');

  useEffect(() => {
    const offLog = tauriListen('flow_plan:log', (event) => {
      if (event.projectId === projectId) setLogs((current) => [...current, { ...event, ts: Date.now() }]);
    });
    const offDone = tauriListen('flow_plan:completed', (event) => {
      if (event.projectId !== projectId) return;
      setActive(false);
      if (event.error) setError(event.error);
      else setProposal(event.proposal);
    });
    return () => { offLog(); offDone(); };
  }, [projectId]);

  const generate = async () => {
    if (!request.trim()) return;
    setActive(true); setError(''); setProposal(null); setLogs([]);
    try { await api.startFlowPlanning(projectId, request.trim(), 'sonnet'); }
    catch (cause) { setActive(false); setError(cause.message); }
  };

  return (
    <div className="absolute inset-0 z-40 grid place-items-center bg-black/70 p-6 backdrop-blur-sm">
      <section className="w-full max-w-2xl rounded-2xl border border-surface-700 bg-surface-900 p-5 shadow-2xl">
        <div className="flex items-start justify-between"><div><div className="flex items-center gap-2 text-sm font-semibold text-surface-100"><Sparkles size={15} className="text-claude" />Draft a flow with Claude</div><p className="mt-1 text-xs text-surface-500">Describe the outcome. Claude will reuse your operators and return an editable graph.</p></div><button aria-label="Close" onClick={onClose} className="rounded p-1.5 text-surface-500 hover:bg-surface-800"><X size={15} /></button></div>
        <textarea aria-label="Describe your flow" rows={6} value={request} onChange={(event) => setRequest(event.target.value)} placeholder="Example: investigate a bug, implement a fix, run tests, then have a separate reviewer inspect the diff" className="mt-5 w-full resize-y rounded-xl border border-surface-700 bg-surface-950 px-4 py-3 text-sm leading-6 text-surface-100 outline-none focus:border-claude" />
        {(active || logs.length > 0) && <div className="mt-4 max-h-44 overflow-auto rounded-xl border border-surface-800 bg-surface-950/70 p-2"><PlanLogFeed logs={logs} isActive={active} /></div>}
        {error && <div role="alert" className="mt-4 rounded-lg border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-300">{error}</div>}
        {proposal && <div className="mt-4 rounded-xl border border-emerald-500/20 bg-emerald-500/5 p-4"><div className="text-sm font-medium text-surface-100">{proposal.name}</div><div className="mt-1 text-xs text-surface-500">{proposal.graph.nodes.length} steps · {proposal.agents.length} operators. Load it on the canvas before saving or running.</div></div>}
        <div className="mt-5 flex justify-end gap-2">
          {proposal ? <><button onClick={() => onUseProposal(proposal, false)} className="rounded-lg bg-surface-800 px-3 py-2 text-xs text-surface-200 hover:bg-surface-700">Edit on canvas</button><button onClick={() => onUseProposal(proposal, true)} className="rounded-lg bg-claude px-3 py-2 text-xs font-medium text-white hover:bg-claude-light">Save & run now</button></> : <button disabled={active || !request.trim() || typeof api.startFlowPlanning !== 'function'} onClick={generate} className="inline-flex items-center gap-2 rounded-lg bg-claude px-4 py-2 text-xs font-medium text-white hover:bg-claude-light disabled:opacity-40">{active ? <LoaderCircle size={13} className="animate-spin" /> : <Sparkles size={13} />}Generate draft</button>}
        </div>
      </section>
    </div>
  );
}
