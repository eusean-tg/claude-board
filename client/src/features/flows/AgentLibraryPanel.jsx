import { useCallback, useEffect, useState } from 'react';
import { Bot, Brain, Pencil, Plus, Sparkles, Trash2 } from 'lucide-react';
import { api } from '../../lib/api';
import { useModels } from '../../lib/useModels';
import EmptyState from '../../components/EmptyState';
import InlineDeleteConfirm from '../../components/InlineDeleteConfirm';
import Spinner from '../../components/Spinner';

const COLORS = ['#6B7280', '#EF4444', '#F59E0B', '#10B981', '#3B82F6', '#8B5CF6', '#EC4899', '#14B8A6'];

function blankDraft() {
  return {
    name: '',
    description: '',
    color: '#8B5CF6',
    avatarSeed: '',
    prompt: '',
    model: 'sonnet',
    thinkingEffort: 'medium',
    permissionMode: 'inherit',
    allowedTools: '',
    skills: [],
    mcpServersText: '{}',
    memory: '',
  };
}

function draftFrom(agent) {
  return {
    ...blankDraft(),
    ...agent,
    mcpServersText: JSON.stringify(agent.mcpServers || {}, null, 2),
  };
}

function Field({ label, children }) {
  return (
    <label className="block text-xs text-surface-400 space-y-1">
      <span>{label}</span>
      {children}
    </label>
  );
}

const inputClass =
  'w-full px-3 py-2 bg-surface-900 border border-surface-700 rounded-lg text-sm text-surface-100 focus:outline-none focus:ring-1 focus:ring-claude';

