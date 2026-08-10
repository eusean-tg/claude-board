import { useEffect, useMemo, useRef, useState } from 'react';
import { Bot, CircleStop, Loader2, Send, Settings2, Sparkles, User, X } from 'lucide-react';
import MDEditor from '@uiw/react-md-editor';
import { api } from '../../lib/api';
import { getEffortOptionsForModel, getModelProvider, normalizeEffortForModel } from '../../lib/constants';
import { formatTokens } from '../../lib/formatters';
import { IS_TAURI } from '../../lib/tauriEvents';
import { getModelLabel, useModels } from '../../lib/useModels';

export default function ChatSidebar({ projectId, projectName, onClose }) {
  const { models } = useModels();
  const [thread, setThread] = useState(null);
  const [messages, setMessages] = useState([]);
  const [input, setInput] = useState('');
  const [sending, setSending] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [error, setError] = useState(null);
  const messagesEndRef = useRef(null);
  const inputRef = useRef(null);

  const loadMessages = async (threadId) => {
    const rows = await api.getOrchestratorMessages(threadId);
    setMessages(rows || []);
  };

  useEffect(() => {
    if (!projectId || !IS_TAURI) return;
    let active = true;
    setThread(null);
    setMessages([]);
    setError(null);
    api
      .getOrchestrator(projectId)
      .then(async (next) => {
        if (!active) return;
        setThread(next);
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
  }, [thread?.id]);

  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [messages, sending]);

  const effortOptions = useMemo(() => getEffortOptionsForModel(thread?.model), [thread?.model]);
  const busy = sending || thread?.status === 'running';
  const totalTokens = (thread?.input_tokens || 0) + (thread?.output_tokens || 0);

  const saveSettings = async (model, effort = thread?.effort || 'medium') => {
    if (!thread || busy) return;
    const provider = getModelProvider(model);
    const normalizedEffort = normalizeEffortForModel(model, effort);
    setError(null);
    try {
      const updated = await api.updateOrchestratorSettings(thread.id, provider, model, normalizedEffort);
      setThread(updated);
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
    setSending(true);
    setThread((current) => ({ ...current, status: 'running' }));
    try {
      const response = await api.orchestratorSend(thread.id, content);
      setThread(response.thread);
      await loadMessages(thread.id);
    } catch (reason) {
      setError(reason.message || String(reason));
      const refreshed = await api.getOrchestrator(projectId).catch(() => null);
      if (refreshed) setThread(refreshed);
      await loadMessages(thread.id).catch(() => {});
    } finally {
      setSending(false);
      inputRef.current?.focus();
    }
  };

  const stop = async () => {
    if (!thread) return;
    await api.stopOrchestrator(thread.id);
    setSending(false);
    setThread((current) => ({ ...current, status: 'idle' }));
    await loadMessages(thread.id).catch(() => {});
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
