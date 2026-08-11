import { useState, useMemo, useRef, useEffect, useCallback, Suspense } from 'react';
import {
  LayoutGrid,
  List,
  X,
  GitBranch,
  Workflow,
  TrendingUp,
  Tag,
  ChevronDown,
  Link2,
  ArrowRight,
  Github,
  Map,
  Terminal,
  FileText,
  Inbox,
  Activity,
  Waypoints,
} from 'lucide-react';
import Column from './Column';
import ListView from './ListView';
import { lazyWithRetry } from '../../lib/lazyWithRetry';
const PipelineView = lazyWithRetry(() => import('./PipelineView'), 'pipeline');
const OrchestrationView = lazyWithRetry(() => import('./OrchestrationView'), 'orchestration');
const AnalyticsView = lazyWithRetry(() => import('./AnalyticsView'), 'analytics');
import {
  COLUMNS,
  TASK_STATUSES,
  MODELS,
  MODEL_COLORS,
  MODEL_DOT_COLORS,
  MODEL_BG_ACTIVE,
  getTagColor,
} from '../../lib/constants';
import { notifyError } from '../../lib/api';
import { IS_TAURI, tauriListen } from '../../lib/tauriEvents';
import GitHubIssuesPanel from './GitHubIssuesPanel';
import ErrorBoundary from '../../components/ErrorBoundary';
const RoadmapView = lazyWithRetry(() => import('../roadmap/RoadmapView'), 'roadmap');
const ArtifactsView = lazyWithRetry(() => import('../artifacts/ArtifactsView'), 'artifacts');
const ProjectTerminal = lazyWithRetry(() => import('../terminal/ProjectTerminal'), 'terminal');
// Both are project-independent — they read every agent and every open question,
// whatever project it came from. They live in this strip because with a single
// project the board is where you already are, not because they are scoped to it.
const HomeView = lazyWithRetry(() => import('../home/HomeView'), 'home');
const AgentsView = lazyWithRetry(() => import('../agents/AgentsView'), 'agents');
const FlowsView = lazyWithRetry(() => import('../flows/FlowsView'), 'flows');
import { useTranslation } from '../../i18n/I18nProvider';
import { parseTags } from './TagBadge';
import { api } from '../../lib/api';

const VIEWS = [
  // Home leads: it is the only tab that can be urgent, and a count rides it.
  { id: 'home', labelKey: 'home.tab', icon: Inbox },
  { id: 'board', labelKey: 'board.board', icon: LayoutGrid },
  { id: 'list', labelKey: 'board.list', icon: List },
  { id: 'pipeline', labelKey: 'board.pipeline', icon: GitBranch },
  { id: 'orchestration', labelKey: 'board.orchestration', icon: Workflow },
  { id: 'flows', labelKey: 'board.flows', icon: Waypoints },
  { id: 'analytics', labelKey: 'board.analytics', icon: TrendingUp },
  { id: 'roadmap', labelKey: 'board.roadmap', icon: Map },
  { id: 'artifacts', labelKey: 'board.artifacts', icon: FileText },
  { id: 'agents', labelKey: 'agents.tab', icon: Activity },
  { id: 'terminal', labelKey: 'board.terminal', icon: Terminal },
];

const MODEL_DOT = MODEL_DOT_COLORS;

