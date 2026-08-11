import { useState } from 'react';
import { Bot, ChevronDown, ChevronRight, Terminal } from 'lucide-react';
import Avatar from 'boring-avatars';
import ModalShell from '../../components/ModalShell';
import { AVATAR_COLORS } from '../../lib/constants';
import { useTranslation } from '../../i18n/I18nProvider';
import { AGENT_AVATAR_VARIANTS } from './agentStatus';

/**
 * Ready-made configurations, because the hard part of registering an agent is not
 * the form — it is knowing what to put in the source field. Each of these is a
 * shape the author actually runs, so the first agent can be added by picking one
 * and editing a name.
 */
const PRESETS = [
  {
    key: 'kubectl',
    labelKey: 'agents.preset.kubectl',
    values: {
      sourceKind: 'command',
      source: 'kubectl logs -f deploy/DEPLOYMENT -n NAMESPACE --tail=20',
      workingPattern: '',
      errorPattern: '(?i)error|crashloop|rollback|panic',
      helpPattern: '(?i)needs? (your )?(input|approval|help)|awaiting (input|approval)',
      donePattern: '',
      actionPattern: '',
    },
  },
  {
    key: 'remediator',
    labelKey: 'agents.preset.remediator',
    values: {
      sourceKind: 'command',
      source: '/usr/bin/tail -F -q -n 20 ~/repo/.state/launchd.out.log ~/repo/.state/launchd.err.log',
      // Heartbeats are excluded on purpose: a cycle ticking over is not work, and
      // counting it as such leaves the agent permanently orange.
      workingPattern:
        '"status":"(investigation_started|codex_started|codex_completed|tests_started|tests_completed|publication_started|remediation_completed)"',
      errorPattern: '"status":"[a-z_]*(fail|error)',
      helpPattern: '"status":"(security_blocked|publication_blocked)"',
      donePattern: '"status":"(cycle_ok|perf_cycle_ok|poll_ok)"',
      actionPattern: '"status":"draft_mr_created"',
    },
  },
  {
    key: 'launchd',
    labelKey: 'agents.preset.launchd',
    values: {
      sourceKind: 'file',
      source: '~/.claude/workflow-reviews/review.log',
      workingPattern: '',
      errorPattern: '(?i)error|failed|traceback',
      helpPattern: '(?i)needs? (your )?(input|decision)',
      donePattern: '(?i)review complete|done',
      actionPattern: '',
    },
  },
  {
    key: 'logfile',
    labelKey: 'agents.preset.logfile',
    values: {
      sourceKind: 'file',
      source: '~/path/to/agent.log',
      workingPattern: '',
      errorPattern: '(?i)error|exception',
      helpPattern: '(?i)needs? (your )?input',
      donePattern: '',
      actionPattern: '',
    },
  },
];

const BLANK = {
  name: '',
  avatarVariant: 'beam',
  avatarSeed: '',
  sourceKind: 'file',
  source: '',
  idleAfterSecs: 45,
  workingPattern: '',
  errorPattern: '',
  helpPattern: '',
  donePattern: '',
  actionPattern: '',
};

/**
 * Register or edit a watched agent.
 *
 * `agent` present means edit. The seed is generated once, at creation, and then
 * left alone: it is what keeps an agent's face stable across a rename, so
 * regenerating it on every save would defeat the point.
 */
