import { lazy, useMemo, useState, Suspense } from 'react';
import { MessageSquarePlus, ScrollText, Send } from 'lucide-react';
import { api } from '../../lib/api';
import { useTranslation } from '../../i18n/I18nProvider';
import RequestChat from './RequestChat';

// Only mounted on the Logs pane, so the ring buffer and the log subscription are
// not paid for by someone who only wanted to ask a question.
const AgentConsole = lazy(() => import('../agents/AgentConsole'));

/**
 * A watched agent, from the inbox: what it has been saying, and a way to ask it
 * something.
 *
 * Two panes because they answer different questions. **Logs** is what happened —
 * for a failing agent the last line is usually the whole diagnosis. **Ask** is the
 * other direction: you put a question to the agent and it collects it on its next
 * cycle from `GET /api/agents/pending`. Nothing is pushed, because these agents run
 * outside this app and there is no channel into them; the board holds the question
 * until they come and look.
 */
export default function AgentDetail({ item, agent, thread, onChanged }) {
  const { t } = useTranslation();
  // Logs first: the reason this row is in the inbox is almost always visible there.
  const [pane, setPane] = useState('logs');

  const PANES = useMemo(
    () => [
      { id: 'logs', labelKey: 'home.agent.logs', icon: ScrollText },
      { id: 'ask', labelKey: 'home.agent.ask', icon: MessageSquarePlus },
    ],
    []
  );

  return (
    <div className="h-full flex flex-col min-h-0">
      <div className="flex items-center gap-1 px-3 pt-3 shrink-0">
        {PANES.map((p) => {
          const Icon = p.icon;
          return (
            <button
              key={p.id}
              type="button"
              onClick={() => setPane(p.id)}
              className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11px] font-medium transition-colors ${
                pane === p.id
                  ? 'bg-claude/15 text-claude'
                  : 'text-surface-500 hover:text-surface-300 hover:bg-surface-800/50'
              }`}
            >
              <Icon size={11} />
              {t(p.labelKey)}
            </button>
          );
        })}
      </div>

      {pane === 'logs' ? (
        <div className="flex-1 min-h-0 flex flex-col px-3 pt-2 pb-3">
          <p className="text-[10px] text-surface-600 mb-2 shrink-0">{t('home.agentNote')}</p>
          <div className="flex-1 min-h-0">
            {agent ? (
              <Suspense
                fallback={<div className="text-xs text-surface-600">{t('home.loading')}</div>}
              >
                <AgentConsole agent={agent} />
              </Suspense>
            ) : (
              <div className="text-xs text-surface-600">{t('home.loading')}</div>
            )}
          </div>
        </div>
      ) : (
        <div className="flex-1 min-h-0">
          <AskPane item={item} agent={agent} thread={thread} onChanged={onChanged} />
        </div>
      )}
    </div>
  );
}

/**
 * Ask the agent something.
 *
 * If a thread with this agent is already live, it is shown rather than a second one
 * started: an agent that collects its messages one at a time would otherwise be
 * handed a pile of separate conversations. A fresh question only opens a thread when
 * there is none.
 */
function AskPane({ item, agent, thread, onChanged }) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [error, setError] = useState(null);
  const name = agent?.name || item.who;

  if (thread) {
    return <RequestChat item={thread} onChanged={onChanged} />;
  }

  const send = async (e) => {
    e?.preventDefault();
    const body = draft.trim();
    if (!body || sending) return;
    setSending(true);
    setError(null);
    try {
      await api.createAgentRequest(agent?.id ?? null, name, t('home.agent.askTitle'), body);
      setDraft('');
      // Reloads the inbox, which is what surfaces the new thread — and it arrives
      // as `answered`, since it is waiting on the agent rather than on you.
      onChanged?.();
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setSending(false);
    }
  };

  return (
    <form onSubmit={send} className="h-full flex flex-col px-4 py-3">
      <p className="text-[11px] text-surface-400 shrink-0">
        {t('home.agent.askHint', { name })}
      </p>
      <p className="text-[10px] text-surface-600 mt-1 shrink-0">{t('home.agent.askHow')}</p>

      <textarea
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
            e.preventDefault();
            send();
          }
        }}
        placeholder={t('home.agent.askPlaceholder')}
        className="input-field flex-1 min-h-0 mt-3 resize-none text-xs"
      />

      {error && (
        <div className="mt-2 px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-400 shrink-0">
          {error}
        </div>
      )}

      <div className="flex items-center justify-between mt-2 shrink-0">
        <span className="text-[10px] text-surface-600">{t('home.agent.askShortcut')}</span>
        <button
          type="submit"
          disabled={sending || !draft.trim()}
          className="px-3 py-1.5 rounded-lg text-xs font-medium bg-claude text-white hover:bg-claude-dark disabled:opacity-40 flex items-center gap-1.5"
        >
          <Send size={12} />
          {sending ? t('home.agent.asking') : t('home.agent.askSend')}
        </button>
      </div>
    </form>
  );
}