export default function Board({
  tasks,
  projectId,
  project,
  onStatusChange,
  onViewLogs,
  onEditTask,
  onDeleteTask,
  onBulkDelete,
  onReviewTask,
  onViewDetail,
  onReorderTasks,
  onRunStopped,
}) {
  const { t } = useTranslation();
  const [draggedTask, setDraggedTask] = useState(null);
  const [mobileTab, setMobileTab] = useState('backlog');
  const [viewMode, setViewMode] = useState('board');
  const [inboxCount, setInboxCount] = useState(0);
  const [modelFilter, setModelFilter] = useState(null);
  const [tagFilter, setTagFilter] = useState([]);
  const [tagDropdownOpen, setTagDropdownOpen] = useState(false);
  const tagDropdownRef = useRef(null);
  const [showGithubPanel, setShowGithubPanel] = useState(false);
  const [depDialog, setDepDialog] = useState(null); // { from: task, to: task }

  const handleReorder = useCallback(
    (taskIds) => {
      if (onReorderTasks) onReorderTasks(taskIds);
    },
    [onReorderTasks],
  );

  const handleDepDrop = useCallback((fromTask, toTask) => {
    if (fromTask.id === toTask.id) return;
    setDepDialog({ from: fromTask, to: toTask });
  }, []);

  const confirmDep = useCallback(
    async (direction) => {
      if (!depDialog) return;
      const { from, to } = depDialog;
      try {
        if (direction === 'depends') {
          // "from" depends on "to" (to must complete first)
          await api.addDependency(from.id, to.id);
        } else {
          // "to" depends on "from" (from must complete first)
          await api.addDependency(to.id, from.id);
        }
      } catch (e) {
        notifyError(e.message || 'Failed to create dependency');
      }
      setDepDialog(null);
    },
    [depDialog],
  );

  useEffect(() => {
    if (!tagDropdownOpen) return;
    const close = (e) => {
      if (tagDropdownRef.current && !tagDropdownRef.current.contains(e.target)) setTagDropdownOpen(false);
    };
    window.addEventListener('mousedown', close);
    return () => window.removeEventListener('mousedown', close);
  }, [tagDropdownOpen]);

  // The Home count is kept here rather than inside HomeView: the whole point is
  // that it is visible from whichever view you are on, and HomeView is lazy and
  // unmounted until you open it.
  useEffect(() => {
    if (!IS_TAURI) return undefined;
    // Started inside a promise so a synchronous throw — an api surface without the
    // command, which is what an older build or a partial mock looks like — becomes
    // a rejection this catch swallows. A count on a tab must never be able to take
    // the board down with it.
    const refresh = () =>
      Promise.resolve()
        .then(() => api.inboxCount())
        .then((n) => setInboxCount(n || 0))
        .catch(() => {});
    refresh();
    const offInbox = tauriListen('inbox:changed', refresh);
    const offBlocker = tauriListen('blocker:raised', refresh);
    return () => {
      offInbox?.();
      offBlocker?.();
    };
  }, []);

  // Models actually present in current tasks
  const { activeModels, modelCounts } = useMemo(() => {
    const counts = {};
    tasks.forEach((t) => {
      const m = t.model_used || t.model || 'sonnet';
      counts[m] = (counts[m] || 0) + 1;
    });
    const catalogOrder = Object.fromEntries(MODELS.map((model, index) => [model, index]));
    const active = Object.keys(counts).sort(
      (a, b) => (catalogOrder[a] ?? Number.MAX_SAFE_INTEGER) - (catalogOrder[b] ?? Number.MAX_SAFE_INTEGER),
    );
    return { activeModels: active, modelCounts: counts };
  }, [tasks]);

  // Collect all tags across tasks
  const { activeTags, tagCounts } = useMemo(() => {
    const counts = {};
    tasks.forEach((t) => {
      const tags = parseTags(t.tags);
      tags.forEach((tag) => {
        counts[tag] = (counts[tag] || 0) + 1;
      });
    });
    const sorted = Object.keys(counts).sort((a, b) => counts[b] - counts[a]);
    return { activeTags: sorted, tagCounts: counts };
  }, [tasks]);

  const filteredTasks = useMemo(() => {
    let result = tasks;
    if (modelFilter) result = result.filter((t) => (t.model_used || t.model || 'sonnet') === modelFilter);
    if (tagFilter.length > 0)
      result = result.filter((t) => {
        const tags = parseTags(t.tags);
        return tagFilter.some((f) => tags.includes(f));
      });
    return result;
  }, [tasks, modelFilter, tagFilter]);

  const groupedTasks = useMemo(() => {
    const grouped = Object.fromEntries(TASK_STATUSES.map((s) => [s, []]));
    for (const t of filteredTasks) {
      const s = t.status || 'backlog';
      if (grouped[s]) grouped[s].push(t);
    }
    return grouped;
  }, [filteredTasks]);
  const columnTasks = (colId) => groupedTasks[colId] || [];

  // Approval is the only conditional column, because it is the only one a project
  // opts into. Blocked applies to every project — any agent can stop and ask — so
  // it is always shown, the way Failed is: a lane that appears only once it has
  // something in it is a lane nobody knows exists until it surprises them.
  const visibleColumns = useMemo(
    () => COLUMNS.filter((col) => col.id !== 'awaiting_approval' || !!project?.require_approval),
    [project?.require_approval],
  );

  return (
    <div className="h-full flex">
      <div className="flex-1 flex flex-col min-w-0">
        {/* View toggle + model filter bar */}
        <div className="flex items-center gap-1 px-4 pt-3 pb-1 flex-wrap" data-tour="view-tabs">
          {VIEWS.map((v) => {
            const Icon = v.icon;
            const badge = v.id === 'home' && inboxCount > 0 ? inboxCount : null;
            return (
              <button
                key={v.id}
                onClick={() => setViewMode(v.id)}
                className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                  viewMode === v.id
                    ? 'bg-claude/15 text-claude'
                    : 'text-surface-500 hover:text-surface-300 hover:bg-surface-800/50'
                }`}
              >
                <Icon size={13} />
                <span className="hidden sm:inline">{t(v.labelKey)}</span>
                {/* Outside the sm:hidden label, so the count survives the narrow
                    layout where every tab is icon-only. */}
                {badge !== null && (
                  <span className="px-1.5 py-px rounded-full bg-red-500 text-white text-[9px] font-semibold leading-none">
                    {badge}
                  </span>
                )}
              </button>
            );
          })}

          {/* Separator */}
          {activeModels.length > 1 && <div className="w-px h-5 bg-surface-700/50 mx-1.5" />}

          {/* Model filter chips */}
          {activeModels.length > 1 &&
            activeModels.map((m) => {
              const isActive = modelFilter === m;
              const count = modelCounts[m] || 0;
              return (
                <button
                  key={m}
                  onClick={() => setModelFilter(isActive ? null : m)}
                  className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-xs font-medium transition-all duration-150 ${
                    isActive
                      ? `${MODEL_BG_ACTIVE[m] || 'bg-surface-700/50'} ring-1 ${MODEL_COLORS[m] || 'text-surface-300'}`
                      : 'text-surface-500 hover:text-surface-300 hover:bg-surface-800/50'
                  }`}
                >
                  <div
                    className="w-2 h-2 rounded-full flex-shrink-0"
                    style={{ backgroundColor: MODEL_DOT[m] || '#94a3b8' }}
                  />
                  <span className="capitalize">{m}</span>
                  <span
                    className={`text-[10px] px-1 py-px rounded-full ${isActive ? 'bg-white/10' : 'bg-surface-800'}`}
                  >
                    {count}
                  </span>
                </button>
              );
            })}

          {/* Clear model filter */}
          {modelFilter && (
            <button
              onClick={() => setModelFilter(null)}
              className="flex items-center gap-1 px-1.5 py-1.5 rounded-lg text-[10px] text-surface-500 hover:text-surface-300 hover:bg-surface-800/50 transition-colors"
              title={t('board.clearFilter')}
            >
              <X size={12} />
            </button>
          )}

          {/* Tag filter dropdown */}
          {activeTags.length > 0 && (
            <>
              <div className="w-px h-5 bg-surface-700/50 mx-1.5" />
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
                  <div className="absolute top-full left-0 mt-1 bg-surface-800 border border-surface-700 rounded-lg py-1 shadow-xl z-20 min-w-[280px] max-h-[320px] overflow-y-auto">
                    {tagFilter.length > 0 && (
                      <button
                        onClick={() => {
                          setTagFilter([]);
                          setTagDropdownOpen(false);
                        }}
                        className="w-full flex items-center gap-2 px-3 py-1.5 text-xs text-surface-500 hover:bg-surface-700 border-b border-surface-700/50 transition-colors"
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
            </>
          )}

          {/* GitHub Issues panel toggle (Tauri only — no HTTP routes for GitHub) */}
          {IS_TAURI && !!project?.github_sync_enabled && (
            <>
              <div className="w-px h-5 bg-surface-700/50 mx-1.5" />
              <button
                onClick={() => setShowGithubPanel((p) => !p)}
                className={`flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                  showGithubPanel
                    ? 'text-claude bg-claude/10'
                    : 'text-surface-500 hover:text-surface-300 hover:bg-surface-800/50'
                }`}
                title="GitHub Issues"
              >
                <Github size={13} />
                <span className="hidden sm:inline">Issues</span>
              </button>
            </>
          )}
        </div>

        {/* Board view */}
        {viewMode === 'board' && (
          <>
            {/* Mobile tab bar */}
            <div className="flex md:hidden border-b border-surface-800 bg-surface-900/80 overflow-x-auto">
              {visibleColumns.map((col) => {
                const count = columnTasks(col.id).length;
                return (
                  <button
                    key={col.id}
                    onClick={() => setMobileTab(col.id)}
                    className={`flex items-center gap-1.5 px-4 py-2.5 text-xs font-medium whitespace-nowrap border-b-2 transition-colors ${
                      mobileTab === col.id ? `${col.color} border-current` : 'text-surface-500 border-transparent'
                    }`}
                  >
                    <div className={`w-1.5 h-1.5 rounded-full ${col.bg}`} />
                    {t('status.' + col.id)}
                    {count > 0 && (
                      <span className="text-[10px] bg-surface-800 px-1.5 py-0.5 rounded-full">{count}</span>
                    )}
                  </button>
                );
              })}
            </div>

            {/* Mobile: single column */}
            <div className="flex-1 overflow-y-auto md:hidden p-3">
              <Column
                column={visibleColumns.find((c) => c.id === mobileTab) || visibleColumns[0]}
                tasks={columnTasks(mobileTab)}
                draggedTask={draggedTask}
                onDragStart={setDraggedTask}
                onDragEnd={() => setDraggedTask(null)}
                onDrop={() => {
                  if (draggedTask && draggedTask.status !== mobileTab) onStatusChange(draggedTask.id, mobileTab);
                  setDraggedTask(null);
                }}
                onViewLogs={onViewLogs}
                onEditTask={onEditTask}
                onDeleteTask={onDeleteTask}
                onStatusChange={onStatusChange}
                onReviewTask={onReviewTask}
                onViewDetail={onViewDetail}
                onReorder={handleReorder}
                onDepDrop={handleDepDrop}
                onRunStopped={onRunStopped}
                isMobile
              />
            </div>

            {/* Desktop: all columns side by side */}
            <div className="hidden md:flex flex-1 gap-4 p-4 overflow-x-auto">
              {visibleColumns.map((col) => (
                <Column
                  key={col.id}
                  column={col}
                  tasks={columnTasks(col.id)}
                  draggedTask={draggedTask}
                  onDragStart={setDraggedTask}
                  onDragEnd={() => setDraggedTask(null)}
                  onDrop={() => {
                    if (draggedTask && draggedTask.status !== col.id) onStatusChange(draggedTask.id, col.id);
                    setDraggedTask(null);
                  }}
                  onViewLogs={onViewLogs}
                  onEditTask={onEditTask}
                  onDeleteTask={onDeleteTask}
                  onStatusChange={onStatusChange}
                  onReviewTask={onReviewTask}
                  onViewDetail={onViewDetail}
                  onReorder={handleReorder}
                  onDepDrop={handleDepDrop}
                  onRunStopped={onRunStopped}
                />
              ))}
            </div>
          </>
        )}

        {/* List view */}
        {viewMode === 'list' && (
          <ErrorBoundary>
            <div className="flex-1 overflow-hidden">
              <ListView
                tasks={filteredTasks}
                onStatusChange={onStatusChange}
                onViewLogs={onViewLogs}
                onEditTask={onEditTask}
                onDeleteTask={onDeleteTask}
                onBulkDelete={onBulkDelete}
                onReviewTask={onReviewTask}
                onViewDetail={onViewDetail}
              />
            </div>
          </ErrorBoundary>
        )}

        {viewMode === 'pipeline' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 overflow-hidden">
                <PipelineView
                  tasks={filteredTasks}
                  onStatusChange={onStatusChange}
                  onViewLogs={onViewLogs}
                  onViewDetail={onViewDetail}
                />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'orchestration' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 overflow-hidden">
                <OrchestrationView
                  tasks={tasks}
                  projectId={projectId}
                  onViewLogs={onViewLogs}
                  onStatusChange={onStatusChange}
                  onViewDetail={onViewDetail}
                />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'flows' && (
          <ErrorBoundary>
            <Suspense fallback={<div className="flex flex-1 items-center justify-center text-sm text-surface-500">Loading flows...</div>}>
              <div className="min-h-0 flex-1 overflow-hidden px-4 pb-4">
                <FlowsView projectId={projectId} tasks={tasks} onViewDetail={onViewDetail} />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'analytics' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 overflow-hidden">
                <AnalyticsView tasks={filteredTasks} projectId={projectId} />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'roadmap' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 overflow-auto">
                <RoadmapView
                  projectId={projectId}
                  project={project}
                  tasks={filteredTasks}
                  onViewDetail={onViewDetail}
                  onStatusChange={onStatusChange}
                />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'artifacts' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 min-h-0 overflow-hidden">
                {/* Unfiltered `tasks`: attribution chips must resolve even under an active model/tag filter. */}
                <ArtifactsView projectId={projectId} project={project} tasks={tasks} onViewDetail={onViewDetail} />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'terminal' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 min-h-0 overflow-hidden">
                <ProjectTerminal tasks={filteredTasks} />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'home' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              {/* px-4 pb-4 because these two own their layout rather than sitting in
                  the board's column grid, which supplies its own padding. */}
              <div className="flex-1 min-h-0 overflow-hidden px-4 pb-4">
                <HomeView onOpenAgents={() => setViewMode('agents')} />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}

        {viewMode === 'agents' && (
          <ErrorBoundary>
            <Suspense
              fallback={
                <div className="flex-1 flex items-center justify-center text-surface-500 text-sm">Loading...</div>
              }
            >
              <div className="flex-1 min-h-0 overflow-hidden px-4 pb-4">
                <AgentsView />
              </div>
            </Suspense>
          </ErrorBoundary>
        )}
        {/* Dependency creation dialog */}
        {depDialog && (
          <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm"
            onClick={() => setDepDialog(null)}
          >
            <div
              className="bg-surface-800 border border-surface-700 rounded-xl p-5 w-[380px] shadow-2xl"
              onClick={(e) => e.stopPropagation()}
            >
              <div className="flex items-center gap-2 mb-4">
                <Link2 size={16} className="text-blue-400" />
                <h3 className="text-sm font-medium text-surface-100">{t('board.createDependency')}</h3>
              </div>
              <p className="text-xs text-surface-400 mb-4">{t('board.depDialogDesc')}</p>

              <div className="space-y-2">
                <button
                  onClick={() => confirmDep('depends')}
                  className="w-full flex items-center gap-3 p-3 rounded-lg bg-surface-700/50 hover:bg-surface-700 border border-surface-600/50 transition-colors text-left"
                >
                  <div className="flex-1 min-w-0">
                    <div className="text-xs font-medium text-surface-200 truncate">{depDialog.from.title}</div>
                    <div className="text-[10px] text-surface-500">{depDialog.from.task_key}</div>
                  </div>
                  <div className="flex flex-col items-center flex-shrink-0">
                    <ArrowRight size={14} className="text-blue-400" />
                    <span className="text-[9px] text-blue-400 mt-0.5">{t('board.dependsOn')}</span>
                  </div>
                  <div className="flex-1 min-w-0 text-right">
                    <div className="text-xs font-medium text-surface-200 truncate">{depDialog.to.title}</div>
                    <div className="text-[10px] text-surface-500">{depDialog.to.task_key}</div>
                  </div>
                </button>

                <button
                  onClick={() => confirmDep('blocks')}
                  className="w-full flex items-center gap-3 p-3 rounded-lg bg-surface-700/50 hover:bg-surface-700 border border-surface-600/50 transition-colors text-left"
                >
                  <div className="flex-1 min-w-0">
                    <div className="text-xs font-medium text-surface-200 truncate">{depDialog.to.title}</div>
                    <div className="text-[10px] text-surface-500">{depDialog.to.task_key}</div>
                  </div>
                  <div className="flex flex-col items-center flex-shrink-0">
                    <ArrowRight size={14} className="text-blue-400" />
                    <span className="text-[9px] text-blue-400 mt-0.5">{t('board.dependsOn')}</span>
                  </div>
                  <div className="flex-1 min-w-0 text-right">
                    <div className="text-xs font-medium text-surface-200 truncate">{depDialog.from.title}</div>
                    <div className="text-[10px] text-surface-500">{depDialog.from.task_key}</div>
                  </div>
                </button>
              </div>

              <button
                onClick={() => setDepDialog(null)}
                className="w-full mt-3 py-2 text-xs text-surface-500 hover:text-surface-300 transition-colors"
              >
                {t('common.cancel')}
              </button>
            </div>
          </div>
        )}
      </div>
      {/* GitHub Issues side panel */}
      {IS_TAURI && showGithubPanel && (
        <div className="w-[340px] flex-shrink-0 border-l border-surface-800">
          <GitHubIssuesPanel projectId={projectId} onClose={() => setShowGithubPanel(false)} />
        </div>
      )}
    </div>
  );
}
