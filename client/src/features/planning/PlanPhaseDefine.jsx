import { Sparkles, Cpu, AlertCircle, Zap, ChevronDown, ChevronRight, Brain, Star, Plus, Pencil } from 'lucide-react';
import { GRANULARITIES } from './planningConstants';
import { getEffortOptionsForModel, normalizeEffortForModel } from '../../lib/constants';
import { useModels } from '../../lib/useModels';
import { useModelPreferences } from '../../lib/useModelPreferences';
import QuickPresetButtons from '../../components/QuickPresetButtons';
import PresetEditorModal from '../../components/PresetEditorModal';
import MDEditor from '@uiw/react-md-editor';
import { useState } from 'react';

function MdPreview({ content }) {
  if (!content) return null;
  return (
    <div data-color-mode="dark" className="md-preview-compact">
      <MDEditor.Markdown
        source={content}
        style={{ backgroundColor: 'transparent', color: '#a8a29e', fontSize: '11px', lineHeight: '1.5' }}
      />
    </div>
  );
}

export function PlanPhaseDefine({
  topic,
  setTopic,
  context,
  setContext,
  model,
  setModel,
  effort,
  setEffort,
  granularity,
  setGranularity,
  error,
  analysis,
  showAnalysis,
  setShowAnalysis,
  showContext,
  setShowContext,
  t,
}) {
  const { models: MODELS } = useModels();
  const { favorites, presets, orderedModels, toggleFavorite, savePresets } = useModelPreferences(MODELS);
  const [presetEditor, setPresetEditor] = useState(null);
  const displayModels = [
    ...orderedModels.filter((item) => favorites.includes(item.value)),
    ...orderedModels.filter((item) => !favorites.includes(item.value)),
  ];
  const efforts = getEffortOptionsForModel(model);
  const selectModel = (nextModel) => {
    setModel(nextModel);
    setEffort(normalizeEffortForModel(nextModel, effort));
  };
  const renderModel = (item, section = 'all') => (
    <div key={`${section}-${item.value}`} className="flex gap-1">
      <button
        type="button"
        onClick={() => selectModel(item.value)}
        className={`flex-1 px-2.5 py-2 rounded-lg text-[11px] font-semibold text-left transition-all duration-200 border ${
          model === item.value
            ? `${item.color} ring-1 ring-current/30 border-current/20`
            : 'bg-transparent text-surface-500 hover:text-surface-300 border-transparent hover:bg-surface-800/60'
        }`}
      >
        {item.label}
      </button>
      <button
        type="button"
        onClick={() => toggleFavorite(item.value).catch(console.error)}
        title={favorites.includes(item.value) ? 'Remove favorite' : 'Add favorite'}
        className={`px-1.5 rounded-lg ${
          favorites.includes(item.value) ? 'text-amber-400' : 'text-surface-600 hover:text-surface-300'
        }`}
      >
        <Star size={11} fill={favorites.includes(item.value) ? 'currentColor' : 'none'} />
      </button>
    </div>
  );
  return (
    <div className="space-y-4">
      {/* Error Alert */}
      {error && (
        <div className="space-y-3">
          <div className="flex items-start gap-2.5 bg-red-500/10 border border-red-500/20 rounded-xl px-4 py-3">
            <AlertCircle size={15} className="text-red-400 flex-shrink-0 mt-0.5" />
            <div>
              <p className="text-xs text-red-400 font-medium">{t('planning.planningFailed')}</p>
              <p className="text-[11px] text-red-400/70 mt-0.5">{error}</p>
            </div>
          </div>
          {/* Show Claude's output so user can see what went wrong */}
          {analysis && (
            <div className="bg-surface-800/40 border border-surface-700/30 rounded-xl overflow-hidden">
              <button
                onClick={() => setShowAnalysis(!showAnalysis)}
                className="flex items-center gap-1.5 w-full text-left px-4 py-2.5 text-xs font-medium text-surface-400 hover:text-surface-300 transition-colors"
              >
                {showAnalysis ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                <Brain size={12} /> Claude Output
              </button>
              {showAnalysis && (
                <div className="px-4 pb-3 max-h-48 overflow-y-auto">
                  <MdPreview content={analysis} />
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Topic Card */}
      <div className="bg-surface-800/40 border border-surface-700/30 rounded-xl p-4">
        <label className="flex items-center gap-2 text-xs font-medium text-surface-300 mb-2.5">
          <Sparkles size={13} className="text-claude" />
          {t('planning.whatToBuild')}
        </label>
        <textarea
          value={topic}
          onChange={(e) => setTopic(e.target.value)}
          placeholder={t('planning.topicPlaceholder')}
          rows={3}
          autoFocus
          className="w-full px-3.5 py-2.5 bg-surface-900/60 border border-surface-700/40 rounded-lg text-sm text-surface-200 focus:outline-none focus:ring-1 focus:ring-claude/50 focus:border-claude/30 placeholder-surface-600 resize-none transition-all duration-200"
        />
      </div>

      {/* Context Toggle */}
      <div>
        <button
          onClick={() => setShowContext(!showContext)}
          className="flex items-center gap-1.5 text-[11px] font-medium text-surface-500 hover:text-surface-300 transition-colors"
        >
          {showContext ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
          {t('planning.context')}
          <span className="text-surface-600 font-normal">({t('common.optional')})</span>
        </button>
        {showContext && (
          <div className="mt-2 bg-surface-800/40 border border-surface-700/30 rounded-xl p-4">
            <textarea
              value={context}
              onChange={(e) => setContext(e.target.value)}
              placeholder={t('planning.contextPlaceholder')}
              rows={2}
              className="w-full px-3.5 py-2.5 bg-surface-900/60 border border-surface-700/40 rounded-lg text-xs text-surface-300 focus:outline-none focus:ring-1 focus:ring-claude/50 focus:border-claude/30 placeholder-surface-600 resize-none transition-all duration-200"
            />
          </div>
        )}
      </div>

      {/* Presets follow Additional Context so the planning flow reads top-to-bottom. */}
      <div className="bg-surface-800/40 border border-surface-700/30 rounded-xl p-3">
        <QuickPresetButtons
          presets={presets}
          model={model}
          effort={effort}
          granularity={granularity}
          onApply={(preset) => {
            setModel(preset.model);
            setEffort(normalizeEffortForModel(preset.model, preset.effort));
            setGranularity(preset.granularity);
          }}
        />
        <div className={`flex gap-2 ${presets.length ? 'mt-2.5 pt-2.5 border-t border-surface-700/30' : ''}`}>
          <button
            type="button"
            onClick={() => setPresetEditor({ mode: 'new' })}
            className="flex items-center gap-1 px-2.5 py-1 text-[11px] font-medium rounded-md bg-claude/15 hover:bg-claude/25 text-claude"
          >
            <Plus size={11} /> Add preset
          </button>
          {presets.length > 0 && (
            <button
              type="button"
              onClick={() => setPresetEditor({ mode: 'manage' })}
              className="flex items-center gap-1 px-2.5 py-1 text-[11px] font-medium rounded-md bg-surface-700/40 hover:bg-surface-700 text-surface-300"
            >
              <Pencil size={10} /> Edit presets
            </button>
          )}
        </div>
      </div>

      {/* Configuration Cards — 3 columns */}
      <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
        {/* Granularity Card */}
        <div className="bg-surface-800/40 border border-surface-700/30 rounded-xl p-3">
          <label className="block text-[11px] font-medium text-surface-400 mb-2">{t('planning.taskBreakdown')}</label>
          <div className="space-y-1">
            {GRANULARITIES.map((g) => (
              <button
                key={g.value}
                onClick={() => setGranularity(g.value)}
                className={`w-full px-2.5 py-2 rounded-lg text-left transition-all duration-200 border ${
                  granularity === g.value
                    ? `${g.color} ring-1 ring-current/30 border-current/20`
                    : 'bg-transparent text-surface-500 hover:text-surface-300 border-transparent hover:bg-surface-800/60'
                }`}
              >
                <div className="text-[11px] font-semibold">{g.label}</div>
                <div className="text-[9px] opacity-70 mt-0.5">{g.desc}</div>
              </button>
            ))}
          </div>
        </div>

        {/* Model Card */}
        <div className="bg-surface-800/40 border border-surface-700/30 rounded-xl p-3">
          <label className="flex items-center gap-1 text-[11px] font-medium text-surface-400 mb-2">
            <Cpu size={11} /> {t('planning.model')}
          </label>
          <div className="space-y-1">{displayModels.map((item) => renderModel(item))}</div>
        </div>

        {/* Effort Card */}
        <div className="bg-surface-800/40 border border-surface-700/30 rounded-xl p-3">
          <label className="flex items-center gap-1 text-[11px] font-medium text-surface-400 mb-2">
            <Zap size={11} /> {t('planning.effort')}
          </label>
          <div className="space-y-1">
            {efforts.map((e) => (
              <button
                key={e.value}
                onClick={() => setEffort(e.value)}
                className={`w-full px-2.5 py-2 rounded-lg text-[11px] font-semibold text-left transition-all duration-200 border ${
                  effort === e.value
                    ? `${e.color} ring-1 ring-current/30 border-current/20`
                    : 'bg-transparent text-surface-500 hover:text-surface-300 border-transparent hover:bg-surface-800/60'
                }`}
              >
                {e.label}
              </button>
            ))}
          </div>
        </div>
      </div>
      {presetEditor && (
        <PresetEditorModal
          models={orderedModels}
          presets={presets}
          savePresets={savePresets}
          initialPreset={presetEditor.mode === 'new' ? { model, effort, granularity } : null}
          manage={presetEditor.mode === 'manage'}
          onClose={() => setPresetEditor(null)}
        />
      )}
    </div>
  );
}
