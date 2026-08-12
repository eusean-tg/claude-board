import { useCallback, useEffect, useMemo, useState } from 'react';
import { CheckCircle2, Inbox, MessageSquare, RefreshCw, Zap } from 'lucide-react';
import Avatar from 'boring-avatars';
import { api } from '../../lib/api';
import EmptyState from '../../components/EmptyState';
import { AVATAR_COLORS } from '../../lib/constants';
import { useTranslation } from '../../i18n/I18nProvider';
import { IS_TAURI, tauriListen } from '../../lib/tauriEvents';
import BlockerPanel from '../board/BlockerPanel';
import { statusMeta, timeAgo } from '../agents/agentStatus';
import ActionPanel from './ActionPanel';
import AgentDetail from './AgentDetail';
import RequestChat from './RequestChat';

/** Unique across both id spaces, which overlap. */
const keyOf = (item) => `${item.kind}:${item.id}`;

/**
 * One row in the inbox list.
 *
 * Red for something nobody has answered, quiet for something already dealt with.
 * The `waiting` bolt is the important detail: it distinguishes a question with a
 * process parked on the answer right now from one whose asker has gone away and
 * will read the reply on its next run.
 */
/** What a row calls itself. Agent rows carry a status, not a rendered label. */
function rowTitle(item, t) {
  if (item.kind === 'agent') {
    return t(statusMeta(item.agentStatus).labelKey);
  }
  return item.title;
}

/** An action is a request the agent handed over; there is nothing to reply to it. */
const isAction = (item) => item.kind === 'request' && item.requestKind === 'action';

function kindLabel(item) {
  if (item.kind === 'blocker') return 'home.kindBlocker';
  if (item.kind === 'agent') return 'home.kindAgent';
  return isAction(item) ? 'home.kindAction' : 'home.kindRequest';
}

function InboxRow({ item, selected, onSelect }) {
  const { t } = useTranslation();
  const open = item.status === 'open';

  return (
    <button
      type="button"
      onClick={() => onSelect(item)}
      className={`w-full text-left px-3 py-3 rounded-lg border transition-colors ${
        selected
          ? 'bg-surface-800 border-claude/50'
          : 'bg-surface-800/40 border-surface-700/40 hover:border-surface-600'
      }`}
    >
      <div className="flex items-start gap-2.5">
        <span
          className={`inline-flex rounded-full shrink-0 ring-2 ${
            open ? 'ring-red-500/50' : 'ring-surface-700'
          }`}
        >
          <Avatar size={26} name={item.who} variant="beam" colors={AVATAR_COLORS} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-semibold text-surface-100 truncate">{item.who}</span>
            {item.taskKey && (
              <span className="px-1 py-px rounded text-[9px] font-mono bg-surface-700/60 text-surface-400 shrink-0">
                {item.taskKey}
              </span>
            )}
            {item.waiting && <Zap size={10} className="text-claude shrink-0" />}
            {!open && <CheckCircle2 size={10} className="text-emerald-400/70 shrink-0" />}
          </div>
          <p
            className={`text-[11px] mt-0.5 line-clamp-2 ${
              item.kind === 'agent' ? statusMeta(item.agentStatus).text : 'text-surface-300'
            }`}
          >
            {rowTitle(item, t)}
          </p>
          {/* An agent row's diagnosis is its last log line, which the other kinds
              already carry in the title, so only this kind shows both. */}
          {item.kind === 'agent' && item.preview && (
            <p className="text-[10px] font-mono text-surface-500 mt-1 line-clamp-2 break-all">
              {item.preview}
            </p>
          )}
          <div className="flex items-center gap-1.5 mt-1 text-[10px] text-surface-600">
            <span>{t(kindLabel(item))}</span>
            {item.createdAt && <span>· {timeAgo(item.createdAt)}</span>}
          </div>
        </div>
      </div>
    </button>
  );
}

/**
 * The Home page: everything waiting on you, from anywhere.
 *
 * Two kinds of thing land here. A **blocker** is a question from a task this app
 * is running, answered by picking from what the agent offered — reusing
 * `BlockerPanel`, the same control the task modal shows. A **request** is a
 * question from an agent outside this app, answered by talking to it.
 *
 * Both are one list because "what needs me" is one question. Whether the asker is
 * a board task or a launchd job is a detail of the reply path, not a reason to
 * make someone check two screens.
 */
