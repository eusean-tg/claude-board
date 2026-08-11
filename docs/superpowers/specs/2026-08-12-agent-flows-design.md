# Agent Flows Design

## Purpose

Agent Flows adds an n8n-style graph for coordinating persistent executable agents in Claude Board. A flow connects investigation, implementation, and review work as agent-owned nodes. Each agent has a persona, model, tools, skills, MCP servers, and durable memory. During one flow run, every task assigned to the same agent shares one Claude session and one stable worktree.

This feature promotes existing task-DAG, task-group, queue, branch, and Claude-session machinery. A flow definition compiles into ordinary tasks and conditional dependency edges, so existing orchestration remains the execution substrate.

## Terminology and Existing Agent Features

Claude Board already has three concepts named “agent”:

- A running task process, described in the existing documentation.
- Claude Code custom agents discovered by Claude Manager.
- External process monitors stored in `ext_agents` and shown in the current Agents tab.

The new executable personas are stored in `flow_agents`. User-facing copy inside the Flows view calls them **Flow agents**. The existing Agents tab and `ext_agents` monitoring behavior remain unchanged. Claude Manager agents may be imported to pre-fill a new flow agent, but are not mutated.

## Scope and Delivery

Implementation is divided into six independently shippable milestones:

1. Flow agents as first-class entities.
2. Headless flow engine and execution lifecycle.
3. Reviewer and revision loop.
4. React Flow editor and live run overlay.
5. Prompt-to-flow planning.
6. Durable memory polish.

Engine work precedes the editor. Each milestone must preserve the existing non-flow behavior and pass the Rust and frontend test suites before the next milestone begins.

## Core Decisions

- A flow agent is a new entity, not an extension of `roles`.
- One fresh Claude session exists per `(flow run, flow agent)` and spans every task routed to that agent during the run.
- A flow agent also has durable memory injected at the start of work and updated when a run finishes.
- The editor uses `@xyflow/react` in a new project-scoped Flows tab. Existing dependency graph components remain unchanged.
- A watching agent in version 1 is a downstream reviewer node. Live supervision is excluded.
- Planning Mode can propose an editable agent graph. Approval saves the graph; execution requires a separate explicit action unless `start_now` is requested.
- Version 1 flows operate on the project’s primary repository only.
- A saved flow is editable, but an active run executes an immutable graph snapshot.

## Data Model

Migrations follow the existing `run_migrations` conventions: `CREATE TABLE IF NOT EXISTS` and `col_exists`-guarded column additions.

### `flow_agents`

Stores executable personas:

```sql
flow_agents(
  id INTEGER PRIMARY KEY,
  project_id INTEGER NULL,
  name TEXT,
  description TEXT,
  color TEXT,
  avatar_seed TEXT,
  prompt TEXT,
  model TEXT,
  thinking_effort TEXT,
  permission_mode TEXT,
  allowed_tools TEXT,
  skills TEXT DEFAULT '[]',
  mcp_servers TEXT DEFAULT '{}',
  memory TEXT,
  memory_updated_at DATETIME,
  created_at DATETIME,
  updated_at DATETIME
)
```

`project_id = NULL` denotes a global flow agent. `permission_mode` accepts `inherit`, `auto-accept`, `allow-tools`, or `default`. `allowed_tools` uses the existing project format. `skills` is a JSON array of installed Claude skill names. `mcp_servers` is a JSON object compatible with Claude’s MCP configuration.

A project may use global flow agents and agents owned by that project, but never agents owned by another project. Names are case-insensitively unique within each scope, enforced with separate partial indexes for global and project-owned rows. Creation and update reject malformed skills or MCP JSON rather than storing values the runner cannot interpret.

Deleting a flow agent is refused while a saved flow or active run references it. Completed run history remains readable from its graph snapshot and run-node data after a later deletion.

### `flows`

```sql
flows(
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL,
  name TEXT,
  description TEXT,
  graph TEXT,
  created_at DATETIME,
  updated_at DATETIME
)
```

The graph JSON contains:

```json
{
  "nodes": [
    {
      "id": "investigate",
      "kind": "work",
      "agent_id": 1,
      "title": "Investigate the issue",
      "description": "Inspect and report the cause",
      "task_type": "feature",
      "acceptance_criteria": "A concrete diagnosis is recorded",
      "model": null,
      "thinking_effort": null,
      "position": { "x": 0, "y": 0 }
    }
  ],
  "edges": [
    { "from": "investigate", "to": "execute", "condition": "on_success" }
  ]
}
```

