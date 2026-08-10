import { SlidersHorizontal } from 'lucide-react';

export default function QuickPresetButtons({ presets, onApply, model, effort, granularity }) {
  if (!presets?.length) return null;

  return (
    <div>
      <div className="flex items-center gap-1 text-[11px] font-medium text-surface-500 mb-1.5">
        <SlidersHorizontal size={11} /> Quick presets
      </div>
      <div className="flex flex-wrap gap-1.5">
        {presets.map((preset) => {
          const active =
            preset.model === model &&
            preset.effort === effort &&
            (granularity == null || preset.granularity === granularity);
          return (
            <button
              key={preset.id}
              type="button"
              onClick={() => onApply(preset)}
              title={`${preset.model} · ${preset.effort}${granularity == null ? '' : ` · ${preset.granularity}`}`}
              className={`px-2.5 py-1 rounded-lg text-[11px] font-medium border transition-colors ${
                active
                  ? 'bg-claude/20 border-claude/40 text-claude'
                  : 'bg-surface-800/60 border-surface-700/50 text-surface-400 hover:text-surface-200'
              }`}
            >
              {preset.name}
            </button>
          );
        })}
      </div>
    </div>
  );
}
