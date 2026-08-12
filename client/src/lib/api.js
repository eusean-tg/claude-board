// Detect Tauri environment
const IS_TAURI = typeof window !== 'undefined' && window.__TAURI_INTERNALS__;

let invoke;
if (IS_TAURI) {
  invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
}

// MCP HTTP port (used by Tauri backend for Claude runner)
const MCP_PORT = parseInt(import.meta.env.VITE_MCP_PORT || '4000', 10);

// ─── HTTP fallback (web mode / dev) ───
const BASE = import.meta.env.DEV ? `http://localhost:${MCP_PORT}` : '';

const errorListeners = new Set();
export function onApiError(fn) {
  errorListeners.add(fn);
  return () => errorListeners.delete(fn);
}
export function notifyError(msg) {
  errorListeners.forEach((fn) => fn(msg));
}

async function request(path, options = {}) {
  let res;
  try {
    res = await fetch(`${BASE}${path}`, {
      headers: { 'Content-Type': 'application/json' },
      ...options,
    });
  } catch (e) {
    notifyError('Network error — server unreachable');
    throw e;
  }
  if (!res.ok) {
    const err = await res.json().catch(() => ({ error: res.statusText }));
    const msg = err.error || `Request failed (${res.status})`;
    if (res.status >= 400) notifyError(msg);
    throw new Error(msg);
  }
  return res.json();
}

async function tauriCall(cmd, args = {}) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    const msg = typeof e === 'string' ? e : e?.message || 'Unknown error';
    notifyError(msg);
    throw new Error(msg);
  }
}

// ─── Unified dispatch: define each method once ───
function call(cmd, method, path, tauriArgs = {}, httpBody) {
  if (IS_TAURI) return tauriCall(cmd, tauriArgs);
  const opts = { method };
  if (httpBody !== undefined) opts.body = JSON.stringify(httpBody);
  return request(path, opts);
}

