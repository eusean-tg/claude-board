import { useEffect, useState } from 'react';
import { Check, Pencil, Plus, SlidersHorizontal, Trash2, X } from 'lucide-react';
import { DEFAULT_EFFORT, DEFAULT_MODEL, getEffortOptionsForModel, normalizeEffortForModel } from '../lib/constants';

const GRANULARITIES = [
  { value: 'high-level', label: 'High-level plan' },
  { value: 'balanced', label: 'Balanced plan' },
  { value: 'detailed', label: 'Detailed plan' },
];

function emptyDraft(models, initialPreset) {
  const model = initialPreset?.model || models[0]?.value || DEFAULT_MODEL;
  return {
    id: null,
    name: initialPreset?.name || '',
    model,
    effort: normalizeEffortForModel(model, initialPreset?.effort || DEFAULT_EFFORT),
    granularity: initialPreset?.granularity || 'balanced',
  };
}

export default function PresetEditorModal({
  models,
  presets,
  savePresets,
  initialPreset = null,
  manage = false,
  onClose,
}) {
  const [draft, setDraft] = useState(() => emptyDraft(models, initialPreset));
  const [showForm, setShowForm] = useState(!manage);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);
  const efforts = getEffortOptionsForModel(draft.model);

  useEffect(() => {
    if (!models.some((item) => item.value === draft.model) && models[0]) {
      setDraft((current) => ({
        ...current,
        model: models[0].value,
        effort: normalizeEffortForModel(models[0].value, current.effort),
      }));
    }
  }, [models, draft.model]);

  const beginNew = () => {
    setDraft(emptyDraft(models, initialPreset));
    setShowForm(true);
    setError(null);
  };

  const beginEdit = (preset) => {
    setDraft({
      ...preset,
      effort: normalizeEffortForModel(preset.model, preset.effort),
    });
    setShowForm(true);
    setError(null);
  };

  const save = async () => {
    if (!draft.name.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const next = {
        ...draft,
        id: draft.id || `preset-${Date.now()}`,
        name: draft.name.trim(),
        effort: normalizeEffortForModel(draft.model, draft.effort),
      };
      await savePresets(draft.id ? presets.map((item) => (item.id === draft.id ? next : item)) : [...presets, next]);
      if (manage) {
        setShowForm(false);
        setDraft(emptyDraft(models, initialPreset));
      } else {
        onClose();
      }
    } catch (e) {
      setError(e?.message || String(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (presetId) => {
    setBusy(true);
    setError(null);
    try {
      await savePresets(presets.filter((item) => item.id !== presetId));
      if (draft.id === presetId) {
        setShowForm(false);
        setDraft(emptyDraft(models, initialPreset));
      }
    } catch (e) {
      setError(e?.message || String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-[80] flex items-center justify-center bg-black/60 p-4" onMouseDown={onClose}>
      <div
        className="w-full max-w-lg rounded-xl border border-surface-700 bg-surface-900 shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-surface-700/50 px-4 py-3">
          <SlidersHorizontal size={15} className="text-claude" />
          <div>
            <h3 className="text-sm font-semibold text-surface-100">Quick presets</h3>
            <p className="text-[10px] text-surface-500">
              Save a model, valid effort level, and planning detail together.
            </p>
          </div>
          <button type="button" onClick={onClose} className="ml-auto p-1 text-surface-500 hover:text-surface-200">
            <X size={15} />
          </button>
        </div>

        <div className="max-h-[70vh] overflow-y-auto p-4 space-y-3">
          {manage && (
            <div className="space-y-1.5">
              {presets.length === 0 && (
                <div className="rounded-lg border border-dashed border-surface-700 p-4 text-center text-xs text-surface-500">
                  No quick presets yet.
                </div>
              )}
              {presets.map((preset) => (
                <div
                  key={preset.id}
                  className="flex items-center gap-3 rounded-lg border border-surface-700/40 bg-surface-800/50 px-3 py-2"
                >
                  <div className="min-w-0 flex-1">
                    <div className="text-xs font-medium text-surface-200 truncate">{preset.name}</div>
                    <div className="text-[10px] text-surface-500 truncate">
                      {models.find((item) => item.value === preset.model)?.label || preset.model} · {preset.effort} ·{' '}
                      {GRANULARITIES.find((item) => item.value === preset.granularity)?.label || preset.granularity}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => beginEdit(preset)}
                    className="p-1.5 text-surface-400 hover:text-surface-100"
                    title="Edit preset"
                  >
                    <Pencil size={12} />
                  </button>
                  <button
                    type="button"
                    onClick={() => remove(preset.id)}
                    disabled={busy}
                    className="p-1.5 text-surface-500 hover:text-red-400 disabled:opacity-50"
                    title="Delete preset"
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              ))}
              {!showForm && (
                <button
                  type="button"
                  onClick={beginNew}
                  className="flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-claude bg-claude/15 hover:bg-claude/25 rounded-lg"
                >
                  <Plus size={12} /> Add preset
                </button>
              )}
            </div>
          )}

          {showForm && (
            <div className="rounded-xl border border-claude/30 bg-surface-800/35 p-3 space-y-3">
              <div className="flex items-center justify-between">
                <span className="text-xs font-semibold text-surface-200">
                  {draft.id ? 'Edit preset' : 'New preset'}
                </span>
                {manage && (
                  <button
                    type="button"
                    onClick={() => setShowForm(false)}
                    className="text-[11px] text-surface-500 hover:text-surface-200"
                  >
                    Cancel
                  </button>
                )}
              </div>
              <label className="block">
                <span className="text-[10px] font-semibold uppercase tracking-wide text-surface-500">Name</span>
                <input
                  value={draft.name}
                  onChange={(event) => setDraft({ ...draft, name: event.target.value })}
                  placeholder="e.g. Fast implementation"
                  autoFocus
                  className="mt-1 w-full rounded-lg border border-surface-700 bg-surface-900 px-3 py-2 text-xs text-surface-200 focus:outline-none focus:ring-1 focus:ring-claude"
                />
              </label>
              <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
                <label className="block">
                  <span className="text-[10px] font-semibold uppercase tracking-wide text-surface-500">Model</span>
                  <select
                    value={draft.model}
                    onChange={(event) => {
                      const model = event.target.value;
                      setDraft({ ...draft, model, effort: normalizeEffortForModel(model, draft.effort) });
                    }}
                    className="mt-1 w-full rounded-lg border border-surface-700 bg-surface-900 px-2 py-2 text-[11px] text-surface-200"
                  >
                    {models.map((item) => (
                      <option key={item.value} value={item.value}>
                        {item.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="block">
                  <span className="text-[10px] font-semibold uppercase tracking-wide text-surface-500">Effort</span>
                  <select
                    value={draft.effort}
                    onChange={(event) => setDraft({ ...draft, effort: event.target.value })}
                    className="mt-1 w-full rounded-lg border border-surface-700 bg-surface-900 px-2 py-2 text-[11px] text-surface-200"
                  >
                    {efforts.map((item) => (
                      <option key={item.value} value={item.value}>
                        {item.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="block">
                  <span className="text-[10px] font-semibold uppercase tracking-wide text-surface-500">
                    Planning detail
                  </span>
                  <select
                    value={draft.granularity}
                    onChange={(event) => setDraft({ ...draft, granularity: event.target.value })}
                    className="mt-1 w-full rounded-lg border border-surface-700 bg-surface-900 px-2 py-2 text-[11px] text-surface-200"
                  >
                    {GRANULARITIES.map((item) => (
                      <option key={item.value} value={item.value}>
                        {item.label}
                      </option>
                    ))}
                  </select>
                </label>
              </div>
              <div className="rounded-lg bg-surface-900/60 px-3 py-2 text-[10px] text-surface-500">
                Effort options automatically follow the selected provider. Codex runs use Fast mode by default.
              </div>
              {error && <div className="text-[11px] text-red-400">{error}</div>}
              <div className="flex justify-end">
                <button
                  type="button"
                  onClick={save}
                  disabled={busy || !draft.name.trim()}
                  className="flex items-center gap-1.5 rounded-lg bg-claude px-3 py-1.5 text-xs font-medium text-white hover:bg-claude-light disabled:opacity-40"
                >
                  <Check size={12} /> {draft.id ? 'Save changes' : 'Create preset'}
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