Node kinds are `work` and `review`. Edge conditions reuse `always`, `on_success`, `on_failure`, and `on_any`.

### Run Tables

```sql
flow_runs(
  id INTEGER PRIMARY KEY,
  flow_id INTEGER NULL,
  project_id INTEGER NOT NULL,
  group_id INTEGER NOT NULL,
  status TEXT,
  graph_snapshot TEXT,
  created_at DATETIME,
  started_at DATETIME,
  completed_at DATETIME,
  updated_at DATETIME
)

flow_run_nodes(
  run_id INTEGER NOT NULL,
  node_id TEXT NOT NULL,
  task_id INTEGER NOT NULL UNIQUE,
  agent_id INTEGER NOT NULL,
  kind TEXT NOT NULL,
  PRIMARY KEY(run_id, node_id)
)

flow_agent_sessions(
  run_id INTEGER NOT NULL,
  agent_id INTEGER NOT NULL,
  claude_session_id TEXT,
  worktree_path TEXT,
  last_task_id INTEGER,
  PRIMARY KEY(run_id, agent_id)
)
```

`tasks.agent_id` is nullable. Existing tasks therefore keep their current meaning and behavior.

## Flow-Agent Precedence and Prompt Construction

When a task has both `role_id` and `agent_id`, the flow agent persona replaces the role section. Other task prompt sections keep their current order and content. Agentless tasks must produce byte-identical prompts to the current implementation.

A flow-agent prompt adds:

- The flow agent name and persona prompt in the role position.
- `## Your Skills`, containing selected installed skill names and descriptions.
- `## Your Memory (persistent)`, when memory is non-empty.

Execution settings resolve in this order:

1. Node/task override.
2. Flow-agent setting.
3. Project setting.

An agent permission mode other than `inherit` replaces the project permission mode and allowed-tools value. Selected skills are also offered as `Skill(<name>)` patterns in allow-tools mode when the installed Claude CLI accepts that syntax. Agent MCP servers are merged into the generated `mcpServers` object; the Claude Board sidecar wins key conflicts.

Codex-backed flow nodes are allowed with a validation warning. Version 1 gives them a fresh session per task and prompt-only persona and skills; Claude-specific tool gating and session continuity do not apply.

## CLI Compatibility Spike

Before session sharing is built, the implementation verifies the installed Claude CLI behavior for:

- `Skill(<name>)` in `--allowedTools`.
- A non-interactive prompt resumed with an explicit session ID while remaining in the same working directory.

If skill patterns are rejected, the runner omits those patterns, logs a warning, and keeps the skills prompt section. If explicit resume behavior is rejected, the flow engine does not proceed to shared-session execution until the invocation is adapted and covered by a regression test.

## Flow Validation

Validation runs before saving and again before starting a run. It rejects:

- Missing or inaccessible agents.
- Unknown node kinds or edge conditions.
- Duplicate node IDs or dangling edges.
- Cycles in the saved graph.
- Graphs without exactly one deliverable sink reachable through `always` or `on_success` paths.
- Multi-repository write configurations.
- Tasks already claimed by another live task group.

It warns, without rejecting, when a node uses Codex degradation or when project approval gates duplicate the reviewer gate.

## Compiling and Starting a Flow

`start_flow_run` performs one transaction-oriented preparation sequence:

1. Load and validate the flow.
2. Snapshot its graph.
3. Create one ordinary task per node, setting `agent_id`, model, effort, task type, description, and acceptance criteria.
4. Add ordinary conditional dependency rows for every edge.
5. Identify the single deliverable sink.
6. Create the shared trunk at the project base branch using existing orchestration helpers.
7. Create a task group directly with every generated task as a member.
8. Create the `flow_runs`, `flow_run_nodes`, and unique `flow_agent_sessions` rows.
9. Register the trunk in `git_resources`.
10. Ask the queue to start ready group members.

`start_chain` is not used because it derives membership from currently unmet ancestors and can omit conditional failure nodes. Generated tasks remain visible as grouped tasks on the normal board.

## Session and Worktree Lifecycle

Each `(agent, run)` owns `.worktrees/flow-a{agent}-r{run}`. Tasks for that agent execute sequentially there so Claude always resumes from the same directory.

At the start of an agent’s first task:

- Create a detached worktree at the run trunk.
- If a reusable leftover contains uncommitted files, stash tracked and untracked changes with a labelled entry and log the recovery.
- Check out the task branch from the trunk.

At task completion or failure:

