import { Trash2 } from 'lucide-react';
import { EDGE_CONDITIONS } from './lib/flowGraph';

const input = 'w-full rounded-lg border border-surface-700 bg-surface-900 px-3 py-2 text-xs text-surface-100 outline-none focus:border-claude';

export default function FlowPropertiesPanel({ graph, selection, agents, onChange }) {
  if (!selection) return <div className="p-5 text-xs leading-5 text-surface-500">Select a node to tune its work, or select a connection to change when it runs.</div>;
  if (selection.type === 'edge') {
    const index = graph.edges.findIndex((edge, i) => `${edge.from}-${edge.to}-${i}` === selection.id || edge.id === selection.id);
    const edge = graph.edges[index];
    if (!edge) return null;
    const patch = (condition) => onChange({ ...graph, edges: graph.edges.map((item, i) => i === index ? { ...item, condition } : item) });
    return <div className="space-y-4 p-5"><h3 className="text-sm font-semibold text-surface-100">Connection</h3><label className="block text-xs text-surface-500">Run next step<select className={`${input} mt-1.5`} value={edge.condition} onChange={(e) => patch(e.target.value)}>{EDGE_CONDITIONS.map((condition) => <option key={condition}>{condition}</option>)}</select></label></div>;
  }
  const node = graph.nodes.find((item) => item.id === selection.id);
  if (!node) return null;
  const patch = (updates) => onChange({ ...graph, nodes: graph.nodes.map((item) => item.id === node.id ? { ...item, ...updates } : item) });
  const remove = () => onChange({ ...graph, nodes: graph.nodes.filter((item) => item.id !== node.id), edges: graph.edges.filter((edge) => edge.from !== node.id && edge.to !== node.id) });
  return (
    <div className="space-y-4 p-5">
      <div className="flex items-center justify-between"><h3 className="text-sm font-semibold text-surface-100">Step settings</h3><button aria-label="Delete node" onClick={remove} className="rounded p-1.5 text-surface-500 hover:bg-red-500/10 hover:text-red-400"><Trash2 size={14} /></button></div>
      <label className="block text-xs text-surface-500">Title<input className={`${input} mt-1.5`} value={node.title} onChange={(e) => patch({ title: e.target.value })} /></label>
      <label className="block text-xs text-surface-500">Operator<select className={`${input} mt-1.5`} value={node.agentId || ''} onChange={(e) => patch({ agentId: Number(e.target.value) })}><option value="">Choose an agent</option>{agents.map((agent) => <option key={agent.id} value={agent.id}>{agent.name}</option>)}</select></label>
      <label className="block text-xs text-surface-500">Step type<select className={`${input} mt-1.5`} value={node.kind} onChange={(e) => patch({ kind: e.target.value })}><option value="work">Work</option><option value="review">Review gate</option></select></label>
      <label className="block text-xs text-surface-500">Instructions<textarea rows={5} className={`${input} mt-1.5 resize-y`} value={node.description || ''} onChange={(e) => patch({ description: e.target.value })} /></label>
      <label className="block text-xs text-surface-500">Acceptance criteria<textarea rows={4} className={`${input} mt-1.5 resize-y`} value={node.acceptanceCriteria || ''} onChange={(e) => patch({ acceptanceCriteria: e.target.value })} /></label>
    </div>
  );
}