function AgentForm({ draft, setDraft, skills, mcpServers, importableAgents, models, onSave, onCancel, saving }) {
  const importAgent = (name) => {
    const imported = importableAgents.find((agent) => agent.name === name);
    if (!imported) return;
    setDraft((current) => ({
      ...current,
      name: imported.name || current.name,
      description: imported.description || '',
      prompt: imported.prompt || current.prompt,
      model: imported.model && imported.model !== 'inherit' ? imported.model : current.model,
      allowedTools: imported.tools || current.allowedTools,
      avatarSeed: imported.name || current.avatarSeed,
    }));
  };

  const toggleSkill = (name) => {
    setDraft((current) => ({
      ...current,
      skills: current.skills.includes(name)
        ? current.skills.filter((skill) => skill !== name)
        : [...current.skills, name],
    }));
  };

  return (
    <form onSubmit={onSave} className="space-y-4">
      {importableAgents.length > 0 && (
        <Field label="Import from Claude Manager">
          <select className={inputClass} defaultValue="" onChange={(event) => importAgent(event.target.value)}>
            <option value="">Choose an existing Claude agent…</option>
            {importableAgents.map((agent) => (
              <option key={`${agent.type || 'agent'}:${agent.name}`} value={agent.name}>
                {agent.name}
              </option>
            ))}
          </select>
        </Field>
      )}

      <div className="grid grid-cols-2 gap-3">
        <Field label="Name">
          <input
            className={inputClass}
            value={draft.name}
            onChange={(event) => setDraft((current) => ({ ...current, name: event.target.value }))}
            autoFocus
          />
        </Field>
        <Field label="Avatar seed">
          <input
            className={inputClass}
            value={draft.avatarSeed}
            placeholder="Defaults to the name"
            onChange={(event) => setDraft((current) => ({ ...current, avatarSeed: event.target.value }))}
          />
        </Field>
      </div>

      <Field label="Description">
        <input
          className={inputClass}
          value={draft.description}
          onChange={(event) => setDraft((current) => ({ ...current, description: event.target.value }))}
        />
      </Field>

      <Field label="Agent instructions">
        <textarea
          className={`${inputClass} resize-y`}
          rows={4}
          value={draft.prompt}
          onChange={(event) => setDraft((current) => ({ ...current, prompt: event.target.value }))}
        />
      </Field>

      <div className="grid grid-cols-3 gap-3">
        <Field label="Model">
          <select
            className={inputClass}
            value={draft.model}
            onChange={(event) => setDraft((current) => ({ ...current, model: event.target.value }))}
          >
            {models.map((model) => (
              <option key={model.value} value={model.value}>
                {model.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Thinking effort">
          <select
            className={inputClass}
            value={draft.thinkingEffort}
            onChange={(event) => setDraft((current) => ({ ...current, thinkingEffort: event.target.value }))}
          >
            {['low', 'medium', 'high', 'xhigh', 'max'].map((effort) => (
              <option key={effort} value={effort}>
                {effort}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Permissions">
          <select
            className={inputClass}
            value={draft.permissionMode}
            onChange={(event) => setDraft((current) => ({ ...current, permissionMode: event.target.value }))}
          >
            <option value="inherit">Inherit project</option>
            <option value="auto-accept">Auto-accept</option>
            <option value="allow-tools">Allow selected tools</option>
            <option value="default">Ask normally</option>
          </select>
        </Field>
      </div>

      {draft.permissionMode === 'allow-tools' && (
        <Field label="Allowed tools">
          <input
            className={inputClass}
            value={draft.allowedTools}
            placeholder="Read, Edit, Bash(git *)"
            onChange={(event) => setDraft((current) => ({ ...current, allowedTools: event.target.value }))}
          />
        </Field>
      )}

      <div>
        <div className="text-xs text-surface-400 mb-2">Skills</div>
        {skills.length === 0 ? (
          <p className="text-xs text-surface-600">No custom skills installed.</p>
        ) : (
          <div className="flex flex-wrap gap-2">
            {skills.map((skill) => (
              <label
                key={skill.name}
                className="flex items-center gap-1.5 rounded-full border border-surface-700 bg-surface-900 px-2.5 py-1.5 text-xs text-surface-300"
              >
                <input
                  type="checkbox"
                  checked={draft.skills.includes(skill.name)}
                  onChange={() => toggleSkill(skill.name)}
                  className="accent-claude"
                />
                {skill.name}
              </label>
            ))}
          </div>
        )}
      </div>

      <div>
        <Field label="Additional MCP servers">
          <textarea
            className={`${inputClass} font-mono text-xs resize-y`}
            rows={4}
            value={draft.mcpServersText}
            onChange={(event) => setDraft((current) => ({ ...current, mcpServersText: event.target.value }))}
          />
        </Field>
        {mcpServers.length > 0 && (
          <div className="flex flex-wrap gap-1.5 mt-2" aria-label="Detected MCP servers">
            {mcpServers.map((server) => (
              <span key={server.name} className="px-2 py-1 rounded bg-cyan-500/10 text-cyan-300 text-[10px]">
                {server.name} · {server.status || 'configured'}
              </span>
            ))}
          </div>
        )}
      </div>

      <div>
        <div className="mb-1 flex items-center justify-between text-xs text-surface-400">
          <label htmlFor="flow-agent-memory">Persistent memory</label>
          {draft.memory && <button type="button" onClick={() => setDraft((current) => ({ ...current, memory: '' }))} className="text-[10px] text-surface-500 hover:text-red-400">Clear memory</button>}
        </div>
        <textarea
          id="flow-agent-memory"
          className={`${inputClass} resize-y`}
          rows={4}
          value={draft.memory}
          placeholder="Facts and preferences this agent should retain across runs"
          onChange={(event) => setDraft((current) => ({ ...current, memory: event.target.value }))}
        />
      </div>

      <div>
        <div className="text-xs text-surface-400 mb-2">Color</div>
        <div className="flex gap-1.5">
          {COLORS.map((color) => (
            <button
              key={color}
              type="button"
              aria-label={`Use ${color}`}
              onClick={() => setDraft((current) => ({ ...current, color }))}
              className={`h-6 w-6 rounded-full transition-transform hover:scale-110 ${draft.color === color ? 'ring-2 ring-white/60 ring-offset-2 ring-offset-surface-900' : ''}`}
              style={{ backgroundColor: color }}
            />
          ))}
        </div>
      </div>

      <div className="flex justify-end gap-2 pt-1">
        <button type="button" onClick={onCancel} className="px-3 py-2 text-xs text-surface-400 hover:text-surface-200">
          Cancel
        </button>
        <button
          type="submit"
          disabled={!draft.name.trim() || saving}
          className="rounded-lg bg-claude px-3 py-2 text-xs text-white transition-colors hover:bg-claude-light disabled:opacity-50"
        >
          {draft.id ? 'Save changes' : 'Create'}
        </button>
      </div>
    </form>
  );
}

export default function AgentLibraryPanel({ projectId, promotedAgentId, onPromotionHandled }) {
  const [agents, setAgents] = useState([]);
  const [draft, setDraft] = useState(null);
  const [deletingId, setDeletingId] = useState(null);
  const [skills, setSkills] = useState([]);
  const [mcpServers, setMcpServers] = useState([]);
  const [importableAgents, setImportableAgents] = useState([]);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const { models } = useModels();

  const reload = useCallback(async () => {
    const next = await api.listFlowAgents(projectId);
    setAgents(Array.isArray(next) ? next : []);
  }, [projectId]);

  useEffect(() => {
    let active = true;
    const optional = (name) =>
      typeof api[name] === 'function' ? Promise.resolve().then(() => api[name]()).catch(() => []) : Promise.resolve([]);
    Promise.all([reload(), optional('listCustomSkills'), optional('listMcpServers'), optional('listAgents')])
      .then(([, nextSkills, nextServers, nextImports]) => {
        if (!active) return;
        setSkills(Array.isArray(nextSkills) ? nextSkills : []);
        setMcpServers(Array.isArray(nextServers) ? nextServers : []);
        setImportableAgents(Array.isArray(nextImports) ? nextImports : []);
        setLoading(false);
      })
      .catch((cause) => {
        if (active) {
          setError(cause?.message || String(cause));
          setLoading(false);
        }
      });
    return () => {
      active = false;
    };
  }, [reload]);

  useEffect(() => {
    if (promotedAgentId && agents.some((agent) => agent.id === promotedAgentId)) {
      onPromotionHandled?.();
    }
  }, [agents, onPromotionHandled, promotedAgentId]);

  const save = async (event) => {
    event.preventDefault();
    setError('');
    if (draft.permissionMode === 'allow-tools' && !draft.allowedTools.trim() && draft.skills.length === 0) {
      setError('Choose at least one allowed tool or skill.');
      return;
    }
    let parsedMcp;
    try {
      parsedMcp = JSON.parse(draft.mcpServersText || '{}');
      if (!parsedMcp || Array.isArray(parsedMcp) || typeof parsedMcp !== 'object') throw new Error('object');
    } catch {
      setError('Additional MCP servers must be a valid JSON object.');
      return;
    }
    const input = {
      projectId: draft.id ? draft.projectId : projectId,
      name: draft.name.trim(),
      description: draft.description.trim(),
      color: draft.color,
      avatarSeed: (draft.avatarSeed || draft.name).trim(),
      prompt: draft.prompt.trim(),
      model: draft.model,
      thinkingEffort: draft.thinkingEffort,
      permissionMode: draft.permissionMode,
      allowedTools: draft.allowedTools.trim(),
      skills: draft.skills,
      mcpServers: parsedMcp,
      memory: draft.memory,
    };
    setSaving(true);
    try {
      if (draft.id) await api.updateFlowAgent(draft.id, input);
      else await api.createFlowAgent(input);
      await reload();
      setDraft(null);
    } catch (cause) {
      setError(cause?.message || String(cause));
    } finally {
      setSaving(false);
    }
  };

  const remove = async () => {
    try {
      await api.deleteFlowAgent(deletingId);
      setDeletingId(null);
      await reload();
    } catch (cause) {
      setError(cause?.message || String(cause));
    }
  };

  return (
    <section className="relative" aria-labelledby="flow-agent-heading">
      <div className="mb-4 flex items-start justify-between gap-4">
        <div>
          <h3 id="flow-agent-heading" className="flex items-center gap-2 text-sm font-semibold text-surface-100">
            <Sparkles size={15} className="text-violet-300" /> Flow agents
          </h3>
          <p className="mt-1 text-xs text-surface-500">
            Reusable operators with their own instructions, tools, and memory.
          </p>
        </div>
        {!draft && (
          <button
            onClick={() => setDraft(blankDraft())}
            className="flex shrink-0 items-center gap-1.5 rounded-lg bg-claude px-3 py-2 text-xs text-white hover:bg-claude-light"
          >
            <Plus size={13} /> New Flow agent
          </button>
        )}
      </div>

      {error && (
        <div
          role="alert"
          className="mb-3 rounded-lg border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-300"
        >
          {error}
        </div>
      )}

      {loading ? (
        <Spinner />
      ) : draft ? (
        <div className="rounded-xl border border-violet-500/20 bg-surface-800/40 p-4">
          <div className="mb-4 flex items-center gap-2 border-b border-surface-700/60 pb-3">
            <div className="grid h-8 w-8 place-items-center rounded-lg bg-violet-500/15 text-violet-300">
              <Bot size={16} />
            </div>
            <div>
              <div className="text-sm font-medium text-surface-100">
                {draft.id ? `Edit ${draft.name}` : 'Configure a new operator'}
              </div>
              <div className="text-[10px] uppercase tracking-widest text-surface-500">Identity · runtime · context</div>
            </div>
          </div>
          <AgentForm
            draft={draft}
            setDraft={setDraft}
            skills={skills}
            mcpServers={mcpServers}
            importableAgents={importableAgents}
            models={models}
            onSave={save}
            onCancel={() => {
              setDraft(null);
              setError('');
            }}
            saving={saving}
          />
        </div>
      ) : agents.length === 0 ? (
        <EmptyState
          icon={Bot}
          title="No Flow agents yet"
          description="Create an operator to reuse a persona, tools, and memory across tasks."
        />
      ) : (
        <div className="space-y-2">
          {agents.map((agent) => (
            <article
              key={agent.id}
              className={`relative overflow-hidden rounded-xl border bg-surface-800/45 px-4 py-3 ${promotedAgentId === agent.id ? 'border-violet-400/70 ring-1 ring-violet-400/30' : 'border-surface-700/60'}`}
            >
              <div className="absolute inset-y-0 left-0 w-1" style={{ backgroundColor: agent.color || '#8B5CF6' }} />
              <div className="flex items-start justify-between gap-3 pl-1">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <h4 className="truncate text-sm font-medium text-surface-100">{agent.name}</h4>
                    <span className="rounded bg-surface-700/70 px-1.5 py-0.5 text-[10px] text-surface-400">
                      {agent.model}
                    </span>
                    {agent.memory && <Brain size={11} className="text-violet-300" aria-label="Has persistent memory" />}
                  </div>
                  {agent.description && <p className="mt-1 text-xs text-surface-400">{agent.description}</p>}
                  <div className="mt-2 flex flex-wrap gap-1.5 text-[10px] text-surface-500">
                    <span>{agent.thinkingEffort} effort</span>
                    <span>·</span>
                    <span>{agent.permissionMode === 'inherit' ? 'project permissions' : agent.permissionMode}</span>
                    {agent.skills?.length > 0 && (
                      <>
                        <span>·</span>
                        <span>
                          {agent.skills.length} skill{agent.skills.length === 1 ? '' : 's'}
                        </span>
                      </>
                    )}
                  </div>
                </div>
                <div className="flex shrink-0 gap-1">
                  <button
                    aria-label={`Edit ${agent.name}`}
                    onClick={() => setDraft(draftFrom(agent))}
                    className="rounded p-1.5 text-surface-400 hover:bg-surface-700 hover:text-surface-100"
                  >
                    <Pencil size={13} />
                  </button>
                  <button
                    aria-label={`Delete ${agent.name}`}
                    onClick={() => setDeletingId(agent.id)}
                    className="rounded p-1.5 text-surface-400 hover:bg-surface-700 hover:text-red-400"
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            </article>
          ))}
        </div>
      )}

      {deletingId && (
        <InlineDeleteConfirm
          message="Delete this Flow agent? Existing tasks keep their work but lose this agent configuration."
          onConfirm={remove}
          onCancel={() => setDeletingId(null)}
        />
      )}
    </section>
  );
}
