import { useEffect, useState } from 'react';
import { MoreHorizontal, Pause, Pencil, Play, Trash2 } from 'lucide-react';
import { useTranslation } from '../../i18n/I18nProvider';
import AgentAvatar from './AgentAvatar';
import { statusMeta, timeAgo } from './agentStatus';

/** Four bars that dance while output is flowing. */
function Equaliser({ colorClass }) {
  return (
    <span className="inline-flex items-end gap-[2px] h-3" aria-hidden="true">
      {[0, 0.15, 0.3, 0.45].map((delay) => (
        <span
          key={delay}
          className={`agent-eq-bar w-[2px] h-3 rounded-full ${colorClass}`}
          style={{ animationDelay: `${delay}s` }}
        />
      ))}
    </span>
  );
}

/**
 * One agent in the grid.
 *
 * Everything on the card answers one of three questions: who is this, what is it
 * doing, and when did it last do anything. The last line of output is included
 * because it is usually the fastest answer to "what is it doing" that exists.
 */
export default function AgentCard({ agent, selected, onSelect, onEdit, onPause, onResume, onDelete }) {
  const { t } = useTranslation();
  const meta = statusMeta(agent.status);
  const StatusIcon = meta.icon;
  const [menuOpen, setMenuOpen] = useState(false);

  // "2m ago" has to keep counting while nothing else changes on the page,
  // otherwise a quiet agent looks frozen at whatever it said when you opened it.
  const [, setTick] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setTick((n) => n + 1), 15000);
    return () => clearInterval(id);
  }, []);

  const act = (fn) => (e) => {
    e.stopPropagation();
    setMenuOpen(false);
    fn?.(agent);
  };

  return (
    <div
      role="button"
      tabIndex={0}
      onClick={() => onSelect?.(agent)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onSelect?.(agent);
        }
      }}
      className={`group relative text-left p-4 rounded-xl bg-surface-800 border transition-colors cursor-pointer
        ${selected ? 'border-claude/50' : 'border-surface-700/50 hover:border-claude/30'}
        ${meta.animated ? meta.glow : ''}`}
    >
      <div className="flex items-start gap-3">
        <AgentAvatar agent={agent} size={40} />

        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h3 className="text-sm font-semibold text-surface-100 truncate">{agent.name}</h3>
            {/* Not the same claim as the status: an agent can read `working`
                from its last line while its tail has since dropped. */}
            {!agent.watching && agent.enabled && (
              <span className="text-[9px] uppercase tracking-wide text-surface-600 shrink-0">
                {t('agents.notAttached')}
              </span>
            )}
          </div>

          <div className={`flex items-center gap-1.5 mt-0.5 text-xs ${meta.text}`}>
            {meta.animated ? (
              <Equaliser colorClass={meta.dot} />
            ) : (
              <StatusIcon size={11} className="shrink-0" />
            )}
            <span className="font-medium">{t(meta.labelKey)}</span>
            {agent.lastSeenAt && (
              <span className="text-surface-600">· {timeAgo(agent.lastSeenAt)}</span>
            )}
          </div>

          {agent.lastLine ? (
            <p className="mt-2 text-[11px] font-mono text-surface-500 line-clamp-2 break-all">
              {agent.lastLine}
            </p>
          ) : (
            <p className="mt-2 text-[11px] text-surface-600 italic">{t('agents.noOutputYet')}</p>
          )}
        </div>

        <div className="relative shrink-0">
          <button
            type="button"
            aria-label={t('agents.actions')}
            onClick={(e) => {
              e.stopPropagation();
              setMenuOpen((v) => !v);
            }}
            className="p-1 rounded text-surface-600 hover:text-surface-300 hover:bg-surface-700/50 opacity-0 group-hover:opacity-100 focus:opacity-100 transition-opacity"
          >
            <MoreHorizontal size={14} />
          </button>
          {menuOpen && (
            <>
              {/* Click-away closes the menu without needing a document listener. */}
              <div className="fixed inset-0 z-10" onClick={act(() => {})} />
              <div className="absolute right-0 top-7 z-20 w-36 py-1 rounded-lg bg-surface-800 border border-surface-700 shadow-xl">
                <button
                  type="button"
                  onClick={act(onEdit)}
                  className="w-full px-3 py-1.5 text-left text-xs text-surface-300 hover:bg-surface-700/60 flex items-center gap-2"
                >
                  <Pencil size={11} /> {t('agents.edit')}
                </button>
                {agent.enabled ? (
                  <button
                    type="button"
                    onClick={act(onPause)}
                    className="w-full px-3 py-1.5 text-left text-xs text-surface-300 hover:bg-surface-700/60 flex items-center gap-2"
                  >
                    <Pause size={11} /> {t('agents.pause')}
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={act(onResume)}
                    className="w-full px-3 py-1.5 text-left text-xs text-surface-300 hover:bg-surface-700/60 flex items-center gap-2"
                  >
                    <Play size={11} /> {t('agents.resume')}
                  </button>
                )}
                <button
                  type="button"
                  onClick={act(onDelete)}
                  className="w-full px-3 py-1.5 text-left text-xs text-red-400 hover:bg-surface-700/60 flex items-center gap-2"
                >
                  <Trash2 size={11} /> {t('agents.delete')}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
