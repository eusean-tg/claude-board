import { useEffect, useMemo, useRef, useState } from 'react';
import { Archive, Bot, CircleStop, GitMerge, Loader2, Plus, Send, Settings2, Sparkles, User, X } from 'lucide-react';
import MDEditor from '@uiw/react-md-editor';
import { api } from '../../lib/api';
import { getEffortOptionsForModel, normalizeEffortForModel } from '../../lib/constants';
import { formatTokens } from '../../lib/formatters';
import { IS_TAURI } from '../../lib/tauriEvents';
import { getModelLabel, getModelProvider, useModels } from '../../lib/useModels';

export default function ChatSidebar({ projectId, projectName, onClose }) {
  const { models } = useModels();
  const [threads, setThreads] = useState([]);
  const [activeThreadId, setActiveThreadId] = useState(null);
  const [messages, setMessages] = useState([]);
  const [input, setInput] = useState('');
  const [sendingThreadIds, setSendingThreadIds] = useState(() => new Set());
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [error, setError] = useState(null);
  const messagesEndRef = useRef(null);
  const inputRef = useRef(null);
  const activeThreadIdRef = useRef(null);
  const thread = threads.find((item) => item.id === activeThreadId) || null;

  useEffect(() => {
    activeThreadIdRef.current = activeThreadId;
  }, [activeThreadId]);

  const updateThread = (threadId, next) => {
    setThreads((current) =>
      current.map((item) => {
        if (item.id !== threadId) return item;
        return typeof next === 'function' ? next(item) : { ...item, ...next };
      }),
    );
  };

  const loadMessages = async (threadId) => {
    const rows = await api.getOrchestratorMessages(threadId);
    setMessages(rows || []);
  };

  useEffect(() => {
    if (!projectId || !IS_TAURI) return;
    let active = true;
    setThreads([]);
    setActiveThreadId(null);
    setMessages([]);
    setError(null);
    api
      .getOrchestrator(projectId)
      .then(async (next) => {
        if (!active) return;
        const allThreads = await api.listOrchestratorThreads(projectId);
        if (!active) return;
        setThreads(allThreads?.length ? allThreads : [next]);
        setActiveThreadId(next.id);
        const rows = await api.getOrchestratorMessages(next.id);
        if (active) setMessages(rows || []);
      })
      .catch((reason) => active && setError(reason.message || String(reason)));
    return () => {
      active = false;
    };
  }, [projectId]);

  useEffect(() => {
    inputRef.current?.focus();
  }, [activeThreadId]);

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [messages, sendingThreadIds]);

  const effortOptions = useMemo(() => getEffortOptionsForModel(thread?.model), [thread?.model]);
  const busy = !!thread && (sendingThreadIds.has(thread.id) || thread.status === 'running');
  const totalTokens = (thread?.input_tokens || 0) + (thread?.output_tokens || 0);

  const saveSettings = async (model, effort = thread?.effort || 'medium') => {
    if (!thread || busy) return;
    const provider = getModelProvider(model);
    const normalizedEffort = normalizeEffortForModel(model, effort);
    setError(null);
    try {
      const updated = await api.updateOrchestratorSettings(thread.id, provider, model, normalizedEffort);
      updateThread(thread.id, updated);
    } catch (reason) {
      setError(reason.message || String(reason));
    }
  };

  const handleSend = async () => {
    if (!input.trim() || busy || !thread || !IS_TAURI) return;
    const content = input.trim();
    setInput('');
    setError(null);
    setMessages((current) => [
      ...current,
      { id: `pending-${Date.now()}`, role: 'user', content, message_kind: 'message' },
    ]);
    setSendingThreadIds((current) => new Set(current).add(thread.id));
    updateThread(thread.id, { status: 'running' });
    try {
      const response = await api.orchestratorSend(thread.id, content);
      updateThread(thread.id, response.thread);
      if (activeThreadIdRef.current === thread.id) await loadMessages(thread.id);
    } catch (reason) {
      setError(reason.message || String(reason));
      const refreshed = (await api.listOrchestratorThreads(projectId).catch(() => [])) || [];
      if (refreshed.length) setThreads(refreshed);
      if (activeThreadIdRef.current === thread.id) await loadMessages(thread.id).catch(() => {});
    } finally {
      setSendingThreadIds((current) => {
        const next = new Set(current);
        next.delete(thread.id);
        return next;
      });
      inputRef.current?.focus();
    }
  };

  const stop = async () => {
    if (!thread) return;
    await api.stopOrchestrator(thread.id);
    setSendingThreadIds((current) => {
      const next = new Set(current);
      next.delete(thread.id);
      return next;
    });
    updateThread(thread.id, { status: 'idle' });
    await loadMessages(thread.id).catch(() => {});
  };

  const selectThread = async (threadId) => {
    setActiveThreadId(threadId);
    setMessages([]);
    setError(null);
    await loadMessages(threadId).catch((reason) => setError(reason.message || String(reason)));
  };

  const createFork = async () => {
    if (!thread) return;
    setError(null);
    try {
      const fork = await api.forkOrchestratorThread(thread.id);
      setThreads((current) => [...current, fork]);
      await selectThread(fork.id);
      setInput('');
      inputRef.current?.focus();
    } catch (reason) {
      setError(reason.message || String(reason));
    }
  };

  const archiveFork = async () => {
    if (!thread || thread.is_primary) return;
    const parentId = thread.parent_thread_id || threads.find((item) => item.is_primary)?.id;
    await api.archiveOrchestratorThread(thread.id);
    setThreads((current) => current.filter((item) => item.id !== thread.id));
    if (parentId) await selectThread(parentId);
  };

  const mergeFork = async () => {
    if (!thread || thread.is_primary || busy) return;
    setError(null);
    try {
      await api.mergeOrchestratorThread(thread.id);
      const parentId = thread.parent_thread_id || threads.find((item) => item.is_primary)?.id;
      const refreshed = await api.listOrchestratorThreads(projectId);
      setThreads(refreshed || []);
      if (parentId) await selectThread(parentId);
    } catch (reason) {
      setError(reason.message || String(reason));
    }
  };

  const handleKeyDown = (event) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      handleSend();
    }
  };

  if (!IS_TAURI) return null;

  return (
    <div className="w-[420px] flex-shrink-0 border-l border-surface-800 flex flex-col bg-surface-900 h-full">
      <div className="flex items-center justify-between px-3 py-2.5 border-b border-surface-800 flex-shrink-0">
        <div className="flex items-center gap-2 min-w-0">
          <div className="w-7 h-7 rounded-lg bg-claude/10 flex items-center justify-center flex-shrink-0">
            <Sparkles size={14} className="text-claude" />
          </div>
          <div className="min-w-0">
            <h3 className="text-sm font-medium truncate">Team Lead</h3>
            <p className="text-[10px] text-surface-500 truncate">{projectName}</p>
          </div>
        </div>
        <div className="flex items-center gap-1">
          <button
            onClick={createFork}
            disabled={!thread}
            className="p-1.5 rounded-lg text-surface-500 hover:text-claude hover:bg-surface-800 disabled:opacity-40"
            title="Fork this conversation"
          >
            <Plus size={14} />
          </button>
          {busy && (
            <button onClick={stop} className="p-1.5 rounded-lg text-red-400 hover:bg-red-500/10" title="Stop">
              <CircleStop size={14} />
            </button>
          )}
          <button
            onClick={() => setSettingsOpen((open) => !open)}
            className={`p-1.5 rounded-lg transition-colors ${settingsOpen ? 'bg-surface-800 text-surface-200' : 'text-surface-500 hover:text-surface-300 hover:bg-surface-800'}`}
            title="Team Lead model settings"
          >
            <Settings2 size={14} />
          </button>
          <button onClick={onClose} className="p-1.5 rounded-lg text-surface-400 hover:text-surface-200 hover:bg-surface-800">
            <X size={16} />
          </button>
        </div>
      </div>

      {threads.length > 0 && (
        <div className="flex items-center gap-1 overflow-x-auto border-b border-surface-800 px-2 py-1.5">
          {threads.map((item) => (
            <button
              key={item.id}
              onClick={() => selectThread(item.id)}
              className={`flex min-w-0 max-w-[150px] items-center gap-1.5 rounded-md px-2 py-1 text-[10px] transition-colors ${item.id === activeThreadId ? 'bg-surface-700 text-surface-100' : 'text-surface-500 hover:bg-surface-800 hover:text-surface-300'}`}
              title={item.title}
            >
              <span
                className={`h-1.5 w-1.5 flex-shrink-0 rounded-full ${item.status === 'running' ? 'animate-pulse bg-amber-400' : item.last_error ? 'bg-red-400' : 'bg-emerald-500'}`}
              />
              <span className="truncate">{item.is_primary ? 'Main' : item.title}</span>
            </button>
          ))}
        </div>
      )}

      {settingsOpen && thread && (
        <div className="border-b border-surface-800 bg-surface-900/95 p-3 space-y-2">
          <div className="grid grid-cols-[1fr_110px] gap-2">
            <label className="space-y-1">
              <span className="text-[9px] uppercase tracking-wider text-surface-600">Model</span>
              <select
                value={thread.model}
                disabled={busy}
                onChange={(event) => saveSettings(event.target.value)}
                className="input-field text-[11px] py-1.5"
              >
                {models.map((model) => (
                  <option key={model.value} value={model.value}>
                    {model.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1">
              <span className="text-[9px] uppercase tracking-wider text-surface-600">Effort</span>
              <select
                value={thread.effort}
                disabled={busy}
                onChange={(event) => saveSettings(thread.model, event.target.value)}
                className="input-field text-[11px] py-1.5"
              >
                {effortOptions.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <div className="flex items-center gap-2 text-[9px] text-surface-600">
            <span>{thread.provider === 'codex' ? 'Codex' : 'Claude'}</span>
            <span>•</span>
            <span>{thread.provider === 'codex' ? 'Fast mode (always on)' : 'Standard provider speed'}</span>
            {thread.resolved_model && (
              <>
                <span>•</span>
                <span className="truncate">Resolved: {thread.resolved_model}</span>
              </>
            )}
          </div>
        </div>
      )}

      <div className="flex items-center justify-between px-3 py-1.5 border-b border-surface-800/70 text-[9px] text-surface-600">
        <span>{thread ? getModelLabel(thread.model, models) : 'Loading Team Lead…'}</span>
        <span>{totalTokens > 0 ? `${formatTokens(totalTokens)} cumulative tokens` : 'Persistent project context'}</span>
      </div>

      {thread && !thread.is_primary && (
        <div className="flex items-center justify-between gap-2 border-b border-surface-800 bg-violet-500/5 px-3 py-2">
          <div className="min-w-0">
            <div className="text-[10px] font-medium text-violet-300">Parallel fork</div>
            <div className="truncate text-[9px] text-surface-600">Independent session · merge the outcome when finished</div>
          </div>
          <div className="flex flex-shrink-0 items-center gap-1">
            <button
              onClick={mergeFork}
              disabled={busy || !messages.some((message) => message.role === 'assistant')}
              className="flex items-center gap-1 rounded-md bg-violet-500/15 px-2 py-1 text-[9px] text-violet-300 hover:bg-violet-500/25 disabled:opacity-40"
              title="Merge the latest answer into the parent and archive this fork"
            >
              <GitMerge size={10} /> Merge & close
            </button>
            <button
              onClick={archiveFork}
              disabled={busy}
              className="rounded-md p-1 text-surface-500 hover:bg-surface-800 hover:text-surface-300 disabled:opacity-40"
              title="Archive without merging"
            >
              <Archive size={11} />
            </button>
          </div>
        </div>
      )}

      <div className="flex-1 overflow-y-auto px-4 py-3 space-y-4">
        {!thread && !error && (
          <div className="h-full flex items-center justify-center text-surface-500 text-xs">
            <Loader2 size={14} className="animate-spin mr-2" /> Loading Team Lead…
          </div>
        )}
        {thread && messages.length === 0 && (
          <div className="flex flex-col items-center justify-center h-full text-center px-4">
            <div className="w-12 h-12 rounded-2xl bg-claude/10 flex items-center justify-center mb-4">
              <Sparkles size={22} className="text-claude" />
            </div>
            <h4 className="text-sm font-medium text-surface-300 mb-2">Your project Team Lead</h4>
            <p className="text-xs text-surface-500 mb-4 leading-relaxed">
              Persistent across sessions, aware of every workspace repository, and able to delegate tracked work.
            </p>
            <div className="space-y-1.5 w-full">
              {[
                'Summarize this project and its current priorities',
                'What work is blocked right now?',
                'Plan the next highest-impact task',
              ].map((suggestion) => (
                <button
                  key={suggestion}
                  onClick={() => {
                    setInput(suggestion);
                    inputRef.current?.focus();
                  }}
                  className="w-full text-left px-3 py-2 text-xs text-surface-400 bg-surface-800/50 hover:bg-surface-800 hover:text-surface-200 rounded-lg transition-colors"
                >
                  {suggestion}
                </button>
              ))}
            </div>
          </div>
        )}

        {messages.map((message) => (
          <div key={message.id} className="flex gap-2.5">
            <div
              className={`w-6 h-6 rounded-lg flex items-center justify-center flex-shrink-0 mt-0.5 ${message.role === 'user' ? 'bg-surface-700' : message.role === 'system' ? 'bg-red-500/10' : 'bg-claude/10'}`}
            >
              {message.role === 'user' ? (
                <User size={12} className="text-surface-300" />
              ) : (
                <Bot size={12} className={message.role === 'system' ? 'text-red-400' : 'text-claude'} />
              )}
            </div>
            <div className="flex-1 min-w-0">
              {message.role === 'assistant' ? (
                <div data-color-mode="dark" className="chat-md-content">
                  <MDEditor.Markdown
                    source={message.content}
                    style={{ backgroundColor: 'transparent', color: '#d4cbbe', fontSize: '13px', lineHeight: '1.6' }}
                  />
                </div>
              ) : (
                <div className={`text-sm leading-relaxed whitespace-pre-wrap break-words ${message.role === 'system' ? 'text-red-400' : 'text-surface-200'}`}>
                  {message.content}
                </div>
              )}
            </div>
          </div>
        ))}

        {busy && (
          <div className="flex gap-2.5">
            <div className="w-6 h-6 rounded-lg bg-claude/10 flex items-center justify-center flex-shrink-0">
              <Loader2 size={12} className="text-claude animate-spin" />
            </div>
            <div className="flex items-center gap-1.5 text-xs text-surface-500">Thinking…</div>
          </div>
        )}
        <div ref={messagesEndRef} />
      </div>

      {error && <div className="mx-3 mb-2 rounded-lg bg-red-500/10 px-3 py-2 text-[11px] text-red-400">{error}</div>}

      <div className="border-t border-surface-800 p-3 flex-shrink-0">
        <div className="flex items-end gap-2">
          <textarea
            ref={inputRef}
            value={input}
            onChange={(event) => setInput(event.target.value)}
            onKeyDown={handleKeyDown}
            placeholder="Ask your Team Lead…"
            rows={1}
            className="flex-1 px-3 py-2 bg-surface-800 border border-surface-700 rounded-lg text-sm text-surface-100 placeholder-surface-500 resize-none focus:outline-none focus:ring-1 focus:ring-claude max-h-24"
            style={{ minHeight: '36px' }}
            disabled={busy || !thread}
          />
          <button
            onClick={handleSend}
            disabled={!input.trim() || busy || !thread}
            className="p-2 rounded-lg bg-claude hover:bg-claude-light disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex-shrink-0"
          >
            <Send size={14} className="text-white" />
          </button>
        </div>
        <p className="text-[9px] text-surface-600 mt-1.5 text-center">Enter to send · Shift+Enter for a new line</p>
      </div>
    </div>
  );
}