- Record the discovered Claude session ID in `flow_agent_sessions`.
- Detach the worktree before ordinary branch cleanup so no task branch stays pinned.
- If a resumed session fails in a way that makes it unusable, clear the stored session so a retry starts fresh with the complete task prompt.

Subsequent tasks fall back to `flow_agent_sessions.claude_session_id` when the task has no explicit resume ID. Per-task branch creation, merging into the group trunk, and branch cleanup remain unchanged.

Agent worktrees are deliberately not registered in the task-worktree map because ordinary task cleanup would delete them between nodes. They are removed only when the flow run finishes or is stopped, followed by `git worktree prune`. Durable lifecycle entries remain in `git_resources`.

## Queue Serialization

The queue builds a busy set of `(run_id, agent_id)` from in-progress tasks that have a live or starting process. A ready task whose pair is busy is skipped without consuming a project or repository slot. Database status alone never wedges an agent after a process crash.

The existing ready-task ordering determines which same-agent task starts first. Other agents remain eligible to use available concurrency. Completion cascades and the normal polling interval reconsider skipped candidates.

## Conditional Branches and `Skipped`

`TaskStatus::Skipped` is introduced because a task group cannot finish while a conditional node remains permanently in backlog.

`propagate_skips(group_id)` repeatedly marks a backlog member skipped when all of its incoming paths are permanently unsatisfiable. Examples include:

- `on_failure` after a parent succeeds.
- `on_success` or `always` after a parent fails permanently or is skipped.
- A node whose every incoming alternative has become impossible through earlier skips.

Propagation runs after task completion, permanent failure, and during queue polling. It continues to a fixpoint so transitive impossible branches close in one pass. Group completion accepts members in `done` or `skipped`; only completed work is merged.

The existing `edge_is_met_sql` truth table remains unchanged.

## Run Completion and Memory

When all runnable work is complete, the ordinary group landing behavior moves the trunk according to project settings. Flow completion then:

- Sets the flow-run status and timestamps.
- Emits `flow_run:updated`.
- Removes per-agent worktrees.
- Folds each agent’s task `context_summary` values into durable memory.

Memory folding is mechanical in version 1. It appends a dated run header and non-empty summaries, then keeps the newest approximately 4,000 characters. The agent library permits viewing, editing, and clearing memory. LLM-based memory synthesis is excluded.

## Reviewer Nodes

A review node is an ordinary grouped task assigned to a reviewer agent. It is connected with `on_success` edges from reviewed work. The task-group trunk rule ensures reviewed changes are already on the reviewer’s branch.

The reviewer prompt includes each reviewed task’s title, branch, commit list, and context summary, and directs the reviewer to inspect with Git. No separate diff transport is introduced.

A new MCP tool, `submit_review`, posts a verdict to `/api/tasks/{id}/review`:

- `approve`: records the verdict and lets the reviewer exit successfully.
- `request_changes`: creates a revision on the target using the existing revision path, resets the reviewer to backlog, and lets the target rerun in its own persistent agent session and worktree.
- `blocker`: opens an ordinary task blocker. An answered blocker resumes through the existing mechanism.

When the target reaches `max_auto_revisions`, another request-changes verdict becomes a human blocker instead of starting another automatic loop. Existing project `require_approval` behavior remains available, although the UI recommends disabling it when a reviewer node already provides the gate.

## Commands and Events

New Tauri commands:

- `list_flow_agents`, `create_flow_agent`, `update_flow_agent`, `delete_flow_agent`.
- `promote_role_to_agent`.
- `list_flows`, `get_flow`, `save_flow`, `delete_flow`, `validate_flow`.
- `start_flow_run`, `list_flow_runs`, `get_flow_run`, `stop_flow_run`.
- `start_flow_planning`, `approve_flow_plan`.

The client API remains desktop-only for version 1, matching the existing Tauri command block. `flow_run:updated` is new; task updates, planning logs, and Claude completion continue to use their existing events.

The existing Roles modal gains a **Promote to Flow Agent** action. Promotion copies the role name and prompt into a new project-owned flow agent without changing or deleting the role.

## Editor and Flow-Agent Library

The new `client/src/features/flows/` area contains:

- `FlowsView.jsx`: project-scoped Flows tab and overall layout.
- `FlowCanvas.jsx`: `@xyflow/react` canvas wrapper.
- `AgentNode.jsx`: avatar, model, kind, and live-state rendering.
- `EdgeConditionPopover.jsx`: editor for dependency conditions.
- `AgentLibraryPanel.jsx`: flow-agent CRUD, Claude-agent import, skills/MCP/model pickers, and memory controls.
- `FlowRunOverlay.jsx`: maps `flow_run_nodes` and task events to live node states and task-log links.
- `PromptToFlowPanel.jsx`: prompt entry, streamed planning log, and editable proposal loading.
- `lib/flowGraph.js`: pure graph mapping, layered layout, and validation mirror.

