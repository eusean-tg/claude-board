import { useCallback, useEffect, useMemo, useState } from 'react';
import { Bot, Plus, RefreshCw } from 'lucide-react';
import { api } from '../../lib/api';
import EmptyState from '../../components/EmptyState';
import { useTranslation } from '../../i18n/I18nProvider';
import { IS_TAURI, tauriListen } from '../../lib/tauriEvents';
import AgentCard from './AgentCard';
import AgentConsole from './AgentConsole';
import AgentFormModal from './AgentFormModal';
import { compareAgents, needsAttention } from './agentStatus';

/**
 * The Agents view: every agent running outside this app, and what it is doing.
 *
 * The list is loaded once and then kept current from events — `agent:status` for
 * liveness, `agent:updated` for edits, `agent:deleted` for removals. No polling:
 * a status change is a single small payload the backend already emits, and a
 * five-second poll would both lag the animation and repeatedly re-sort the grid.
 */
export default function AgentsView() {
  const { t } = useTranslation();
  const [agents, setAgents] = useState([]);
  const [loading, setLoading] = useState(true);
  const [selectedId, setSelectedId] = useState(null);
  const [formFor, setFormFor] = useState(null); // { agent } for edit, {} for create
  const [error, setError] = useState(null);

  const load = useCallback(async () => {
    try {
      const rows = await api.listExtAgents();
      setAgents(rows || []);
      setError(null);
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    if (!IS_TAURI) return undefined;

    const offStatus = tauriListen('agent:status', (payload) => {
      if (!payload) return;
      // Patched in place rather than refetched: a status event carries everything
      // the card needs, and a refetch per line would hammer the database.
      setAgents((prev) =>
        prev.map((a) => (a.id === payload.agentId ? { ...a, status: payload.status } : a))
      );
    });

    const offLog = tauriListen('agent:log', (payload) => {
      if (!payload?.lines?.length) return;
      const last = payload.lines[payload.lines.length - 1];
      setAgents((prev) =>
        prev.map((a) =>
          a.id === payload.agentId
            ? { ...a, lastLine: last.line, lastSeenAt: new Date().toISOString() }
            : a
        )
      );
    });

    const offUpdated = tauriListen('agent:updated', (payload) => {
      if (!payload?.id) return;
      setAgents((prev) => {
        const found = prev.some((a) => a.id === payload.id);
        return found ? prev.map((a) => (a.id === payload.id ? payload : a)) : [...prev, payload];
      });
    });

    const offDeleted = tauriListen('agent:deleted', (payload) => {
      if (!payload?.id) return;
      setAgents((prev) => prev.filter((a) => a.id !== payload.id));
      setSelectedId((current) => (current === payload.id ? null : current));
    });

    return () => {
      offStatus?.();
      offLog?.();
      offUpdated?.();
      offDeleted?.();
    };
  }, []);

  const sorted = useMemo(() => [...agents].sort(compareAgents), [agents]);
  const selected = useMemo(() => agents.find((a) => a.id === selectedId) || null, [agents, selectedId]);
  const attention = useMemo(() => agents.filter((a) => needsAttention(a.status)).length, [agents]);

  const guard = async (fn) => {
    try {
      await fn();
      setError(null);
    } catch (reason) {
      setError(reason?.message || String(reason));
    }
  };

  // Desktop-only after the hooks, never before: an early return above them would
  // change the hook order between renders.
  if (!IS_TAURI) {
    return (
      <EmptyState icon={Bot} title={t('agents.title')} description={t('agents.desktopOnly')} />
    );
  }

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="flex items-center justify-between mb-4 shrink-0">
        <div>
          <h2 className="text-base font-semibold text-surface-100 flex items-center gap-2">
            <Bot size={15} className="text-claude" />
            {t('agents.title')}
          </h2>
          <p className="text-xs text-surface-500 mt-0.5">
            {agents.length === 0
              ? t('agents.subtitleEmpty')
              : attention > 0
                ? t('agents.subtitleAttention', { count: attention })
                : t('agents.subtitle', { count: agents.length })}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={load}
            title={t('agents.refresh')}
            className="p-1.5 rounded-lg text-surface-500 hover:text-surface-200 hover:bg-surface-800"
          >
            <RefreshCw size={13} />
          </button>
          <button
            type="button"
            onClick={() => setFormFor({})}
            className="px-3 py-1.5 rounded-lg text-xs font-medium bg-claude text-white hover:bg-claude-dark flex items-center gap-1.5"
          >
            <Plus size={13} />
            {t('agents.register')}
          </button>
        </div>
      </div>

      {error && (
        <div className="mb-3 px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-400 shrink-0">
          {error}
        </div>
      )}

      {loading ? (
        <div className="text-sm text-surface-500">{t('agents.loading')}</div>
      ) : agents.length === 0 ? (
        <div className="rounded-xl border border-dashed border-surface-700/60 py-10">
          <EmptyState
            icon={Bot}
            title={t('agents.empty.title')}
            description={t('agents.empty.hint')}
          />
        </div>
      ) : (
        <div className="flex-1 min-h-0 flex gap-4">
          <div
            className={`min-h-0 overflow-y-auto pr-1 ${selected ? 'w-2/5 shrink-0' : 'flex-1'}`}
          >
            <div
              className={`grid gap-3 ${selected ? 'grid-cols-1' : 'sm:grid-cols-2 xl:grid-cols-3'}`}
            >
              {sorted.map((agent) => (
                <AgentCard
                  key={agent.id}
                  agent={agent}
                  selected={agent.id === selectedId}
                  onSelect={(a) => setSelectedId((cur) => (cur === a.id ? null : a.id))}
                  onEdit={(a) => setFormFor({ agent: a })}
                  onPause={(a) => guard(() => api.pauseExtAgent(a.id))}
                  onResume={(a) => guard(() => api.resumeExtAgent(a.id))}
                  onDelete={(a) => {
                    if (window.confirm(t('agents.confirmDelete', { name: a.name }))) {
                      guard(() => api.deleteExtAgent(a.id));
                    }
                  }}
                />
              ))}
            </div>
          </div>

          {selected && (
            <div className="flex-1 min-w-0 min-h-0">
              <AgentConsole agent={selected} onClose={() => setSelectedId(null)} />
            </div>
          )}
        </div>
      )}

      {formFor && (
        <AgentFormModal
          agent={formFor.agent}
          onClose={() => setFormFor(null)}
          onSubmit={(input) =>
            formFor.agent
              ? api.updateExtAgent(formFor.agent.id, input)
              : api.createExtAgent(input)
          }
        />
      )}
    </div>
  );
}
