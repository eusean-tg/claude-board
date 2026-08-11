import { Handle, Position } from '@xyflow/react';
import { Bot, Check, CircleAlert, Eye, LoaderCircle, SkipForward } from 'lucide-react';

const STATUS = {
  done: { ring: '#34d399', Icon: Check, label: 'Done' },
  failed: { ring: '#f87171', Icon: CircleAlert, label: 'Failed' },
  blocked: { ring: '#fb7185', Icon: CircleAlert, label: 'Blocked' },
  skipped: { ring: '#78716c', Icon: SkipForward, label: 'Skipped' },
  in_progress: { ring: '#22d3ee', Icon: LoaderCircle, label: 'Running' },
  testing: { ring: '#fbbf24', Icon: Eye, label: 'Reviewing' },
};

export default function AgentNode({ data, selected }) {
  const agent = data.agent;
  const state = data.run ? STATUS[data.run.status] : null;
  const StateIcon = state?.Icon;
  const color = agent?.color || '#736858';
  return (
    <article
      className={`w-[238px] overflow-hidden rounded-xl border bg-surface-900/95 shadow-xl transition-shadow ${
        selected ? 'border-claude shadow-claude/10' : data.kind === 'review' ? 'border-violet-400/40' : 'border-surface-700'
      }`}
      style={{ boxShadow: state ? `0 0 0 2px ${state.ring}55, 0 12px 32px #0006` : undefined }}
    >
      <Handle type="target" position={Position.Left} className="!h-3 !w-3 !border-2 !border-surface-900 !bg-surface-400" />
      <div className="h-1" style={{ backgroundColor: color }} />
      <div className="p-3.5">
        <div className="flex items-start gap-3">
          <div
            className="grid h-9 w-9 shrink-0 place-items-center rounded-lg text-xs font-semibold text-white"
            style={{ backgroundColor: `${color}cc` }}
          >
            {agent?.name?.slice(0, 2).toUpperCase() || <Bot size={16} />}
          </div>
          <div className="min-w-0 flex-1">
            <div className="truncate text-[13px] font-semibold text-surface-100">{data.title || 'Untitled node'}</div>
            <div className="mt-0.5 flex items-center gap-1.5 text-[10px] uppercase tracking-[0.14em] text-surface-500">
              <span>{data.kind === 'review' ? 'Review gate' : 'Work step'}</span>
              <span>·</span>
              <span className="normal-case tracking-normal">{agent?.name || 'Missing agent'}</span>
            </div>
          </div>
          {StateIcon && (
            <span title={state.label} className="mt-0.5" style={{ color: state.ring }}>
              <StateIcon size={14} className={data.run.isRunning ? 'animate-spin' : ''} />
            </span>
          )}
        </div>
        <div className="mt-3 flex items-center justify-between border-t border-surface-800 pt-2 text-[10px] text-surface-500">
          <span className="font-mono">{data.model || agent?.model || 'inherit'}</span>
          <span>{data.run ? state?.label : data.thinkingEffort || agent?.thinkingEffort || 'medium'}</span>
        </div>
      </div>
      <Handle type="source" position={Position.Right} className="!h-3 !w-3 !border-2 !border-surface-900 !bg-claude" />
    </article>
  );
}