export default function AgentFormModal({ agent, onClose, onSubmit }) {
  const { t } = useTranslation();
  const editing = !!agent;
  const [form, setForm] = useState(() =>
    agent
      ? {
          name: agent.name || '',
          avatarVariant: agent.avatarVariant || 'beam',
          avatarSeed: agent.avatarSeed || '',
          sourceKind: agent.sourceKind || 'file',
          source: agent.source || '',
          idleAfterSecs: agent.idleAfterSecs ?? 45,
          workingPattern: agent.workingPattern || '',
          errorPattern: agent.errorPattern || '',
          helpPattern: agent.helpPattern || '',
          donePattern: agent.donePattern || '',
          actionPattern: agent.actionPattern || '',
        }
      : { ...BLANK, avatarSeed: `${Date.now()}` }
  );
  const [advanced, setAdvanced] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState(null);

  const set = (key) => (e) => setForm((f) => ({ ...f, [key]: e.target.value }));

  const applyPreset = (preset) => {
    setForm((f) => ({ ...f, ...preset.values }));
    // Patterns arrive with the preset, so open the section that shows what it did
    // rather than applying rules the user cannot see.
    setAdvanced(true);
  };

  const submit = async (e) => {
    e.preventDefault();
    setError(null);
    setSaving(true);
    try {
      await onSubmit({ ...form, idleAfterSecs: Number(form.idleAfterSecs) || 45 });
      onClose();
    } catch (reason) {
      // Regex and source errors come back from the backend validator, which is the
      // same code the watcher uses, so a saved agent always starts.
      setError(reason?.message || String(reason));
    } finally {
      setSaving(false);
    }
  };

  const seed = form.avatarSeed || form.name || 'agent';

  return (
    <ModalShell
      title={editing ? t('agents.form.editTitle') : t('agents.form.createTitle')}
      subtitle={t('agents.form.subtitle')}
      icon={Bot}
      onClose={onClose}
      maxWidth="max-w-xl"
    >
      <form onSubmit={submit} className="px-5 py-4 space-y-4">
        <div className="flex items-start gap-4">
          <div className="flex flex-col items-center gap-2 shrink-0">
            <span className="rounded-full ring-2 ring-claude/40 inline-flex">
              <Avatar size={52} name={seed} variant={form.avatarVariant} colors={AVATAR_COLORS} />
            </span>
            <div className="flex gap-1">
              {AGENT_AVATAR_VARIANTS.map((variant) => (
                <button
                  key={variant}
                  type="button"
                  aria-label={variant}
                  aria-pressed={form.avatarVariant === variant}
                  onClick={() => setForm((f) => ({ ...f, avatarVariant: variant }))}
                  className={`rounded-full transition-opacity ${
                    form.avatarVariant === variant
                      ? 'ring-2 ring-claude opacity-100'
                      : 'opacity-50 hover:opacity-90'
                  }`}
                >
                  <Avatar size={18} name={seed} variant={variant} colors={AVATAR_COLORS} />
                </button>
              ))}
            </div>
            <button
              type="button"
              onClick={() => setForm((f) => ({ ...f, avatarSeed: `${Date.now()}${Math.random()}` }))}
              className="text-[10px] text-surface-500 hover:text-claude"
            >
              {t('agents.form.shuffle')}
            </button>
          </div>

          <div className="flex-1 space-y-3 min-w-0">
            <div>
              <label htmlFor="agent-name" className="block text-xs text-surface-400 mb-1">
                {t('agents.form.name')}
              </label>
              <input
                id="agent-name"
                value={form.name}
                onChange={set('name')}
                placeholder={t('agents.form.namePlaceholder')}
                className="input-field w-full"
                required
                autoFocus
              />
            </div>

            {!editing && (
              <div>
                <span className="block text-xs text-surface-400 mb-1">
                  {t('agents.form.presets')}
                </span>
                <div className="flex flex-wrap gap-1.5">
                  {PRESETS.map((preset) => (
                    <button
                      key={preset.key}
                      type="button"
                      onClick={() => applyPreset(preset)}
                      className="px-2 py-1 rounded-md text-[11px] bg-surface-800 border border-surface-700 text-surface-300 hover:border-claude/40 hover:text-claude"
                    >
                      {t(preset.labelKey)}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>

        <div>
          <span className="block text-xs text-surface-400 mb-1">{t('agents.form.sourceKind')}</span>
          <div className="flex gap-2">
            {[
              { value: 'file', labelKey: 'agents.form.kindFile' },
              { value: 'command', labelKey: 'agents.form.kindCommand' },
            ].map((option) => (
              <button
                key={option.value}
                type="button"
                onClick={() => setForm((f) => ({ ...f, sourceKind: option.value }))}
                className={`flex-1 px-3 py-2 rounded-lg text-xs border transition-colors ${
                  form.sourceKind === option.value
                    ? 'bg-claude/15 border-claude/50 text-claude'
                    : 'bg-surface-800 border-surface-700 text-surface-400 hover:text-surface-200'
                }`}
              >
                {option.value === 'command' ? (
                  <Terminal size={11} className="inline mr-1.5 -mt-0.5" />
                ) : null}
                {t(option.labelKey)}
              </button>
            ))}
          </div>
        </div>

        <div>
          <label htmlFor="agent-source" className="block text-xs text-surface-400 mb-1">
            {t('agents.form.source')}
          </label>
          <input
            id="agent-source"
            value={form.source}
            onChange={set('source')}
            placeholder={
              form.sourceKind === 'file'
                ? t('agents.form.sourcePlaceholderFile')
                : t('agents.form.sourcePlaceholderCommand')
            }
            className="input-field w-full font-mono text-xs"
            required
          />
          <p className="text-[10px] text-surface-600 mt-1">
            {form.sourceKind === 'file'
              ? t('agents.form.helpFile')
              : t('agents.form.helpCommand')}
          </p>
        </div>

        <button
          type="button"
          onClick={() => setAdvanced((v) => !v)}
          className="flex items-center gap-1 text-xs text-surface-400 hover:text-surface-200"
        >
          {advanced ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
          {t('agents.form.advanced')}
        </button>

        {advanced && (
          <div className="space-y-3 pl-1 border-l-2 border-surface-800">
            <div className="pl-3">
              <label htmlFor="agent-idle" className="block text-xs text-surface-400 mb-1">
                {t('agents.form.idleAfter')}
              </label>
              <input
                id="agent-idle"
                type="number"
                min="5"
                max="86400"
                value={form.idleAfterSecs}
                onChange={set('idleAfterSecs')}
                className="input-field w-28"
              />
              <p className="text-[10px] text-surface-600 mt-1">{t('agents.form.idleHelp')}</p>
            </div>

            {[
              { key: 'actionPattern', labelKey: 'agents.form.actionPattern', hintKey: 'agents.form.actionPatternHint' },
              { key: 'helpPattern', labelKey: 'agents.form.helpPattern', hintKey: 'agents.form.helpPatternHint' },
              { key: 'errorPattern', labelKey: 'agents.form.errorPattern', hintKey: 'agents.form.errorPatternHint' },
              { key: 'donePattern', labelKey: 'agents.form.donePattern', hintKey: 'agents.form.donePatternHint' },
              { key: 'workingPattern', labelKey: 'agents.form.workingPattern', hintKey: 'agents.form.workingPatternHint' },
            ].map((field) => (
              <div key={field.key} className="pl-3">
                <label htmlFor={`agent-${field.key}`} className="block text-xs text-surface-400 mb-1">
                  {t(field.labelKey)}
                </label>
                <input
                  id={`agent-${field.key}`}
                  value={form[field.key]}
                  onChange={set(field.key)}
                  placeholder={t('agents.form.regexPlaceholder')}
                  className="input-field w-full font-mono text-xs"
                />
                <p className="text-[10px] text-surface-600 mt-1">{t(field.hintKey)}</p>
              </div>
            ))}
          </div>
        )}

        {error && (
          <div className="px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-400">
            {error}
          </div>
        )}

        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            onClick={onClose}
            className="px-3 py-1.5 rounded-lg text-xs text-surface-400 hover:text-surface-200"
          >
            {t('agents.form.cancel')}
          </button>
          <button
            type="submit"
            disabled={saving}
            className="px-4 py-1.5 rounded-lg text-xs font-medium bg-claude text-white hover:bg-claude-dark disabled:opacity-50"
          >
            {saving ? t('agents.form.saving') : editing ? t('agents.form.save') : t('agents.form.create')}
          </button>
        </div>
      </form>
    </ModalShell>
  );
}
