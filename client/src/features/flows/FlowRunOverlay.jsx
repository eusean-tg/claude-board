import { useEffect } from 'react';
import { api } from '../../lib/api';
import { tauriListen } from '../../lib/tauriEvents';

export default function FlowRunOverlay({ runId, onNodes, onRunChange }) {
  useEffect(() => {
    if (!runId || typeof api.getFlowRun !== 'function') {
      onNodes([]);
      return undefined;
    }
    let active = true;
    const load = () => api.getFlowRun(runId).then((detail) => {
      if (!active) return;
      onRunChange?.(detail.run);
      onNodes(Array.isArray(detail.nodes) ? detail.nodes : []);
    }).catch(() => {});
    load();
    const offTask = tauriListen('task:updated', (task) => {
      if (!active) return;
      onNodes((current) => current.map((node) => node.taskId === task.id ? {
        ...node, status: task.status, isRunning: task.is_running ?? task.isRunning,
      } : node));
    });
    const offRun = tauriListen('flow_run:updated', (run) => {
      if (run.id === runId) { onRunChange?.(run); load(); }
    });
    return () => { active = false; offTask(); offRun(); };
  }, [onNodes, onRunChange, runId]);
  return null;
}