export const api = {
  // ─── Projects ───
  getProjects: () => call('get_projects', 'GET', '/api/projects'),
  getProjectsSummary: () => call('get_projects_summary', 'GET', '/api/projects/summary'),
  getProject: (id) => call('get_project', 'GET', `/api/projects/${id}`, { id }),
  createProject: (data) => call('create_project', 'POST', '/api/projects', data, data),
  updateProject: (id, data) => call('update_project', 'PUT', `/api/projects/${id}`, { id, ...data }, data),
  deleteProject: (id) => call('delete_project', 'DELETE', `/api/projects/${id}`, { id }),
  getWorkspaceRoots: (projectId) => call('get_workspace_roots', 'GET', `/api/projects/${projectId}/roots`, { projectId }),
  setWorkspaceRoots: (projectId, roots) => call('set_workspace_roots', 'PUT', `/api/projects/${projectId}/roots`, { projectId, roots }, { roots }),
  getProjectMemory: (projectId, limit = 50) => call('get_project_memory', 'GET', `/api/projects/${projectId}/memory?limit=${limit}`, { projectId, limit }),
  getGitResources: (projectId) => call('get_git_resources', 'GET', `/api/projects/${projectId}/git-resources`, { projectId }),
  createTaskPr: (taskId) => call('create_task_pr', 'POST', `/api/tasks/${taskId}/pull-request`, { taskId }),
  rebaseTaskIntoMain: (taskId) => call('rebase_task_into_main', 'POST', `/api/tasks/${taskId}/rebase-main`, { taskId }),
  createGitResourcePr: (resourceId) => call('create_git_resource_pr', 'POST', `/api/git-resources/${resourceId}/pull-request`, { resourceId }),
  rebaseGitResourceIntoMain: (resourceId) => call('rebase_git_resource_into_main', 'POST', `/api/git-resources/${resourceId}/rebase-main`, { resourceId }),

  // ─── Tasks ───
  getTasks: (projectId) => call('get_tasks', 'GET', `/api/projects/${projectId}/tasks`, { projectId }),
  getTask: (id) => call('get_task', 'GET', `/api/tasks/${id}`, { id }),
  getTaskReferenceRoots: (taskId) => call('get_task_reference_roots', 'GET', `/api/tasks/${taskId}/roots`, { taskId }),
  getTaskTargetRoots: (taskId) => call('get_task_target_roots', 'GET', `/api/tasks/${taskId}/target-roots`, { taskId }),
  createTask: (projectId, data) =>
    call('create_task', 'POST', `/api/projects/${projectId}/tasks`, { projectId, ...data }, data),
  updateTask: (id, data) => call('update_task', 'PUT', `/api/tasks/${id}`, { id, ...data }, data),
  updateStatus: (id, status) =>
    call('change_task_status', 'PATCH', `/api/tasks/${id}/status`, { id, status, mcpPort: MCP_PORT }, { status }),
  deleteTask: (id) => call('delete_task', 'DELETE', `/api/tasks/${id}`, { id }),
  getTaskLogs: (id, limit = 500) => call('get_task_logs', 'GET', `/api/tasks/${id}/logs?limit=${limit}`, { id, limit }),
  stopTask: (id) => call('stop_task', 'POST', `/api/tasks/${id}/stop`, { id }),
  restartTask: (id) => call('restart_task', 'POST', `/api/tasks/${id}/restart`, { id, mcpPort: MCP_PORT }),
  requestChanges: (id, feedback) =>
    call(
      'request_changes',
      'POST',
      `/api/tasks/${id}/request-changes`,
      { id, feedback, mcpPort: MCP_PORT },
      { feedback },
    ),
  getRevisions: (id) => call('get_revisions', 'GET', `/api/tasks/${id}/revisions`, { id }),
  getTaskDetail: (id) => call('get_task_detail', 'GET', `/api/tasks/${id}/detail`, { id }),

  // ─── Planning ───
  startPlanning: (projectId, data) =>
    call('start_planning', 'POST', `/api/projects/${projectId}/plan`, { projectId, ...data }, data),
  cancelPlanning: (projectId) =>
    call('cancel_planning', 'POST', `/api/projects/${projectId}/plan/cancel`, { projectId }),
  getPlanningStatus: (projectId) =>
    call('get_planning_status', 'GET', `/api/projects/${projectId}/plan/status`, { projectId }),

  // ─── Stats & Activity ───
  getStats: (projectId) => call('get_project_stats', 'GET', `/api/projects/${projectId}/stats`, { projectId }),
  getActivity: (projectId, limit = 50, offset = 0) =>
    call('get_activity', 'GET', `/api/projects/${projectId}/activity?limit=${limit}&offset=${offset}`, {
      projectId,
      limit,
      offset,
    }),
  getClaudeUsage: () => call('get_claude_usage', 'GET', '/api/stats/claude-usage'),

  // ─── CLAUDE.md ───
  getClaudeMd: (projectId) => call('get_claude_md', 'GET', `/api/projects/${projectId}/claude-md`, { projectId }),
  saveClaudeMd: (projectId, content) =>
    call('save_claude_md', 'PUT', `/api/projects/${projectId}/claude-md`, { projectId, content }, { content }),

  // ─── Snippets ───
  getSnippets: (projectId) => call('get_snippets', 'GET', `/api/projects/${projectId}/snippets`, { projectId }),
  createSnippet: (projectId, data) =>
    call('create_snippet', 'POST', `/api/projects/${projectId}/snippets`, { projectId, ...data }, data),
  updateSnippet: (id, data) => call('update_snippet', 'PUT', `/api/snippets/${id}`, { id, ...data }, data),
  deleteSnippet: (id) => call('delete_snippet', 'DELETE', `/api/snippets/${id}`, { id }),

  // ─── Templates ───
  getTemplates: (projectId) => call('get_templates', 'GET', `/api/projects/${projectId}/templates`, { projectId }),
  createTemplate: (projectId, data) =>
    call('create_template', 'POST', `/api/projects/${projectId}/templates`, { projectId, ...data }, data),
  updateTemplate: (id, data) => call('update_template', 'PUT', `/api/templates/${id}`, { id, ...data }, data),
  deleteTemplate: (id) => call('delete_template', 'DELETE', `/api/templates/${id}`, { id }),

  // ─── Attachments ───
  uploadAttachments: IS_TAURI
    ? async (taskId, files) => {
        const results = [];
        for (const file of files) {
          const arrayBuffer = await file.arrayBuffer();
          const fileData = Array.from(new Uint8Array(arrayBuffer));
          const result = await tauriCall('upload_attachment', {
            taskId,
            fileData,
            fileName: file.name,
            mimeType: file.type || 'application/octet-stream',
          });
          results.push(result);
        }
        return results;
      }
    : async (taskId, files) => {
        const formData = new FormData();
        for (const file of files) formData.append('files', file);
        const res = await fetch(`${BASE}/api/tasks/${taskId}/attachments`, {
          method: 'POST',
          body: formData,
        });
        if (!res.ok) throw new Error('Upload failed');
        return res.json();
      },
  getAttachments: (taskId) => call('get_attachments', 'GET', `/api/tasks/${taskId}/attachments`, { taskId }),
  deleteAttachment: (id) => call('delete_attachment', 'DELETE', `/api/attachments/${id}`, { id }),

  // ─── Roles ───
  getRoles: (projectId) => call('get_roles', 'GET', `/api/projects/${projectId}/roles`, { projectId }),
  getGlobalRoles: () => call('get_global_roles', 'GET', '/api/roles/global'),
  createRole: (projectId, data) =>
    call('create_role', 'POST', `/api/projects/${projectId}/roles`, { projectId, ...data }, data),
  updateRole: (id, data) => call('update_role', 'PUT', `/api/roles/${id}`, { id, ...data }, data),
  deleteRole: (id) => call('delete_role', 'DELETE', `/api/roles/${id}`, { id }),

  // Browser development can render the Flow-agent library without access to
  // Claude Manager's desktop filesystem. The Tauri block below overrides these.
  listFlowAgents: (projectId) =>
    IS_TAURI ? tauriCall('list_flow_agents', { projectId: Number(projectId) }) : Promise.resolve([]),
  listCustomSkills: () => (IS_TAURI ? tauriCall('list_custom_skills') : Promise.resolve([])),
  listMcpServers: () => (IS_TAURI ? tauriCall('list_mcp_servers') : Promise.resolve([])),
  listAgents: () => (IS_TAURI ? tauriCall('list_agents') : Promise.resolve([])),
  listFlows: (projectId) =>
    IS_TAURI ? tauriCall('list_flows', { projectId: Number(projectId) }) : Promise.resolve([]),
  listFlowRuns: (projectId) =>
    IS_TAURI ? tauriCall('list_flow_runs', { projectId: Number(projectId) }) : Promise.resolve([]),

  // ─── Webhooks ───
  getWebhooks: (projectId) => call('get_webhooks', 'GET', `/api/projects/${projectId}/webhooks`, { projectId }),
  createWebhook: (projectId, data) =>
    call('create_webhook', 'POST', `/api/projects/${projectId}/webhooks`, { projectId, ...data }, data),
  updateWebhook: (id, data) => call('update_webhook', 'PUT', `/api/webhooks/${id}`, { id, ...data }, data),
  deleteWebhook: (id) => call('delete_webhook', 'DELETE', `/api/webhooks/${id}`, { id }),
  testWebhook: (id) => call('test_webhook', 'POST', `/api/webhooks/${id}/test`, { id }),

  // ─── Auth ───
  getAuthStatus: () => call('get_auth_status', 'GET', '/api/auth/status'),
  enableAuth: () => call('enable_auth', 'POST', '/api/auth/enable'),
  disableAuth: () => call('disable_auth', 'POST', '/api/auth/disable'),

  // ─── App Settings ───
  getAppSettings: () => call('get_app_settings', 'GET', '/api/settings'),
  updateAppSettings: (data) => call('update_app_settings', 'PUT', '/api/settings', { data }, data),

  // ─── Git utilities ───
  checkGitRepo: (path) => call('check_git_repo', 'GET', `/api/git/check?path=${encodeURIComponent(path)}`, { path }),
  initGitRepo: (path, initialBranch = 'main') =>
    call('init_git_repo', 'POST', '/api/git/init', { path, initialBranch }, { path, initialBranch }),

  // ─── Models registry ───
  listModels: () => call('list_models', 'GET', '/api/models'),
  addCustomModel: (data) => call('add_custom_model', 'POST', '/api/models', data, data),
  updateCustomModel: (id, data) => call('update_custom_model', 'PUT', `/api/models/${id}`, { id, ...data }, data),
  deleteModel: (modelId) => call('delete_model', 'DELETE', `/api/models/${modelId}`, { modelId }),
  resetModel: (modelId) => call('reset_model', 'POST', `/api/models/${modelId}/reset`, { modelId }),
  refreshModels: () => call('refresh_models', 'POST', '/api/models/refresh'),
  modelsSyncedAt: () => call('models_synced_at', 'GET', '/api/models/synced-at'),

  // ─── Logs (bug reports) ───
  // Tauri-only: the HTTP shim has no filesystem access.
  getLogsDir: () => (IS_TAURI ? tauriCall('get_logs_dir') : Promise.reject(new Error('Tauri-only'))),
  openLogsDir: () => (IS_TAURI ? tauriCall('open_logs_dir') : Promise.reject(new Error('Tauri-only'))),

  // ─── GitHub Issues sync ───
  githubDetectRepo: (workingDir) =>
    call('github_detect_repo', 'POST', '/api/github/detect-repo', { workingDir }, { workingDir }),
  githubCheckStatus: (repo) => call('github_check_status', 'POST', '/api/github/check-status', { repo }, { repo }),
  githubFetchIssues: (projectId) =>
    call('github_fetch_issues', 'POST', `/api/projects/${projectId}/github/issues`, { projectId }, {}),
  githubImportIssues: (projectId, issueNumbers) =>
    call(
      'github_import_issues',
      'POST',
      `/api/projects/${projectId}/github/import`,
      { projectId, issueNumbers },
      { issueNumbers },
    ),
  githubCloseIssue: (projectId, taskId) =>
    call('github_close_issue', 'POST', `/api/projects/${projectId}/github/close`, { projectId, taskId }, { taskId }),

  // ─── Tauri-only: Claude Manager & extended features ───
  ...(IS_TAURI
    ? {
        // External agents (Agents view). Desktop-only because the watches are
        // child processes of this app; there is nothing for a browser to show.
        listExtAgents: () => tauriCall('list_ext_agents'),
        getExtAgent: (id) => tauriCall('get_ext_agent', { id: Number(id) }),
        createExtAgent: (input) => tauriCall('create_ext_agent', { input }),
        updateExtAgent: (id, input) => tauriCall('update_ext_agent', { id: Number(id), input }),
        pauseExtAgent: (id) => tauriCall('pause_ext_agent', { id: Number(id) }),
        resumeExtAgent: (id) => tauriCall('resume_ext_agent', { id: Number(id) }),
        deleteExtAgent: (id) => tauriCall('delete_ext_agent', { id: Number(id) }),
        getExtAgentLogs: (id, limit = 500, beforeId = null) =>
          tauriCall('get_ext_agent_logs', { id: Number(id), limit, beforeId }),
        clearExtAgentLogs: (id) => tauriCall('clear_ext_agent_logs', { id: Number(id) }),

        // Executable personas used by Agent Flows. Distinct from the external
        // process monitors above, which only observe agents running elsewhere.
        listFlowAgents: (projectId) => tauriCall('list_flow_agents', { projectId: Number(projectId) }),
        createFlowAgent: (input) => tauriCall('create_flow_agent', { input }),
        updateFlowAgent: (id, input) => tauriCall('update_flow_agent', { id: Number(id), input }),
        deleteFlowAgent: (id) => tauriCall('delete_flow_agent', { id: Number(id) }),
        promoteRoleToAgent: (roleId, projectId) =>
          tauriCall('promote_role_to_agent', { roleId: Number(roleId), projectId: Number(projectId) }),
        listFlows: (projectId) => tauriCall('list_flows', { projectId: Number(projectId) }),
        getFlow: (id) => tauriCall('get_flow', { id: Number(id) }),
        saveFlow: (id, input) =>
          tauriCall('save_flow', { id: id == null ? null : Number(id), input }),
        deleteFlow: (id) => tauriCall('delete_flow', { id: Number(id) }),
        validateFlow: (projectId, graph) =>
          tauriCall('validate_flow', { projectId: Number(projectId), graph }),
        startFlowRun: (flowId) => tauriCall('start_flow_run', { flowId: Number(flowId) }),
        listFlowRuns: (projectId) =>
          tauriCall('list_flow_runs', { projectId: Number(projectId) }),
        getFlowRun: (id) => tauriCall('get_flow_run', { id: Number(id) }),
        stopFlowRun: (id) => tauriCall('stop_flow_run', { id: Number(id) }),
        startFlowPlanning: (projectId, request, model = 'sonnet') =>
          tauriCall('start_flow_planning', { projectId: Number(projectId), request, model }),
        approveFlowPlan: (projectId, proposal, startNow = false) =>
          tauriCall('approve_flow_plan', { projectId: Number(projectId), proposal, startNow }),

        // Attention inbox (Home).
        listInbox: (includeAnswered = true) => tauriCall('list_inbox', { includeAnswered }),
        inboxCount: () => tauriCall('inbox_count'),
        getAgentRequest: (id) => tauriCall('get_agent_request', { id: Number(id) }),
        createAgentRequest: (agentId, agentName, title, body) =>
          tauriCall('create_agent_request', { agentId, agentName, title, body }),
        replyAgentRequest: (requestId, body) =>
          tauriCall('reply_agent_request', { requestId: Number(requestId), body }),
        closeAgentRequest: (requestId) =>
          tauriCall('close_agent_request', { requestId: Number(requestId) }),
        deleteAgentRequest: (requestId) =>
          tauriCall('delete_agent_request', { requestId: Number(requestId) }),

        getProjectGroups: () => tauriCall('get_project_groups'),
        reorderQueue: (projectId, taskIds) => tauriCall('reorder_queue', { projectId, taskIds }),
        reorderTasks: (taskIds) => tauriCall('reorder_tasks', { taskIds }),
        setTaskDependency: (id, dependsOn) => tauriCall('set_task_dependency', { id, dependsOn }),
        addDependency: (taskId, dependsOnId, conditionType) =>
          tauriCall('add_task_dependency', {
            taskId: Number(taskId),
            dependsOnId: Number(dependsOnId),
            conditionType: conditionType || null,
          }),
        removeDependency: (taskId, dependsOnId) =>
          tauriCall('remove_task_dependency', { taskId: Number(taskId), dependsOnId: Number(dependsOnId) }),
        getTaskDependencies: (taskId) => tauriCall('get_task_dependencies', { taskId: Number(taskId) }),
        getTaskEvents: (taskId, limit = 500) => tauriCall('get_task_events', { taskId: Number(taskId), limit }),
        getExecutionWaves: (projectId) => tauriCall('get_execution_waves', { projectId }),
        getDependencyGraph: (projectId) => tauriCall('get_dependency_graph', { projectId }),
        getPipelineStatus: (projectId) => tauriCall('get_pipeline_status', { projectId }),
        getActiveFileMap: () => tauriCall('get_active_file_map'),
        getAgentActivity: (projectId) => tauriCall('get_agent_activity', { projectId }),
        getTaskDiff: (taskId) => tauriCall('get_task_diff', { taskId: Number(taskId) }),
        approvePlan: (projectId, tasks, model, dependencies, topic) =>
          tauriCall('approve_plan', { projectId, tasks, model, dependencies, topic }),
        getAuthInfo: () => tauriCall('get_auth_info'),
        listMcpServers: () => tauriCall('list_mcp_servers'),
        addMcpServer: (name, commandStr, args, scope, env) =>
          tauriCall('add_mcp_server', { name, commandStr, args, scope, env }),
        removeMcpServer: (name, scope) => tauriCall('remove_mcp_server', { name, scope }),
        listPlugins: () => tauriCall('list_plugins'),
        installPlugin: (name) => tauriCall('install_plugin', { name }),
        uninstallPlugin: (name) => tauriCall('uninstall_plugin', { name }),
        togglePlugin: (name, enabled) => tauriCall('toggle_plugin', { name, enabled }),
        listMarketplaces: () => tauriCall('list_marketplaces'),
        addMarketplace: (source, scope) => tauriCall('add_marketplace', { source, scope }),
        removeMarketplace: (name) => tauriCall('remove_marketplace', { name }),
        getClaudeSettings: () => tauriCall('get_claude_settings'),
        saveClaudeSettings: (settings) => tauriCall('save_claude_settings', { settings }),
        listAgents: () => tauriCall('list_agents'),
        getClaudeVersion: () => tauriCall('get_claude_version'),
        updateClaudeCli: () => tauriCall('update_claude_cli'),
        getHooks: () => tauriCall('get_hooks'),
        saveHooks: (hooks) => tauriCall('save_hooks', { hooks }),
        listSessions: () => tauriCall('list_sessions'),
        getPermissionRules: () => tauriCall('get_permission_rules'),
        prescanStats: (projectId) => tauriCall('prescan_stats', { projectId }),
        scanCodebase: (projectId, scanType = 'detailed', customPrompt = null) =>
          tauriCall('scan_codebase', { projectId, scanType, customPrompt }),
        saveScanResult: (projectId, content, scanType = null, mode = 'overwrite') =>
          tauriCall('save_scan_result', { projectId, content, scanType, mode }),
        getScanHistory: (projectId) => tauriCall('get_scan_history', { projectId }),
        getScanDetail: (id) => tauriCall('get_scan_detail', { id }),
        deleteScan: (id) => tauriCall('delete_scan', { id }),
        getSuggestions: () => tauriCall('get_suggestions'),
        listCustomCommands: () => tauriCall('list_custom_commands'),
        listCustomSkills: () => tauriCall('list_custom_skills'),
        saveCustomSkill: (name, content) => tauriCall('save_custom_skill', { name, content }),
        deleteCustomSkill: (name) => tauriCall('delete_custom_skill', { name }),
        fetchGithubSkills: (repoUrl, path) => tauriCall('fetch_github_skills', { repoUrl, path: path || null }),
        fetchSkillContent: (url) => tauriCall('fetch_skill_content', { url }),
        // ─── Workflow Templates ───
        getWorkflowTemplates: (projectId) => tauriCall('get_workflow_templates', { projectId }),
        createWorkflowTemplate: (projectId, name, description, steps) =>
          tauriCall('create_workflow_template', { projectId, name, description, steps }),
        updateWorkflowTemplate: (id, name, description, steps) =>
          tauriCall('update_workflow_template', { id, name, description, steps }),
        deleteWorkflowTemplate: (id) => tauriCall('delete_workflow_template', { id }),
        applyWorkflowTemplate: (templateId, projectId) =>
          tauriCall('apply_workflow_template', { templateId, projectId }),
        // ─── Circuit Breaker ───
        resetCircuitBreaker: (id) => tauriCall('reset_circuit_breaker', { id }),
        // ─── AI Chat ───
        chatSend: (projectId, message, model) => tauriCall('chat_send', { projectId, message, model: model || null }),
        getOrchestrator: (projectId) => tauriCall('get_orchestrator', { projectId }),
        listOrchestratorThreads: (projectId, includeArchived = false) => tauriCall('list_orchestrator_threads', { projectId, includeArchived }),
        getOrchestratorMessages: (threadId) => tauriCall('get_orchestrator_messages', { threadId }),
        forkOrchestratorThread: (parentThreadId, title = null) => tauriCall('fork_orchestrator_thread', { parentThreadId, title }),
        archiveOrchestratorThread: (threadId) => tauriCall('archive_orchestrator_thread', { threadId }),
        mergeOrchestratorThread: (threadId, summary = null) => tauriCall('merge_orchestrator_thread', { threadId, summary }),
        updateOrchestratorSettings: (threadId, provider, model, effort) =>
          tauriCall('update_orchestrator_settings', { threadId, provider, model, effort }),
        orchestratorSend: (threadId, message) => tauriCall('orchestrator_send', { threadId, message, mcpPort: MCP_PORT }),
        stopOrchestrator: (threadId) => tauriCall('stop_orchestrator', { threadId }),
        // ─── Roadmap (GSD) ───
        getMilestones: (projectId) => tauriCall('get_milestones', { projectId }),
        createMilestone: (projectId, version, title, description) =>
          tauriCall('create_milestone', { projectId, version, title, description: description || null }),
        updateMilestone: (id, version, title, description, status) =>
          tauriCall('update_milestone', { id, version, title, description: description || null, status }),
        deleteMilestone: (id) => tauriCall('delete_milestone', { id }),
        getPhases: (milestoneId) => tauriCall('get_phases', { milestoneId }),
        createPhase: (milestoneId, projectId, phaseNumber, title, description, goal, successCriteria) =>
          tauriCall('create_phase', {
            milestoneId,
            projectId,
            phaseNumber,
            title,
            description: description || null,
            goal: goal || null,
            successCriteria: successCriteria || null,
          }),
        updatePhase: (id, title, description, goal, successCriteria, status) =>
          tauriCall('update_phase', {
            id,
            title,
            description: description || null,
            goal: goal || null,
            successCriteria: successCriteria || null,
            status,
          }),
        deletePhase: (id) => tauriCall('delete_phase', { id }),
        reorderPhases: (milestoneId, phaseIds) => tauriCall('reorder_phases', { milestoneId, phaseIds }),
        insertPhase: (milestoneId, projectId, afterPhaseNumber, title, description, goal, successCriteria) =>
          tauriCall('insert_phase', {
            milestoneId,
            projectId,
            afterPhaseNumber,
            title,
            description: description || null,
            goal: goal || null,
            successCriteria: successCriteria || null,
          }),
        getPlans: (phaseId) => tauriCall('get_plans', { phaseId }),
        createPlan: (phaseId, planNumber, title, description, waveIndex) =>
          tauriCall('create_plan', {
            phaseId,
            planNumber,
            title,
            description: description || null,
            waveIndex: waveIndex || null,
          }),
        updatePlan: (id, title, description, status) =>
          tauriCall('update_plan', { id, title, description: description || null, status }),
        deletePlan: (id) => tauriCall('delete_plan', { id }),
        linkTaskToPlan: (planId, taskId, checkpointType) =>
          tauriCall('link_task_to_plan', { planId, taskId, checkpointType: checkpointType || null }),
        unlinkTaskFromPlan: (planId, taskId) => tauriCall('unlink_task_from_plan', { planId, taskId }),
        getPlanTasks: (planId) => tauriCall('get_plan_tasks', { planId }),
        getRoadmap: (projectId) => tauriCall('get_roadmap', { projectId }),
        getPhaseProgress: (phaseId) => tauriCall('get_phase_progress', { phaseId }),
        updateSuccessCriterion: (phaseId, criterionIndex, verified) =>
          tauriCall('update_success_criterion', { phaseId, criterionIndex, verified }),
        planPhase: (projectId, phaseId, model, effort) =>
          tauriCall('plan_phase', { projectId, phaseId, model: model || null, effort: effort || null }),
        approvePhasePlan: (projectId, phaseId, planTitle, tasks, model, dependenciesEdges) =>
          tauriCall('approve_phase_plan', {
            projectId,
            phaseId,
            planTitle,
            tasks,
            model: model || null,
            dependenciesEdges: dependenciesEdges || null,
          }),
        executePhase: (projectId, phaseId) => tauriCall('execute_phase', { projectId, phaseId }),
        // ─── GSD Package Integration ───
        gsdCheckStatus: (projectId) => tauriCall('gsd_check_status', { projectId }),
        gsdHealthCheck: (projectId) => tauriCall('gsd_health_check', { projectId }),
        gsdListTodos: (projectId) => tauriCall('gsd_list_todos', { projectId }),
        gsdInstall: (projectId, scope) => tauriCall('gsd_install', { projectId, scope: scope || null }),
        gsdGetRoadmap: (projectId) => tauriCall('gsd_get_roadmap', { projectId }),
        gsdGetState: (projectId) => tauriCall('gsd_get_state', { projectId }),
        gsdGetProject: (projectId) => tauriCall('gsd_get_project', { projectId }),
        gsdGetPhaseDetails: (projectId) => tauriCall('gsd_get_phase_details', { projectId }),
        gsdGetConfig: (projectId) => tauriCall('gsd_get_config', { projectId }),
        gsdParsePhasePlans: (projectId, phaseNumber) => tauriCall('gsd_parse_phase_plans', { projectId, phaseNumber }),
        gsdCreateTasksFromPlans: (projectId, phaseNumber, phaseTitle, autoStart) =>
          tauriCall('gsd_create_tasks_from_plans', {
            projectId,
            phaseNumber,
            phaseTitle,
            autoStart: autoStart ?? true,
          }),
        // ─── Dependency-ordered runs ───
        planPrerequisites: (id) => tauriCall('plan_prerequisites', { id }),
        startTaskWithPrerequisites: (id) => tauriCall('start_task_with_prerequisites', { id, mcpPort: MCP_PORT }),
        resumeStoppedRun: (id) => tauriCall('resume_stopped_run', { taskId: id }),
        // Carries the port because abandoning may have to stop a running resolve
        // task, and stopping a task goes through the same status change any start does.
        abandonRun: (id) => tauriCall('abandon_run', { taskId: id, mcpPort: MCP_PORT }),
        // Its own command rather than a flag on change_task_status, which the MCP
        // bridge can reach: only a person who read the warning may override the run.
        startDespiteStoppedRun: (id) => tauriCall('start_task_despite_stopped_run', { id, mcpPort: MCP_PORT }),
        resolveStoppedRun: (id) => tauriCall('resolve_stopped_run', { taskId: id, mcpPort: MCP_PORT }),
        // ─── Blockers ───
        getBlocker: (taskId) => tauriCall('get_blocker', { taskId }),
        taskBlockers: (taskId) => tauriCall('task_blockers', { taskId }),
        answerBlocker: (blockerId, responses) =>
          tauriCall('answer_blocker', { blockerId, responses, mcpPort: MCP_PORT }),
        cancelBlocker: (blockerId) => tauriCall('cancel_blocker', { blockerId }),
        getDiscussion: (taskId) => tauriCall('get_discussion', { taskId }),
        postDiscussionMessage: (taskId, body) => tauriCall('post_discussion_message', { taskId, body }),
        resumeWithDiscussion: (taskId) => tauriCall('resume_with_discussion', { taskId, mcpPort: MCP_PORT }),
        // ─── Artifacts ───
        listArtifacts: (projectId) => tauriCall('list_artifacts', { projectId }),
        getArtifact: (id) => tauriCall('get_artifact', { id }),
        updateArtifact: (id, content) => tauriCall('update_artifact', { id, content }),
        deleteArtifact: (id) => tauriCall('delete_artifact', { id }),
        artifactReference: (id) => tauriCall('artifact_reference', { id }),
        addArtifactRef: (taskId, artifactId, role) => tauriCall('add_artifact_ref', { taskId, artifactId, role }),
        removeArtifactRef: (taskId, artifactId) => tauriCall('remove_artifact_ref', { taskId, artifactId }),
        taskArtifacts: (taskId) => tauriCall('task_artifacts', { taskId }),
        repairArtifacts: (projectId) => tauriCall('repair_artifacts', { projectId }),
        setArtifactTags: (id, tags) => tauriCall('set_artifact_tags', { id, tags }),
        revealArtifact: (id) => tauriCall('reveal_artifact', { id }),
      }
    : {}),
};