export default function HomeView({ onOpenAgents }) {
  const { t } = useTranslation();
  const [items, setItems] = useState([]);
  const [loading, setLoading] = useState(true);
  const [selectedKey, setSelectedKey] = useState(null);
  const [error, setError] = useState(null);

  const load = useCallback(async () => {
    try {
      const rows = await api.listInbox(true);
      setItems(rows || []);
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

  // Refetched rather than patched, unlike the Agents grid: an inbox item is a
  // join across tasks, projects and blocker options, so there is no small payload
  // that could patch a row correctly. These events are rare — a person asking a
  // question — so the cost does not matter.
  useEffect(() => {
    if (!IS_TAURI) return undefined;
    const offInbox = tauriListen('inbox:changed', () => load());
    const offBlocker = tauriListen('blocker:raised', () => load());
    // agent:status is not subscribed here: the watcher already emits
    // inbox:changed when an agent crosses into or out of needing attention, and
    // those are the only transitions that change this list. Listening to every
    // working/idle flip would reload the page all day for nothing.
    return () => {
      offInbox?.();
      offBlocker?.();
    };
  }, [load]);

  const openCount = useMemo(() => items.filter((i) => i.status === 'open').length, [items]);
  const selected = useMemo(
    () => items.find((i) => keyOf(i) === selectedKey) || null,
    [items, selectedKey]
  );

  // The console needs the whole agent row, which an inbox item does not carry.
  // Fetched on selection rather than joined into every item: it is only needed for
  // the one row being looked at.
  const [selectedAgent, setSelectedAgent] = useState(null);

  useEffect(() => {
    if (selected?.kind !== 'agent' || !selected.agentId) {
      setSelectedAgent(null);
      return undefined;
    }
    let alive = true;
    api
      .getExtAgent(selected.agentId)
      .then((agent) => {
        if (alive) setSelectedAgent(agent || null);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [selected?.kind, selected?.agentId]);

  // The live thread with an agent, if one exists. Read from the items already
  // loaded rather than fetched: list_inbox returns every non-closed request, so a
  // thread waiting on the agent is already here even though it is not in the count.
  const threadFor = useCallback(
    (agentId) =>
      agentId
        ? items.find((i) => i.kind === 'request' && !isAction(i) && i.agentId === agentId) || null
        : null,
    [items]
  );

  const answerBlocker = async (responses) => {
    if (!selected) return;
    try {
      await api.answerBlocker(selected.id, responses);
      setSelectedKey(null);
      load();
    } catch (reason) {
      setError(reason?.message || String(reason));
    }
  };

  if (!IS_TAURI) {
    return <EmptyState icon={Inbox} title={t('home.title')} description={t('home.desktopOnly')} />;
  }

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="flex items-center justify-between mb-4 shrink-0">
        <div>
          <h2 className="text-base font-semibold text-surface-100 flex items-center gap-2">
            <Inbox size={15} className="text-claude" />
            {t('home.title')}
          </h2>
          <p className="text-xs text-surface-500 mt-0.5">
            {openCount > 0 ? t('home.subtitleOpen', { count: openCount }) : t('home.subtitleClear')}
          </p>
        </div>
        <button
          type="button"
          onClick={load}
          title={t('home.refresh')}
          className="p-1.5 rounded-lg text-surface-500 hover:text-surface-200 hover:bg-surface-800"
        >
          <RefreshCw size={13} />
        </button>
      </div>

      {error && (
        <div className="mb-3 px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-400 shrink-0">
          {error}
        </div>
      )}

      {loading ? (
        <div className="text-sm text-surface-500">{t('home.loading')}</div>
      ) : items.length === 0 ? (
        <div className="rounded-xl border border-dashed border-surface-700/60 py-10">
          <EmptyState
            icon={CheckCircle2}
            title={t('home.empty.title')}
            description={t('home.empty.hint')}
          />
          {onOpenAgents && (
            <div className="text-center">
              <button
                type="button"
                onClick={onOpenAgents}
                className="text-xs text-claude hover:underline"
              >
                {t('home.empty.cta')}
              </button>
            </div>
          )}
        </div>
      ) : (
        <div className="flex-1 min-h-0 flex gap-4">
          <div className={`min-h-0 overflow-y-auto space-y-2 pr-1 ${selected ? 'w-2/5 shrink-0' : 'flex-1'}`}>
            {items.map((item) => (
              <InboxRow
                key={keyOf(item)}
                item={item}
                selected={keyOf(item) === selectedKey}
                onSelect={(next) =>
                  setSelectedKey((cur) => (cur === keyOf(next) ? null : keyOf(next)))
                }
              />
            ))}
          </div>

          <div className="flex-1 min-w-0 min-h-0 rounded-xl bg-surface-900 border border-surface-700/50 overflow-hidden">
            {!selected ? (
              <div className="h-full flex items-center justify-center">
                <EmptyState
                  icon={MessageSquare}
                  title={t('home.pickOne')}
                  description={t('home.pickOneHint')}
                />
              </div>
            ) : isAction(selected) ? (
              <ActionPanel item={selected} onChanged={load} />
            ) : selected.kind === 'request' ? (
              <RequestChat item={selected} onChanged={load} />
            ) : selected.kind === 'agent' ? (
              <AgentDetail
                item={selected}
                agent={selectedAgent}
                thread={threadFor(selected.agentId)}
                onChanged={load}
              />
            ) : (
              <div className="h-full overflow-y-auto p-4">
                <div className="mb-3 text-[11px] text-surface-500">
                  {selected.projectName}
                  {selected.taskKey ? ` · ${selected.taskKey}` : ''}
                </div>
                {/* The task modal's control, reused: the answer shapes an agent can
                    offer are the same wherever the question is read. */}
                <BlockerPanel
                  blocker={{
                    id: selected.id,
                    kind: selected.answerKind || 'free_text',
                    header: selected.title,
                    question: selected.preview,
                    context: selected.context || '',
                    status: selected.status,
                    options: selected.options || [],
                  }}
                  onAnswer={answerBlocker}
                />
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
