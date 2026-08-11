import { useCallback, useEffect, useRef, useState } from 'react';
import { ChevronDown, Eraser, Pause, Play, X } from 'lucide-react';
import { api } from '../../lib/api';
import { useTranslation } from '../../i18n/I18nProvider';
import { tauriListen } from '../../lib/tauriEvents';
import AgentAvatar from './AgentAvatar';
import { statusMeta, timeAgo } from './agentStatus';

/** Ring buffer bounds, mirroring LiveTerminal: keep the newest, drop the oldest. */
const MAX_LINES = 2000;
const TRIM_TO = 1500;

/**
 * One agent's output, live.
 *
 * Seeded from history and then appended to from `agent:log`, so opening the pane
 * shows what happened before you arrived rather than starting blank. Status
 * transitions are stored in the same stream and render as separator rows, which is
 * what makes an overnight scrollback readable: you can see where it started
 * working and where it got stuck.
 */
export default function AgentConsole({ agent, onClose }) {
  const { t } = useTranslation();
  const [entries, setEntries] = useState([]);
  const [loading, setLoading] = useState(true);
  const [paused, setPaused] = useState(false);
  const [autoScroll, setAutoScroll] = useState(true);
  const scrollRef = useRef(null);
  const pausedRef = useRef(false);
  const bufferRef = useRef([]);
  const meta = statusMeta(agent.status);

  useEffect(() => {
    pausedRef.current = paused;
    if (!paused && bufferRef.current.length) {
      const held = bufferRef.current;
      bufferRef.current = [];
      setEntries((prev) => trim([...prev, ...held]));
    }
  }, [paused]);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setEntries([]);
    api
      .getExtAgentLogs(agent.id, 500)
      .then((rows) => {
        if (alive) setEntries(rows || []);
      })
      .catch(() => {})
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [agent.id]);

  // Subscribed once per agent. The payload is a batch, because the backend
  // flushes on an interval rather than per line.
  useEffect(() => {
    const offLog = tauriListen('agent:log', (payload) => {
      if (!payload || payload.agentId !== agent.id) return;
      const incoming = (payload.lines || []).map((l, i) => ({
        id: `live-${Date.now()}-${i}-${Math.random()}`,
        agentId: payload.agentId,
        line: l.line,
        kind: l.kind || 'line',
        createdAt: null,
      }));
      if (!incoming.length) return;
      if (pausedRef.current) {
        bufferRef.current = bufferRef.current.concat(incoming).slice(-MAX_LINES);
        return;
      }
      setEntries((prev) => trim([...prev, ...incoming]));
    });

    const offStatus = tauriListen('agent:status', (payload) => {
      if (!payload || payload.agentId !== agent.id) return;
      const entry = {
        id: `status-${Date.now()}-${Math.random()}`,
        agentId: payload.agentId,
        line: payload.note ? `${payload.status} · ${payload.note}` : payload.status,
        kind: 'status',
        createdAt: null,
      };
      if (pausedRef.current) {
        bufferRef.current = bufferRef.current.concat(entry).slice(-MAX_LINES);
        return;
      }
      setEntries((prev) => trim([...prev, entry]));
    });

    return () => {
      offLog?.();
      offStatus?.();
    };
  }, [agent.id]);

  useEffect(() => {
    if (autoScroll && scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [entries, autoScroll]);

  // Re-arm auto-scroll only at the bottom, so reading scrollback is not yanked
  // away by the next batch.
  const handleScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    setAutoScroll(el.scrollHeight - el.scrollTop - el.clientHeight < 40);
  }, []);

  const clear = async () => {
    await api.clearExtAgentLogs(agent.id).catch(() => {});
    setEntries([]);
    bufferRef.current = [];
  };

  return (
    <div className="relative flex flex-col h-full bg-surface-900 border border-surface-700/50 rounded-xl overflow-hidden">
      <header className="flex items-center gap-3 px-4 py-3 border-b border-surface-700/50 shrink-0">
        <AgentAvatar agent={agent} size={28} />
        <div className="min-w-0 flex-1">
          <div className="text-sm font-semibold text-surface-100 truncate">{agent.name}</div>
          <div className={`text-[11px] ${meta.text}`}>
            {t(meta.labelKey)}
            {agent.lastSeenAt && (
              <span className="text-surface-600"> · {timeAgo(agent.lastSeenAt)}</span>
            )}
          </div>
        </div>
        <button
          type="button"
          onClick={() => setPaused((v) => !v)}
          title={paused ? t('agents.console.resume') : t('agents.console.pause')}
          className="p-1.5 rounded text-surface-500 hover:text-surface-200 hover:bg-surface-800"
        >
          {paused ? <Play size={13} /> : <Pause size={13} />}
        </button>
        <button
          type="button"
          onClick={clear}
          title={t('agents.console.clear')}
          className="p-1.5 rounded text-surface-500 hover:text-surface-200 hover:bg-surface-800"
        >
          <Eraser size={13} />
        </button>
        {onClose && (
          <button
            type="button"
            onClick={onClose}
            aria-label={t('agents.console.close')}
            className="p-1.5 rounded text-surface-500 hover:text-surface-200 hover:bg-surface-800"
          >
            <X size={13} />
          </button>
        )}
      </header>

      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="relative flex-1 min-h-0 overflow-y-auto px-4 py-3 font-mono text-[11px] leading-relaxed"
      >
        {loading && <div className="text-surface-600">{t('agents.console.loading')}</div>}
        {!loading && entries.length === 0 && (
          <div className="text-surface-600">{t('agents.console.empty')}</div>
        )}
        {entries.map((entry) =>
          entry.kind === 'status' ? (
            <div key={entry.id} className="flex items-center gap-2 my-2">
              <span className="h-px flex-1 bg-surface-800" />
              <span className="text-[10px] uppercase tracking-wide text-surface-500 shrink-0">
                {entry.line}
              </span>
              <span className="h-px flex-1 bg-surface-800" />
            </div>
          ) : (
            <div key={entry.id} className="text-surface-300 whitespace-pre-wrap break-all">
              {entry.line}
            </div>
          )
        )}
      </div>

      {!autoScroll && (
        <button
          type="button"
          onClick={() => setAutoScroll(true)}
          className="absolute bottom-4 right-4 p-2 rounded-full bg-claude/90 text-white shadow-lg hover:bg-claude"
          aria-label={t('agents.console.scrollDown')}
        >
          <ChevronDown size={14} />
        </button>
      )}

      {paused && (
        <div className="px-4 py-1.5 text-[10px] text-amber-400/90 bg-amber-400/5 border-t border-surface-700/50 shrink-0">
          {t('agents.console.pausedNote')}
        </div>
      )}
    </div>
  );
}

function trim(list) {
  return list.length > MAX_LINES ? list.slice(-TRIM_TO) : list;
}
