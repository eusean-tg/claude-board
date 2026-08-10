import { useState, useEffect, useCallback, useRef, useMemo } from 'react';
import { GitBranch, CalendarRange, Radio, X, Tag, ChevronDown, Loader2, Swords, GitFork, GitPullRequest, GitMerge } from 'lucide-react';
import { api } from '../../lib/api';
import { IS_TAURI, tauriListen } from '../../lib/tauriEvents';
import { useTranslation } from '../../i18n/I18nProvider';
import { getTagColor } from '../../lib/constants';
import { parseTags } from './TagBadge';
import PipelineStats from './PipelineStats';
import AgentCard from './AgentCard';
import DependencyGraph from './DependencyGraph';
import TimelineView from './TimelineView';
import ObservabilityPanel from './ObservabilityPanel';
import BattleView from './BattleView';

const STORAGE_KEY = 'claude-board:dag-positions:';

function loadPositions(projectId) {
  try {
    const raw = localStorage.getItem(STORAGE_KEY + projectId);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function savePositions(projectId, positions) {
  try {
    localStorage.setItem(STORAGE_KEY + projectId, JSON.stringify(positions));
  } catch {}
}

export default function OrchestrationView({ tasks, projectId, onViewLogs, onStatusChange, onViewDetail }) {
  const { t } = useTranslation();
  const [graphData, setGraphData] = useState({ tasks: [], edges: [], waves: [] });
  const [loading, setLoading] = useState(true);
  const [savedPositions, setSavedPositions] = useState(() => loadPositions(projectId));
  const [viewType, setViewType] = useState('graph'); // 'graph' | 'timeline' | 'live' | 'battle'
  const [tagFilter, setTagFilter] = useState([]);
  const [tagDropdownOpen, setTagDropdownOpen] = useState(false);
  const [gitResources, setGitResources] = useState([]);
  const [gitAction, setGitAction] = useState(null);
  const tagDropdownRef = useRef(null);
  const refreshCounter = useRef(0);

  useEffect(() => {
    if (!tagDropdownOpen) return;
    const close = (e) => {
      if (tagDropdownRef.current && !tagDropdownRef.current.contains(e.target)) setTagDropdownOpen(false);
    };
    window.addEventListener('mousedown', close);
    return () => window.removeEventListener('mousedown', close);
  }, [tagDropdownOpen]);

  const loadGraph = useCallback(() => {
    if (!IS_TAURI || !projectId) {
      setLoading(false);
      return;
    }
    api
      .getDependencyGraph(projectId)
      .then((data) => setGraphData(data))
      .catch((e) => console.error('Failed to load dependency graph:', e))
      .finally(() => setLoading(false));
  }, [projectId]);

  const loadGitResources = useCallback(() => {
    if (!IS_TAURI || !projectId) return;
    api.getGitResources(projectId).then(setGitResources).catch((e) => console.error('Failed to load branch inventory:', e));
  }, [projectId]);

  // Reload on task changes
  useEffect(() => {
    loadGraph();
    loadGitResources();
  }, [loadGraph, loadGitResources, tasks]);

  // Reload saved positions when project changes
  useEffect(() => {
    setSavedPositions(loadPositions(projectId));
  }, [projectId]);

  // Also reload on task:updated events (covers dependency changes)
  useEffect(() => {
    if (!IS_TAURI) return;
    return tauriListen('task:updated', () => {
      refreshCounter.current++;
      loadGraph();
      loadGitResources();
    });
  }, [loadGraph, loadGitResources]);

  // Tag filter
  const { activeTags, tagCounts } = useMemo(() => {
    const counts = {};
    tasks.forEach((t) =>
      parseTags(t.tags).forEach((tag) => {
        counts[tag] = (counts[tag] || 0) + 1;
      }),
    );
    return { activeTags: Object.keys(counts).sort((a, b) => counts[b] - counts[a]), tagCounts: counts };
  }, [tasks]);

  const filteredTasks = useMemo(() => {
    if (tagFilter.length === 0) return tasks;
    return tasks.filter((t) => {
      const tags = parseTags(t.tags);
      return tagFilter.some((f) => tags.includes(f));
    });
  }, [tasks, tagFilter]);

  const filteredIds = useMemo(() => new Set(filteredTasks.map((t) => t.id)), [filteredTasks]);

  const runningTasks = filteredTasks.filter((t) => t.status === 'in_progress' || t.is_running);
  const waves = (graphData.waves || []).map((w) => {
    return (w.taskIds || []).map((id) => filteredTasks.find((t) => t.id === id)).filter(Boolean);
  });

  // Filter graph edges to only show filtered tasks
  const filteredEdges = useMemo(() => {
    if (tagFilter.length === 0) return graphData.edges || [];
    return (graphData.edges || []).filter((e) => filteredIds.has(e.from) && filteredIds.has(e.to));
  }, [graphData.edges, filteredIds, tagFilter]);

  const filteredGraphTasks = useMemo(() => {
    if (tagFilter.length === 0) return graphData.tasks || [];
    return (graphData.tasks || []).filter((t) => filteredIds.has(t.id));
  }, [graphData.tasks, filteredIds, tagFilter]);

  const handleStop = useCallback((task) => {
    api.stopTask(task.id).catch((e) => console.error('Failed to stop task:', e));
  }, []);

  const handleAddDependency = useCallback(
    (taskId, dependsOnId) => {
      if (!IS_TAURI) return;
      api
        .addDependency(taskId, dependsOnId)
        .then(() => loadGraph())
        .catch((e) => console.error('Failed to add dependency:', e));
    },
    [loadGraph],
  );

  const handlePositionsChange = useCallback(
    (positions) => {
      setSavedPositions(positions);
      savePositions(projectId, positions);
    },
    [projectId],
  );

  const handleStartTask = useCallback(
    (task) => {
      if (!onStatusChange) return;
      onStatusChange(task.id, 'in_progress');
    },
    [onStatusChange],
  );

  const createResourcePr = async (resource) => {
    setGitAction(`pr-${resource.id}`);
    try {
      const result = await api.createGitResourcePr(resource.id);
      setGitResources((items) => items.map((item) => item.id === resource.id ? { ...item, status: 'pr_open', pr_url: result.url } : item));
    } catch (error) { console.error('Failed to create pull request:', error); }
    finally { setGitAction(null); }
  };

  const rebaseResource = async (resource) => {
    if (!window.confirm(`Rebase ${resource.branch_name} onto ${resource.base_branch} and fast-forward ${resource.base_branch}?`)) return;
    setGitAction(`rebase-${resource.id}`);
    try {
      await api.rebaseGitResourceIntoMain(resource.id);
      setGitResources((items) => items.map((item) => item.id === resource.id ? { ...item, status: 'rebased' } : item));
    } catch (error) { console.error('Failed to rebase branch:', error); loadGitResources(); }
    finally { setGitAction(null); }
  };

  if (loading) {
    return (
      <div className="h-full flex items-center justify-center">
        <Loader2 size={24} className="animate-spin text-surface-500" />
      </div>
    );
  }

  return (
    <div className="h-full flex flex-col gap-3 p-4 overflow-auto">
      {/* Pipeline Stats + Tag Filter + View Toggle */}
      <div className="flex items-center gap-3 flex-wrap">
        <div className="flex-1 min-w-0">
          <PipelineStats tasks={filteredTasks} waves={waves} projectId={projectId} />
        </div>
        {/* Tag filter dropdown */}
        {activeTags.length > 0 && (
          <div className="relative" ref={tagDropdownRef}>
            <button
              onClick={() => setTagDropdownOpen(!tagDropdownOpen)}
              className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                tagFilter.length > 0
                  ? 'bg-claude/15 text-claude'
                  : 'text-surface-500 hover:text-surface-300 hover:bg-surface-800/50'
              }`}
            >
              <Tag size={12} />
              {t('task.tags')}
              {tagFilter.length > 0 && (
                <span className="text-[10px] bg-claude/20 px-1.5 py-px rounded-full">{tagFilter.length}</span>
              )}
              <ChevronDown size={10} />
            </button>
            {tagDropdownOpen && (
              <div className="absolute top-full right-0 mt-1 bg-surface-800 border border-surface-700 rounded-lg py-1 shadow-xl z-20 min-w-[280px] max-h-[320px] overflow-y-auto">
                {tagFilter.length > 0 && (
                  <button
                    onClick={() => {
                      setTagFilter([]);
                      setTagDropdownOpen(false);
                    }}
                    className="w-full flex items-center gap-2 px-3 py-1.5 text-xs text-surface-500 hover:bg-surface-700 border-b border-surface-700/50"
                  >
                    <X size={10} /> {t('common.clearAll')}
                  </button>
                )}
                {activeTags.map((tag) => {
                  const isActive = tagFilter.includes(tag);
                  const color = getTagColor(tag);
                  return (
                    <button
                      key={tag}
                      onClick={() =>
                        setTagFilter((prev) => (isActive ? prev.filter((t) => t !== tag) : [...prev, tag]))
                      }
                      className={`w-full flex items-center gap-2 px-3 py-1.5 text-xs transition-colors ${
                        isActive ? 'bg-surface-700/50 text-surface-200' : 'text-surface-400 hover:bg-surface-700/30'
                      }`}
                    >
                      <div
                        className={`w-3 h-3 rounded border flex items-center justify-center ${
                          isActive ? 'bg-claude border-claude' : 'border-surface-600'
                        }`}
                      >
                        {isActive && <span className="text-[8px] text-white font-bold">✓</span>}
                      </div>
                      <span className={`text-[10px] px-1.5 py-0.5 rounded ${color}`}>{tag}</span>
                      <span className="ml-auto text-[10px] text-surface-600">{tagCounts[tag]}</span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        )}
        <div className="flex items-center bg-surface-800/50 rounded-lg border border-surface-700/30 p-0.5">
          <button
            onClick={() => setViewType('graph')}
            className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition-colors ${
              viewType === 'graph' ? 'bg-claude/15 text-claude' : 'text-surface-500 hover:text-surface-300'
            }`}
          >
            <GitBranch size={12} />
            {t('orchestration.graph')}
          </button>
          <button
            onClick={() => setViewType('timeline')}
            className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition-colors ${
              viewType === 'timeline' ? 'bg-claude/15 text-claude' : 'text-surface-500 hover:text-surface-300'
            }`}
          >
            <CalendarRange size={12} />
            {t('orchestration.timeline')}
          </button>
          <button
            onClick={() => setViewType('live')}
            className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition-colors ${
              viewType === 'live' ? 'bg-emerald-500/15 text-emerald-400' : 'text-surface-500 hover:text-surface-300'
            }`}
          >
            <Radio size={12} />
            {t('orchestration.live')}
          </button>
          <button
            onClick={() => setViewType('battle')}
            className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition-colors ${
              viewType === 'battle' ? 'bg-amber-500/15 text-amber-400' : 'text-surface-500 hover:text-surface-300'
            }`}
          >
            <Swords size={12} />
            Battle
          </button>
          <button
            onClick={() => setViewType('branches')}
            className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition-colors ${
              viewType === 'branches' ? 'bg-blue-500/15 text-blue-400' : 'text-surface-500 hover:text-surface-300'
            }`}
          >
            <GitFork size={12} />
            Branches
          </button>
        </div>
      </div>

      <div className="flex-1 flex gap-3 min-h-0">
        {viewType === 'branches' ? (
          <div className="flex-1 min-w-0 rounded-xl border border-surface-800 bg-surface-900/40 overflow-auto">
            <div className="grid grid-cols-[minmax(180px,2fr)_90px_minmax(140px,2fr)_100px_140px_170px] gap-3 px-4 py-2 text-[10px] uppercase tracking-wider text-surface-600 border-b border-surface-800">
              <span>Branch</span><span>Kind</span><span>Worktree</span><span>Status</span><span>Updated</span><span>Actions</span>
            </div>
            {gitResources.length === 0 ? (
              <div className="py-12 text-center text-xs text-surface-600">Branches and worktrees created by tasks will appear here.</div>
            ) : gitResources.map((resource) => (
              <div key={resource.id} className="grid grid-cols-[minmax(180px,2fr)_90px_minmax(140px,2fr)_100px_140px_170px] gap-3 px-4 py-3 text-xs border-b border-surface-800/60 items-center">
                <code className="text-blue-300 truncate" title={resource.branch_name}>{resource.branch_name}</code>
                <span className="text-surface-400 capitalize">{resource.kind}</span>
                <code className="text-[10px] text-surface-500 truncate" title={resource.worktree_path || ''}>{resource.worktree_path || '—'}</code>
                <span className={`w-fit rounded-full px-2 py-0.5 text-[10px] ${resource.status === 'failed' ? 'bg-red-500/15 text-red-400' : resource.status === 'rebased' || resource.status === 'pr_open' ? 'bg-emerald-500/15 text-emerald-400' : 'bg-surface-800 text-surface-400'}`}>{resource.status}</span>
                <span className="text-[10px] text-surface-600">{resource.updated_at || resource.created_at || '—'}</span>
                <div className="flex gap-1.5">
                  <button disabled={!!gitAction || !!resource.pr_url} onClick={() => createResourcePr(resource)} title="Push and create a pull request" className="p-1.5 rounded bg-purple-500/15 text-purple-300 disabled:opacity-35"><GitPullRequest size={12} /></button>
                  <button disabled={!!gitAction || resource.status === 'rebased'} onClick={() => rebaseResource(resource)} title={`Rebase and fast-forward ${resource.base_branch}`} className="p-1.5 rounded bg-emerald-500/15 text-emerald-300 disabled:opacity-35"><GitMerge size={12} /></button>
                  {resource.pr_url && <a href={resource.pr_url} target="_blank" rel="noreferrer" className="text-[10px] text-purple-300 self-center">Open PR</a>}
                </div>
              </div>
            ))}
          </div>
        ) : viewType === 'battle' ? (
          <BattleView tasks={filteredTasks} projectId={projectId} />
        ) : viewType === 'live' ? (
          /* Live Observability Panel — full width */
          <div className="flex-1 min-w-0">
            <ObservabilityPanel projectId={projectId} />
          </div>
        ) : (
          <>
            {/* DAG Graph or Timeline */}
            <div className="flex-1 min-w-0">
              {viewType === 'graph' ? (
                <DependencyGraph
                  tasks={filteredGraphTasks}
                  edges={filteredEdges}
                  waves={waves}
                  onTaskClick={onViewDetail}
                  onAddDependency={handleAddDependency}
                  onStartTask={handleStartTask}
                  savedPositions={savedPositions}
                  onPositionsChange={handlePositionsChange}
                />
              ) : (
                <TimelineView tasks={filteredTasks} waves={waves} edges={filteredEdges} onTaskClick={onViewDetail} />
              )}
            </div>

            {/* Live Agent Cards */}
            {runningTasks.length > 0 && (
              <div className="w-72 flex-shrink-0 space-y-2 overflow-y-auto">
                <div className="text-[11px] font-medium text-surface-400 uppercase tracking-wider px-1">
                  {t('orchestration.liveAgents')} ({runningTasks.length})
                </div>
                {runningTasks.map((task) => (
                  <AgentCard key={task.id} task={task} onStop={handleStop} onViewLogs={onViewLogs} />
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
