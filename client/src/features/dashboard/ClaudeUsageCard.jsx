import { useEffect, useMemo, useState } from 'react';
import { Bot, Gauge, RefreshCw, Zap } from 'lucide-react';
import { api } from '../../lib/api';
import { formatTokens } from '../../lib/formatters';
import { normalizeModelName } from './dashboardHelpers';

// Cache outside component so it survives dashboard remounts.
export let usageCache = null;
export function setUsageCache(val) {
  usageCache = val;
}

function durationLabel(minutes) {
  if (!minutes) return 'Usage window';
  if (minutes % 10080 === 0) return `${minutes / 10080} week`;
  if (minutes % 1440 === 0) return `${minutes / 1440} day`;
  if (minutes % 60 === 0) return `${minutes / 60} hour`;
  return `${minutes} min`;
}

function resetLabel(epochSeconds) {
  if (!epochSeconds) return null;
  const date = new Date(epochSeconds * 1000);
  if (Number.isNaN(date.getTime())) return null;
  return date.toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

function codexLimitRows(account) {
  const payload = account?.rateLimits;
  if (!payload) return [];
  const rows = [];
  const append = (name, group) => {
    if (!group || typeof group !== 'object') return;
    for (const key of ['primary', 'secondary']) {
      const window = group[key];
      if (!window || typeof window !== 'object' || window.usedPercent == null) continue;
      rows.push({
        id: `${name}-${key}-${window.windowDurationMins || ''}`,
        name: name || (key === 'primary' ? 'Session' : 'Weekly'),
        tier: key,
        usedPercent: Math.max(0, Math.min(100, Number(window.usedPercent) || 0)),
        windowDurationMins: window.windowDurationMins,
        resetsAt: window.resetsAt,
      });
    }
  };
  append(payload.limitName || payload.limitId || 'Codex', payload.rateLimits || payload);
  for (const [id, group] of Object.entries(payload.rateLimitsByLimitId || {})) {
    append(group.limitName || group.limitId || id, group);
  }
  return rows.filter((row, index) => {
    const signature = `${row.tier}-${row.windowDurationMins}-${row.usedPercent}-${row.resetsAt}`;
    return (
      rows.findIndex(
        (item) => `${item.tier}-${item.windowDurationMins}-${item.usedPercent}-${item.resetsAt}` === signature,
      ) === index
    );
  });
}

function QuotaPanel({ provider, providerData }) {
  if (provider === 'codex') {
    const account = providerData?.account;
    const rows = codexLimitRows(account);
    const identity = account?.account?.account || account?.account;
    const summary = account?.usage?.summary || account?.usage?.usage?.summary;
    return (
      <div className="rounded-xl border border-surface-700/40 bg-surface-900/45 p-3">
        <div className="flex items-center gap-2 mb-2">
          <Gauge size={12} className="text-orange-400" />
          <span className="text-[10px] font-semibold uppercase tracking-wider text-surface-400">Codex account</span>
          {account?.fastMode && (
            <span className="ml-auto rounded bg-orange-500/10 px-1.5 py-0.5 text-[9px] font-medium text-orange-300">
              Fast mode
            </span>
          )}
        </div>
        {!account?.available ? (
          <div className="text-[11px] text-surface-500">
            {account?.error || 'Install and sign in to the Codex CLI to load account limits.'}
          </div>
        ) : (
          <>
            <div className="flex flex-wrap gap-x-3 gap-y-1 text-[10px] text-surface-500 mb-3">
              <span>{identity?.email || identity?.planType || 'Signed-in Codex CLI'}</span>
              {account.version && <span className="font-mono">{account.version}</span>}
              {summary?.lifetimeTokens != null && <span>{formatTokens(summary.lifetimeTokens)} lifetime tokens</span>}
            </div>
            {rows.length > 0 ? (
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                {rows.map((row) => {
                  const remaining = Math.max(0, 100 - row.usedPercent);
                  return (
                    <div key={row.id} className="rounded-lg border border-surface-700/30 bg-surface-800/40 px-3 py-2">
                      <div className="flex items-center gap-2 text-[10px]">
                        <span className="font-medium text-surface-300 truncate">{row.name}</span>
                        <span className="ml-auto text-surface-500">{durationLabel(row.windowDurationMins)}</span>
                      </div>
                      <div className="mt-1.5 h-1.5 rounded-full bg-surface-700 overflow-hidden">
                        <div className="h-full rounded-full bg-orange-400" style={{ width: `${remaining}%` }} />
                      </div>
                      <div className="mt-1 flex justify-between text-[9px] text-surface-500">
                        <span>{remaining.toFixed(0)}% remaining</span>
                        {resetLabel(row.resetsAt) && <span>Resets {resetLabel(row.resetsAt)}</span>}
                      </div>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div className="text-[11px] text-surface-500">This Codex account did not return rate-limit windows.</div>
            )}
          </>
        )}
      </div>
    );
  }

  const limits = providerData?.limits;
  const reset = resetLabel(limits?.resets_at);
  return (
    <div className="rounded-xl border border-surface-700/40 bg-surface-900/45 p-3">
      <div className="flex items-center gap-2 mb-1.5">
        <Gauge size={12} className="text-purple-400" />
        <span className="text-[10px] font-semibold uppercase tracking-wider text-surface-400">Claude account</span>
        {limits?.status && (
          <span
            className={`ml-auto rounded px-1.5 py-0.5 text-[9px] font-medium ${limits.status === 'allowed' ? 'bg-emerald-500/10 text-emerald-400' : 'bg-red-500/10 text-red-400'}`}
          >
            {limits.status}
          </span>
        )}
      </div>
      {limits?.rate_limit_type ? (
        <div className="text-[11px] text-surface-500">
          Last event: {limits.rate_limit_type}
          {reset ? ` · resets ${reset}` : ''}. Claude Code does not expose a reliable remaining percentage through this
          integration.
        </div>
      ) : (
        <div className="text-[11px] text-surface-500">
          Remaining session and weekly quota is not exposed by the local Claude Code interface. Limit events will appear
          here when Claude emits one.
        </div>
      )}
    </div>
  );
}

export function ClaudeUsageCard() {
  const [data, setData] = useState(usageCache);
  const [provider, setProvider] = useState('claude');
  const [refreshing, setRefreshing] = useState(false);

  const load = () => {
    setRefreshing(true);
    return api
      .getClaudeUsage()
      .then((next) => {
        usageCache = next;
        setData(next);
      })
      .catch((error) => console.error('Failed to load AI usage:', error))
      .finally(() => setRefreshing(false));
  };

  useEffect(() => {
    if (usageCache) setData(usageCache);
    load();
  }, []);

  const providerData = data?.providers?.[provider] || (provider === 'claude' ? data : null);
  const usage = providerData?.usage || {};
  const models = providerData?.models || [];
  const timeline = providerData?.timeline || [];
  const totalTokens = (usage.input_tokens || 0) + (usage.output_tokens || 0);
  const inputPercent = totalTokens > 0 ? ((usage.input_tokens || 0) / totalTokens) * 100 : 0;
  const maxTokens = Math.max(...timeline.map((point) => point.tokens || 0), 1);
  const providerTotals = useMemo(() => {
    const result = {};
    for (const key of ['claude', 'codex']) {
      const value = data?.providers?.[key]?.usage || {};
      result[key] = (value.input_tokens || 0) + (value.output_tokens || 0);
    }
    return result;
  }, [data]);

  if (!data) return null;

  return (
    <div className="mb-8 rounded-xl bg-gradient-to-br from-surface-800/80 to-surface-900 border border-surface-700/50 overflow-hidden">
      <div className="flex items-center gap-2 px-5 py-3 border-b border-surface-700/30">
        <Zap size={14} className="text-claude" />
        <h2 className="text-sm font-semibold">AI usage</h2>
        <div className="ml-3 flex rounded-lg bg-surface-900/60 p-0.5">
          {['claude', 'codex'].map((key) => (
            <button
              key={key}
              type="button"
              onClick={() => setProvider(key)}
              className={`rounded-md px-2.5 py-1 text-[10px] font-medium capitalize ${provider === key ? (key === 'codex' ? 'bg-orange-500/15 text-orange-300' : 'bg-purple-500/15 text-purple-300') : 'text-surface-500 hover:text-surface-300'}`}
            >
              {key} <span className="ml-1 opacity-60">{formatTokens(providerTotals[key] || 0)}</span>
            </button>
          ))}
        </div>
        <button
          type="button"
          onClick={load}
          disabled={refreshing}
          className="ml-auto p-1.5 text-surface-500 hover:text-surface-200 disabled:opacity-50"
          title="Refresh usage"
        >
          <RefreshCw size={12} className={refreshing ? 'animate-spin' : ''} />
        </button>
      </div>

      <div className="p-5 space-y-5">
        <QuotaPanel provider={provider} providerData={providerData} />

        <div className="grid grid-cols-2 sm:grid-cols-4 gap-4">
          <div>
            <div className="text-[10px] text-surface-500 uppercase tracking-wider mb-1">Tracked tokens</div>
            <div className="text-xl font-bold text-surface-100">{formatTokens(totalTokens)}</div>
            <div className="flex items-center gap-2 mt-1">
              <div className="flex-1 h-1.5 rounded-full bg-surface-700 overflow-hidden">
                <div className="h-full bg-blue-500 rounded-full" style={{ width: `${inputPercent}%` }} />
              </div>
              <span className="text-[9px] text-surface-600">{inputPercent.toFixed(0)}% input</span>
            </div>
          </div>
          <div>
            <div className="text-[10px] text-surface-500 uppercase tracking-wider mb-1">Tracked cost</div>
            <div className="text-xl font-bold text-surface-100">${(usage.total_cost || 0).toFixed(2)}</div>
            <div className="text-[10px] text-surface-600 mt-1">Local model pricing</div>
          </div>
          <div>
            <div className="text-[10px] text-surface-500 uppercase tracking-wider mb-1">Turns</div>
            <div className="text-xl font-bold text-surface-100">{(usage.total_turns || 0).toLocaleString()}</div>
            <div className="text-[10px] text-surface-600 mt-1">Across {usage.tasks_with_usage || 0} tasks</div>
          </div>
          <div>
            <div className="text-[10px] text-surface-500 uppercase tracking-wider mb-1">Provider</div>
            <div
              className={`text-xl font-bold capitalize ${provider === 'codex' ? 'text-orange-300' : 'text-purple-300'}`}
            >
              {provider}
            </div>
            <div className="text-[10px] text-surface-600 mt-1">
              {provider === 'codex' ? 'Fast mode always on' : 'Claude Code'}
            </div>
          </div>
        </div>

        {totalTokens === 0 ? (
          <div className="rounded-lg border border-dashed border-surface-700/50 py-5 text-center text-xs text-surface-600">
            No tracked {provider} task usage yet.
          </div>
        ) : (
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-5">
            <div>
              <div className="text-[10px] text-surface-500 uppercase tracking-wider mb-2">Models / versions</div>
              <div className="space-y-2">
                {models.map((modelRow) => {
                  const modelTokens = (modelRow.input_tokens || 0) + (modelRow.output_tokens || 0);
                  const percent = totalTokens > 0 ? (modelTokens / totalTokens) * 100 : 0;
                  const label = normalizeModelName(modelRow.model);
                  return (
                    <div key={modelRow.model || 'unknown'} className="flex items-center gap-2.5">
                      <div
                        className={`w-2 h-2 rounded-full flex-shrink-0 ${provider === 'codex' ? 'bg-orange-400' : label === 'opus' ? 'bg-purple-400' : label === 'sonnet' ? 'bg-blue-400' : 'bg-green-400'}`}
                      />
                      <span className="text-[11px] text-surface-300 w-28 truncate" title={modelRow.model}>
                        {label}
                      </span>
                      <div className="flex-1 h-1.5 rounded-full bg-surface-700 overflow-hidden">
                        <div
                          className={`h-full rounded-full ${provider === 'codex' ? 'bg-orange-400' : 'bg-purple-400'}`}
                          style={{ width: `${percent}%` }}
                        />
                      </div>
                      <span className="text-[10px] text-surface-500 w-12 text-right">{formatTokens(modelTokens)}</span>
                    </div>
                  );
                })}
              </div>
            </div>
            {timeline.length > 1 && (
              <div>
                <div className="text-[10px] text-surface-500 uppercase tracking-wider mb-2">Last 30 days</div>
                <div className="flex items-end gap-px h-16">
                  {timeline.slice(-30).map((point) => (
                    <div
                      key={point.day}
                      className={`flex-1 rounded-t-sm ${provider === 'codex' ? 'bg-orange-400/50 hover:bg-orange-400/80' : 'bg-purple-400/50 hover:bg-purple-400/80'}`}
                      style={{ height: `${Math.max(2, ((point.tokens || 0) / maxTokens) * 100)}%` }}
                      title={`${point.day}: ${formatTokens(point.tokens || 0)} tokens`}
                    />
                  ))}
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
