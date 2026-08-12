import { BaseEdge, EdgeLabelRenderer, getBezierPath } from '@xyflow/react';
import { EDGE_CONDITIONS } from './lib/flowGraph';

const LABELS = { on_success: 'success', on_failure: 'failure', always: 'always', on_any: 'any result' };

export default function EdgeConditionPopover({ id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, data, selected }) {
  const [path, x, y] = getBezierPath({ sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition });
  const condition = data?.condition || 'on_success';
  return (
    <>
      <BaseEdge id={id} path={path} style={{ stroke: selected ? '#DA7756' : '#736858', strokeWidth: selected ? 2 : 1.5 }} />
      <EdgeLabelRenderer>
        <select
          aria-label="Edge condition"
          className="nodrag nopan absolute rounded-full border border-surface-700 bg-surface-900 px-2 py-1 font-mono text-[9px] text-surface-300 shadow-lg outline-none focus:border-claude"
          style={{ transform: `translate(-50%, -50%) translate(${x}px,${y}px)` }}
          value={condition}
          onChange={(event) => data?.onConditionChange?.(id, event.target.value)}
        >
          {EDGE_CONDITIONS.map((value) => <option key={value} value={value}>{LABELS[value]}</option>)}
        </select>
      </EdgeLabelRenderer>
    </>
  );
}