Layout uses hand-written wave layering; no additional layout dependency is added. `DependencyGraph.jsx` and `OrchestrationView.jsx` remain untouched.

The current top-level Agents tab continues to mean external process monitors. The Flows view consistently says “Flow agents” and “Flow-agent library.”

## Prompt-to-Flow

Flow planning reuses the existing Planning Mode process and event stream. The long spawn/stream loop and JSON extraction strategies are factored into shared helpers rather than copied.

The planning prompt includes:

- Existing flow agents, with instructions to reuse them before inventing new ones.
- Available custom skills and MCP servers.
- The graph schema for agent references, new-agent proposals, nodes, and conditional edges.

The parser accepts fenced JSON, unfenced JSON, valid by-reference agents, and newly proposed agents while rejecting malformed graphs. Approval creates missing flow agents and saves the edited graph. It starts a run only when `start_now` is true.

## Error Handling and Recovery

- Every flow-specific runner path is gated by a successful run-context lookup. No flow context means the existing path executes unchanged.
- A lost Claude session degrades to a fresh session because every task prompt remains self-contained.
- Dirty persistent worktrees are stashed and reported rather than silently discarded.
- Worktree creation or checkout failure returns the task visibly to backlog and records a log message.
- Busy-agent detection depends on live process state, so startup recovery and queue polling clear crash-induced stalls.
- Flow-run stopping terminates live tasks through existing runner controls, marks the run stopped, detaches and removes agent worktrees, and keeps task and run history.
- Review loops have a hard revision cap and escalate to a human blocker.

## Testing Strategy

Every behavioral change follows a red-green-refactor cycle.

### Milestone 1

- Flow-agent database CRUD and migration idempotence.
- Persona, skills, and memory prompt sections.
- Agent-over-role and node-over-agent precedence.
- Byte-identical prompt output for agentless tasks.
- Claude argument generation for permissions, skills, and MCP merging.

### Milestone 2

- Graph validation and compiler output.
- Direct group membership including conditional nodes.
- Shared agent worktree visibility across sequential tasks.
- Detached parking, branch deletion, dirty-tree stash recovery, and final cleanup.
- Session lookup, record, resume, and clear-on-failure behavior.
- Same-agent serialization with cross-agent concurrency.
- Skip fixpoint, including transitive skips and group completion with skipped members.
- Non-flow runner and queue regression cases.

### Milestone 3

- Verdict parsing and authorization.
- Approve no-op semantics.
- Request-changes target revision and reviewer reset.
- Revision-cap escalation to a blocker.
- MCP/HTTP payload compatibility.

### Milestone 4

- Pure graph conversion, validation mirror, and auto-layout tests.
- Component tests for editing conditions and mapping live task states.
- Production frontend build.

### Milestone 5

- Fenced, unfenced, by-reference, new-agent, and malformed parser fixtures.
- Approval materialization without implicit execution.
- Shared planning stream regression tests.

### Milestone 6

- Memory folding order, empty summaries, cap behavior, editing, and clearing.
- A manual two-run check that the second run receives memory produced by the first.

Each milestone runs the full Rust test suite with permissions needed by local HTTP/process tests, the full frontend suite, lint, and a frontend production build. Manual end-to-end checks cover the Claude CLI compatibility spike, a three-node shared-session flow, reviewer revision and blocker round-trips, canvas editing, prompt-to-flow, and cross-run memory.

## Out of Scope

- Live supervisor agents.
- Codex session continuity or tool gating.
- Multi-repository flow writes.
- Arbitrary graph cycles beyond the bounded reviewer revision loop.
- Workflow-template UI changes or migrations.
- Editing an active run’s graph snapshot.
- LLM-summarized memory.
- Browser or HTTP-shim support for the Flows tab.
- Per-agent cost budgets.

## Acceptance Criteria

The feature is complete when a user can create reusable flow agents, build or prompt-generate an investigation-to-execution-to-review graph, run it as an ordinary grouped task DAG, observe live node state, receive bounded review revisions or blockers, and run the same flow again with durable agent memory. Same-agent nodes must preserve one Claude session and stable worktree per run, conditional branches must not deadlock a group, and tasks outside flows must retain their existing prompt and execution behavior.
