import { useState } from 'react';
import { Check, ExternalLink, GitMerge } from 'lucide-react';
import Avatar from 'boring-avatars';
import { api } from '../../lib/api';
import { AVATAR_COLORS } from '../../lib/constants';
import { useTranslation } from '../../i18n/I18nProvider';
import { timeAgo } from '../agents/agentStatus';

/**
 * Something an agent produced and handed over — a merge request, most often.
 *
 * Deliberately not a chat. There is nothing to say back to a merge request: you go
 * and look at it, and then it is dealt with or it is not. So the panel is one
 * link and one way to say you are done, and the row leaves the inbox when you take
 * the second.
 *
 * Marking it done does not merge anything, and does not claim to. The board has no
 * business doing that on your behalf, and for these remediations in particular the
 * MR often needs triaging against its siblings before it should land at all.
 */
export default function ActionPanel({ item, onChanged }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);
  const link = item.link || '';

  const markDone = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.closeAgentRequest(item.id);
      onChanged?.();
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="h-full flex flex-col min-h-0">
      <header className="flex items-start gap-3 px-4 py-3 border-b border-surface-700/50 shrink-0">
        <span className="rounded-full ring-2 ring-emerald-400/40 inline-flex shrink-0">
          <Avatar size={32} name={item.who} variant="beam" colors={AVATAR_COLORS} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="text-sm font-semibold text-surface-100 truncate">{item.who}</div>
          <div className="text-[11px] text-surface-500">
            {t('home.action.produced')}
            {item.createdAt && <span> · {timeAgo(item.createdAt)}</span>}
          </div>
        </div>
      </header>

      <div className="flex-1 min-h-0 overflow-y-auto px-4 py-4">
        <div className="flex items-center gap-2 text-sm text-surface-200">
          <GitMerge size={14} className="text-emerald-400 shrink-0" />
          <span className="font-medium">{item.title}</span>
        </div>

        {link ? (
          <a
            href={link}
            target="_blank"
            rel="noreferrer"
            className="mt-3 inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-claude text-white hover:bg-claude-dark"
          >
            <ExternalLink size={12} />
            {t('home.action.open')}
          </a>
        ) : (
          <p className="mt-3 text-xs text-surface-500">{t('home.action.noLink')}</p>
        )}

        {link && (
          <p className="mt-2 text-[10px] font-mono text-surface-600 break-all">{link}</p>
        )}

        <p className="mt-4 text-[11px] text-surface-500">{t('home.action.triage')}</p>

        {/* The raw line, because the agent's own words carry the repository and the
            cycle it came from. */}
        <pre className="mt-3 p-3 rounded-lg bg-surface-800/60 text-[10px] font-mono text-surface-400 whitespace-pre-wrap break-all">
          {item.preview}
        </pre>

        {error && (
          <div className="mt-3 px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-400">
            {error}
          </div>
        )}
      </div>

      <div className="flex items-center justify-between px-4 py-3 border-t border-surface-700/50 shrink-0">
        <span className="text-[10px] text-surface-600">{t('home.action.doneHint')}</span>
        <button
          type="button"
          onClick={markDone}
          disabled={busy}
          className="px-3 py-1.5 rounded-lg text-xs font-medium bg-surface-800 border border-surface-700 text-surface-200 hover:border-emerald-400/50 hover:text-emerald-400 disabled:opacity-40 flex items-center gap-1.5"
        >
          <Check size={12} />
          {busy ? t('home.action.marking') : t('home.action.done')}
        </button>
      </div>
    </div>
  );
}
