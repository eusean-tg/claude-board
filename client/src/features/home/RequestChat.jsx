import { useEffect, useRef, useState } from 'react';
import { Check, CircleSlash, Send, Zap } from 'lucide-react';
import Avatar from 'boring-avatars';
import { api } from '../../lib/api';
import { AVATAR_COLORS } from '../../lib/constants';
import { useTranslation } from '../../i18n/I18nProvider';
import { timeAgo } from '../agents/agentStatus';

/**
 * The conversation with an agent that needs something.
 *
 * A thread rather than a single answer box, because an answer usually prompts a
 * follow-up: the agent asks, you reply, it hits the next fork and asks again on
 * the same thread. That is why this is a chat and not a form.
 *
 * Nothing here streams a model — the agent on the other end is a separate process
 * holding an HTTP request open. Sending a reply releases it, which is why the
 * composer says so when something is actually parked.
 */
export default function RequestChat({ item, onChanged }) {
  const { t } = useTranslation();
  const [request, setRequest] = useState(null);
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [error, setError] = useState(null);
  const scrollRef = useRef(null);

  useEffect(() => {
    let alive = true;
    setRequest(null);
    setError(null);
    api
      .getAgentRequest(item.id)
      .then((req) => {
        if (alive) setRequest(req);
      })
      .catch((reason) => {
        if (alive) setError(reason?.message || String(reason));
      });
    return () => {
      alive = false;
    };
  }, [item.id, item.lastActivityAt]);

  // scrollTop rather than scrollIntoView, matching the terminal panes: it keeps the
  // scroll inside this container instead of moving the whole page, and it is what
  // jsdom implements, so the behaviour is testable.
  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [request]);

  const send = async (e) => {
    e?.preventDefault();
    const body = draft.trim();
    if (!body || sending) return;
    setSending(true);
    setError(null);
    try {
      const updated = await api.replyAgentRequest(item.id, body);
      setRequest(updated);
      setDraft('');
      onChanged?.();
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setSending(false);
    }
  };

  const close = async () => {
    try {
      await api.closeAgentRequest(item.id);
      onChanged?.();
    } catch (reason) {
      setError(reason?.message || String(reason));
    }
  };

  const messages = request?.messages || [];

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="flex items-start gap-3 px-4 py-3 border-b border-surface-700/50 shrink-0">
        <span className="rounded-full ring-2 ring-red-500/40 inline-flex shrink-0">
          <Avatar size={32} name={item.who} variant="beam" colors={AVATAR_COLORS} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="text-sm font-semibold text-surface-100 truncate">{item.who}</div>
          <div className="text-[11px] text-surface-500 truncate">
            {item.title}
            {item.lastActivityAt && <span> · {timeAgo(item.lastActivityAt)}</span>}
          </div>
        </div>
        {/* Only shown when something is genuinely parked: a promise that replying
            unblocks work now is worth nothing if it is always on screen. */}
        {item.waiting && (
          <span className="flex items-center gap-1 px-2 py-0.5 rounded-full bg-claude/15 text-claude text-[10px] font-medium shrink-0">
            <Zap size={9} />
            {t('home.waitingNow')}
          </span>
        )}
        <button
          type="button"
          onClick={close}
          title={t('home.resolve')}
          className="p-1.5 rounded text-surface-500 hover:text-emerald-400 hover:bg-surface-800 shrink-0"
        >
          <Check size={14} />
        </button>
      </header>

      <div ref={scrollRef} className="flex-1 min-h-0 overflow-y-auto px-4 py-4 space-y-3">
        {!request && !error && <div className="text-xs text-surface-600">{t('home.loading')}</div>}
        {messages.map((msg) => {
          const mine = msg.role === 'user';
          return (
            <div key={msg.id} className={`flex ${mine ? 'justify-end' : 'justify-start'}`}>
              <div
                className={`max-w-[85%] px-3 py-2 rounded-2xl text-xs leading-relaxed whitespace-pre-wrap break-words ${
                  mine
                    ? 'bg-claude text-white rounded-br-sm'
                    : 'bg-surface-800 text-surface-200 rounded-bl-sm'
                }`}
              >
                {msg.body}
                <div
                  className={`mt-1 text-[9px] ${mine ? 'text-white/60' : 'text-surface-600'}`}
                >
                  {mine ? t('home.you') : item.who}
                  {msg.createdAt ? ` · ${timeAgo(msg.createdAt)}` : ''}
                </div>
              </div>
            </div>
          );
        })}
        {request?.status === 'closed' && (
          <div className="flex items-center gap-2 justify-center text-[10px] text-surface-600 pt-2">
            <CircleSlash size={10} />
            {t('home.closedNote')}
          </div>
        )}
      </div>

      {error && (
        <div className="mx-4 mb-2 px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-400 shrink-0">
          {error}
        </div>
      )}

      <form onSubmit={send} className="px-4 py-3 border-t border-surface-700/50 shrink-0">
        <div className="flex items-end gap-2">
          <textarea
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              // Enter sends, Shift+Enter breaks the line: this is a chat box, and
              // most replies are one line.
              if (e.key === 'Enter' && !e.shiftKey) {
                e.preventDefault();
                send();
              }
            }}
            rows={2}
            placeholder={t('home.replyPlaceholder')}
            className="input-field flex-1 resize-none text-xs"
          />
          <button
            type="submit"
            disabled={sending || !draft.trim()}
            className="p-2 rounded-lg bg-claude text-white hover:bg-claude-dark disabled:opacity-40 shrink-0"
            aria-label={t('home.send')}
          >
            <Send size={14} />
          </button>
        </div>
        <p className="mt-1.5 text-[10px] text-surface-600">
          {item.waiting ? t('home.replyReleases') : t('home.replyStored')}
        </p>
      </form>
    </div>
  );
}
