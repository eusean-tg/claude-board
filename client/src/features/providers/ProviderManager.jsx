import { useEffect, useState } from 'react';
import { CheckCircle2, Gauge, RefreshCw, Terminal, Zap } from 'lucide-react';
import { api } from '../../lib/api';
import ClaudeManager from '../claude-manager/ClaudeManager';

function CodexManager() {
  const [snapshot, setSnapshot] = useState(null);
  const [loading, setLoading] = useState(true);

  const load = () => {
    setLoading(true);
    api
      .getClaudeUsage()
      .then((data) => setSnapshot(data?.providers?.codex?.account || null))
      .catch((error) => setSnapshot({ available: false, error: error?.message || String(error) }))
      .finally(() => setLoading(false));
  };

  useEffect(load, []);

  const identity = snapshot?.account?.account || snapshot?.account;
  return (
    <div className="space-y-4">
      <div className="rounded-xl border border-orange-500/20 bg-gradient-to-br from-orange-500/10 to-surface-900 p-5">
        <div className="flex items-start gap-3">
          <div className="rounded-lg bg-orange-500/15 p-2 text-orange-300">
            <Terminal size={18} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold text-surface-100">OpenAI Codex</h2>
              {snapshot?.available && <CheckCircle2 size={13} className="text-emerald-400" />}
              <button
                type="button"
                onClick={load}
                disabled={loading}
                className="ml-auto p-1.5 text-surface-500 hover:text-surface-200 disabled:opacity-50"
                title="Refresh Codex status"
              >
                <RefreshCw size={13} className={loading ? 'animate-spin' : ''} />
              </button>
            </div>
            <p className="mt-1 text-xs text-surface-500">
              Claude Board runs Codex as a first-class task provider and records its tokens separately from Claude.
            </p>
          </div>
        </div>
      </div>

      <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
        <div className="rounded-xl border border-surface-700/40 bg-surface-800/35 p-4">
          <div className="text-[10px] uppercase tracking-wider text-surface-500">CLI</div>
          <div className="mt-1 text-sm font-medium text-surface-200">
            {snapshot?.version || (loading ? 'Checking…' : 'Not detected')}
          </div>
        </div>
        <div className="rounded-xl border border-surface-700/40 bg-surface-800/35 p-4">
          <div className="text-[10px] uppercase tracking-wider text-surface-500">Account</div>
          <div className="mt-1 text-sm font-medium text-surface-200 truncate">
            {identity?.email || identity?.planType || (snapshot?.available ? 'Connected' : 'Not connected')}
          </div>
        </div>
        <div className="rounded-xl border border-surface-700/40 bg-surface-800/35 p-4">
          <div className="flex items-center gap-1 text-[10px] uppercase tracking-wider text-surface-500">
            <Zap size={10} /> Execution mode
          </div>
          <div className="mt-1 text-sm font-medium text-orange-300">Fast · always on</div>
        </div>
      </div>

      {!snapshot?.available && !loading && (
        <div className="rounded-xl border border-amber-500/20 bg-amber-500/5 p-4">
          <div className="text-xs font-medium text-amber-300">Codex setup needed</div>
          <p className="mt-1 text-[11px] text-surface-500">
            {snapshot?.error || 'The Codex CLI could not be reached.'}
          </p>
          <div className="mt-3 space-y-1 rounded-lg bg-surface-950/70 p-3 font-mono text-[11px] text-surface-300">
            <div>npm install -g @openai/codex</div>
            <div>codex login</div>
          </div>
        </div>
      )}

      <div className="rounded-xl border border-surface-700/40 bg-surface-800/35 p-4">
        <div className="flex items-center gap-2 text-xs font-medium text-surface-300">
          <Gauge size={13} className="text-orange-300" /> Usage and limits
        </div>
        <p className="mt-1 text-[11px] text-surface-500">
          The dashboard's AI usage card shows locally tracked Codex tokens by model, plus session and weekly windows
          returned by your signed-in Codex account.
        </p>
      </div>
    </div>
  );
}

export default function ProviderManager() {
  const [provider, setProvider] = useState('claude');
  return (
    <div>
      <div className="mb-5 flex items-center gap-1 rounded-xl border border-surface-700/40 bg-surface-800/40 p-1">
        {['claude', 'codex'].map((key) => (
          <button
            key={key}
            type="button"
            onClick={() => setProvider(key)}
            className={`flex-1 rounded-lg px-3 py-2 text-xs font-medium capitalize transition-colors ${provider === key ? (key === 'codex' ? 'bg-orange-500/15 text-orange-300' : 'bg-purple-500/15 text-purple-300') : 'text-surface-500 hover:text-surface-300'}`}
          >
            {key}
          </button>
        ))}
      </div>
      {provider === 'claude' ? <ClaudeManager /> : <CodexManager />}
    </div>
  );
}
