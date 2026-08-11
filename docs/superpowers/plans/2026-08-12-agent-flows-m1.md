# Agent Flows Milestone 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add reusable Flow agents as first-class entities and make agent-owned tasks execute with the agent’s persona, model, effort, permissions, skills, MCP servers, and memory without changing agentless task behavior.

**Architecture:** `db::flow_agents` owns storage and JSON conversion; `commands::flow_agents` validates command inputs and emits events. `claude::prompt` receives an optional agent and resolved skill summaries, while `claude::runner` resolves effective settings and extends Claude CLI configuration only when `tasks.agent_id` is set. A minimal `AgentLibraryPanel` is embedded as a second tab in `RolesModal`, so M1 is usable before the Flows view lands in M4.

**Tech Stack:** Rust 2021, rusqlite 0.40, serde/serde_json, Tauri 2 commands and events, React 19.2, Vitest 4, Testing Library, Tailwind CSS.

## Global Constraints

- Keep `ext_agents` and the existing Agents tab unchanged; all new executable personas use `flow_agents` and the label “Flow agents.”
- Preserve byte-identical prompt output and existing runner arguments for tasks whose `agent_id` is `NULL`.
- Node/task non-empty model or effort overrides outrank a Flow agent; a Flow agent outranks current defaults.
- Agent permissions replace project permissions only when `permission_mode != "inherit"`.
- The Claude Board MCP sidecar wins name conflicts when agent MCP servers are merged.
- Codex receives persona, skills, and memory through the prompt only; Claude-specific tool gating and MCP additions do not apply to Codex in M1.
- Follow red-green-refactor for every behavioral change and commit each task independently.
- Tauri command arguments sent from JavaScript use camelCase keys, matching current Tauri 2 documentation and the project’s `tauriCall` conventions.

---

### Task 1: Flow-agent schema and database API

**Files:**
- Create: `src-tauri/src/db/flow_agents.rs`
- Modify: `src-tauri/src/db/mod.rs`
- Modify: `src-tauri/src/db/schema.rs`
- Modify: `src-tauri/src/db/tasks.rs`

**Interfaces:**
- Produces: `FlowAgent`, `FlowAgentInput`, `list_for_project`, `get`, `create`, `update`, `delete`, and `tasks::set_flow_agent`.
- Storage: `skills` serializes as `Vec<String>` and `mcp_servers` serializes as a JSON object in the Rust API while remaining `TEXT` in SQLite.

- [ ] **Step 1: Write failing database tests**

Add an in-memory database test module to `db/flow_agents.rs` with these concrete cases:

```rust
#[test]
fn project_lists_its_agents_and_globals_but_not_another_projects_agents() {
    let db = pool();
    project(&db, 1, "one");
    project(&db, 2, "two");
    create(&db, &input(None, "global")).unwrap();
    create(&db, &input(Some(1), "local")).unwrap();
    create(&db, &input(Some(2), "foreign")).unwrap();
    let names = list_for_project(&db, 1).into_iter().map(|a| a.name).collect::<Vec<_>>();
    assert_eq!(names, vec!["local", "global"]);
}

#[test]
fn create_update_and_read_round_trip_json_fields() {
    let db = pool();
    project(&db, 1, "one");
    let mut value = input(Some(1), "reviewer");
    value.skills = vec!["security-review".into()];
    value.mcp_servers = serde_json::json!({"gitlab": {"command": "gitlab-mcp"}});
    let id = create(&db, &value).unwrap();
    let mut saved = get(&db, id).unwrap();
    assert_eq!(saved.skills, value.skills);
    assert_eq!(saved.mcp_servers, value.mcp_servers);
    saved.memory = "remember this".into();
    update(&db, id, &saved.clone().into()).unwrap();
    assert_eq!(get(&db, id).unwrap().memory, "remember this");
}

#[test]
fn names_are_case_insensitively_unique_inside_each_scope() {
    let db = pool();
    project(&db, 1, "one");
    create(&db, &input(Some(1), "Builder")).unwrap();
    assert!(create(&db, &input(Some(1), "builder")).is_err());
    assert!(create(&db, &input(None, "Builder")).is_ok());
}

#[test]
fn a_task_round_trips_its_flow_agent_id() {
    let db = pool();
    project(&db, 1, "one");
    let task_id = seed_task(&db, 1);
    tasks::set_flow_agent(&db, task_id, Some(42));
    assert_eq!(tasks::get_by_id(&db, task_id).unwrap().agent_id, Some(42));
}
```

- [ ] **Step 2: Run the focused tests and verify RED**

Run:

```bash
cd src-tauri && cargo test db::flow_agents::tests --lib
```

Expected: compilation fails because `db::flow_agents`, `FlowAgent`, and the schema do not exist.

- [ ] **Step 3: Implement the schema and data types**

Create these public shapes in `db/flow_agents.rs`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowAgent {
    pub id: i64,
    pub project_id: Option<i64>,
    pub name: String,
    pub description: String,
    pub color: String,
    pub avatar_seed: String,
    pub prompt: String,
    pub model: String,
    pub thinking_effort: String,
    pub permission_mode: String,
    pub allowed_tools: String,
    pub skills: Vec<String>,
    pub mcp_servers: serde_json::Value,
    pub memory: String,
    pub memory_updated_at: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowAgentInput {
    pub project_id: Option<i64>,
    pub name: String,
    #[serde(default)] pub description: String,
    #[serde(default = "default_color")] pub color: String,
    #[serde(default)] pub avatar_seed: String,
    #[serde(default)] pub prompt: String,
    #[serde(default = "default_model")] pub model: String,
    #[serde(default = "default_effort")] pub thinking_effort: String,
    #[serde(default = "default_permission")] pub permission_mode: String,
    #[serde(default)] pub allowed_tools: String,
    #[serde(default)] pub skills: Vec<String>,
    #[serde(default = "empty_object")] pub mcp_servers: serde_json::Value,
    #[serde(default)] pub memory: String,
}
```

Implement `From<FlowAgent> for FlowAgentInput` by copying every writable field so update tests and command callers cannot drift from the stored shape.

Implement SQL with `Result<_, AppError>`, `COLLATE NOCASE` ordering, explicit JSON parsing errors in `row_to`, and `DELETE` reporting a missing row. Add to `schema.rs`:

```sql
CREATE TABLE IF NOT EXISTS flow_agents (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id INTEGER,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  color TEXT NOT NULL DEFAULT '#6B7280',
  avatar_seed TEXT NOT NULL DEFAULT '',
  prompt TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT 'sonnet',
  thinking_effort TEXT NOT NULL DEFAULT 'medium',
  permission_mode TEXT NOT NULL DEFAULT 'inherit',
  allowed_tools TEXT NOT NULL DEFAULT '',
  skills TEXT NOT NULL DEFAULT '[]',
  mcp_servers TEXT NOT NULL DEFAULT '{}',
  memory TEXT NOT NULL DEFAULT '',
  memory_updated_at DATETIME,
  created_at DATETIME DEFAULT (datetime('now','localtime')),
  updated_at DATETIME DEFAULT (datetime('now','localtime')),
  FOREIGN KEY(project_id) REFERENCES projects(id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_flow_agents_global_name
  ON flow_agents(name COLLATE NOCASE) WHERE project_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_flow_agents_project_name
  ON flow_agents(project_id, name COLLATE NOCASE) WHERE project_id IS NOT NULL;
```

Add `agent_id INTEGER` to the fresh `tasks` table and a guarded migration:

```rust
if !col_exists(conn, "tasks", "agent_id") {
    conn.execute_batch("ALTER TABLE tasks ADD COLUMN agent_id INTEGER").ok();
}
```

Add `pub agent_id: Option<i64>` to `Task`, read it with `row.get("agent_id").ok().flatten()`, and implement:

```rust
pub fn set_flow_agent(db: &DbPool, task_id: i64, agent_id: Option<i64>) {
    db.lock().execute("UPDATE tasks SET agent_id=?1 WHERE id=?2", params![agent_id, task_id]).ok();
}
```

- [ ] **Step 4: Run focused and migration tests and verify GREEN**

Run:

```bash
cd src-tauri && cargo test db::flow_agents::tests --lib && cargo test db::schema::model_migration_tests --lib
```

Expected: all selected tests pass, including legacy task-table migration tests.

- [ ] **Step 5: Commit Task 1**

```bash
git add src-tauri/src/db/flow_agents.rs src-tauri/src/db/mod.rs src-tauri/src/db/schema.rs src-tauri/src/db/tasks.rs
git commit -m "feat: add first-class flow agents"
```

### Task 2: Flow-agent commands, validation, promotion, and frontend API

**Files:**
- Create: `src-tauri/src/commands/flow_agents.rs`
- Modify: `src-tauri/src/commands/mod.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `client/src/lib/api.js`

**Interfaces:**
- Consumes: `db::flow_agents::{FlowAgent, FlowAgentInput}` and `db::roles::get_by_id`.
- Produces Tauri commands: `list_flow_agents`, `create_flow_agent`, `update_flow_agent`, `delete_flow_agent`, and `promote_role_to_agent`.
- Produces client methods with camelCase argument keys matching Tauri 2.

- [ ] **Step 1: Write command validation tests**

Add pure-function tests in `commands/flow_agents.rs`:

```rust
#[test]
fn validation_rejects_blank_names_unknown_permissions_and_non_object_mcp() {
    assert_eq!(validate(&input("   ")).unwrap_err(), "Name cannot be empty");
    let mut bad = input("builder");
    bad.permission_mode = "root".into();
    assert!(validate(&bad).unwrap_err().contains("permission mode"));
    bad.permission_mode = "inherit".into();
    bad.mcp_servers = serde_json::json!([]);
    assert!(validate(&bad).unwrap_err().contains("JSON object"));
}

#[test]
fn validation_normalizes_skills_and_rejects_empty_entries() {
    let mut value = input("builder");
    value.skills = vec![" review ".into(), "".into()];
    assert!(validate(&value).is_err());
}
```

- [ ] **Step 2: Run the focused tests and verify RED**

```bash
cd src-tauri && cargo test commands::flow_agents::tests --lib
```

Expected: compilation fails because the command module and `validate` do not exist.

- [ ] **Step 3: Implement commands and event payloads**

Use this command surface:

```rust
#[tauri::command]
pub fn list_flow_agents(project_id: i64) -> Vec<FlowAgent>;

#[tauri::command]
pub fn create_flow_agent(app: AppHandle, input: FlowAgentInput) -> Result<FlowAgent, String>;

#[tauri::command]
pub fn update_flow_agent(app: AppHandle, id: i64, input: FlowAgentInput) -> Result<FlowAgent, String>;

#[tauri::command]
pub fn delete_flow_agent(app: AppHandle, id: i64) -> Result<(), String>;

#[tauri::command]
pub fn promote_role_to_agent(app: AppHandle, role_id: i64, project_id: i64) -> Result<FlowAgent, String>;
```

Validate `name`, the four permission values, non-empty skill names, and an object-valued `mcp_servers`. Trim all scalar fields before writing. Emit `flow_agent:created`, `flow_agent:updated`, or `flow_agent:deleted`. Promotion copies `name`, `description`, `prompt`, and `color`, uses the current project ID even for a global role, and defaults model/effort/permission to `sonnet`/`medium`/`inherit`.

Register all commands through `commands/mod.rs` and `tauri::generate_handler!`. Add to the Tauri-only client block:

```javascript
listFlowAgents: (projectId) => tauriCall('list_flow_agents', { projectId: Number(projectId) }),
createFlowAgent: (input) => tauriCall('create_flow_agent', { input }),
updateFlowAgent: (id, input) => tauriCall('update_flow_agent', { id: Number(id), input }),
deleteFlowAgent: (id) => tauriCall('delete_flow_agent', { id: Number(id) }),
promoteRoleToAgent: (roleId, projectId) =>
  tauriCall('promote_role_to_agent', { roleId: Number(roleId), projectId: Number(projectId) }),
```

- [ ] **Step 4: Verify command tests and client formatting**

```bash
cd src-tauri && cargo test commands::flow_agents::tests --lib
cd .. && pnpm exec prettier --check client/src/lib/api.js
```

Expected: tests pass and Prettier reports the API file unchanged.

- [ ] **Step 5: Commit Task 2**

```bash
git add src-tauri/src/commands/flow_agents.rs src-tauri/src/commands/mod.rs src-tauri/src/lib.rs client/src/lib/api.js
git commit -m "feat: expose flow agent management"
```

### Task 3: Agent persona, skills, and memory prompt sections

**Files:**
- Modify: `src-tauri/src/claude/prompt.rs`
- Modify: `src-tauri/src/commands/claude_manager.rs`

**Interfaces:**
- Consumes: `db::flow_agents::FlowAgent`.
- Produces: `SkillSummary { name, description }`, `selected_skill_summaries(names)`, and an expanded `build_prompt(..., role, flow_agent, agent_skills, ...)` signature.

- [ ] **Step 1: Capture the agentless prompt and write failing prompt tests**

In `prompt.rs`, keep `minimal_prompt()` and add:

```rust
#[test]
fn agentless_prompt_is_byte_identical_after_the_new_arguments() {
    let before = include_str!("testdata/minimal-agentless-prompt.txt");
    assert_eq!(minimal_prompt(), before);
}

#[test]
fn a_flow_agent_replaces_the_role_and_injects_skills_and_memory() {
    let agent = flow_agent("Reviewer", "Review carefully", "Remember prior API decisions");
    let role = role("Developer", "Implement quickly");
    let prompt = prompt_with(Some(&role), Some(&agent), &[SkillSummary {
        name: "security-review".into(),
        description: "Check authentication boundaries".into(),
    }]);
    assert!(prompt.contains("## Flow Agent: Reviewer"));
    assert!(prompt.contains("Review carefully"));
    assert!(!prompt.contains("## Role: Developer"));
    assert!(prompt.contains("## Your Skills"));
    assert!(prompt.contains("security-review — Check authentication boundaries"));
    assert!(prompt.contains("## Your Memory (persistent)"));
    assert!(prompt.contains("Remember prior API decisions"));
}
```

Create `src-tauri/src/claude/testdata/minimal-agentless-prompt.txt` from the current `minimal_prompt()` output before changing production prompt assembly.

- [ ] **Step 2: Run prompt tests and verify RED**

```bash
cd src-tauri && cargo test claude::prompt::tests::a_flow_agent_replaces_the_role --lib
```

Expected: compilation fails because the new arguments and `SkillSummary` do not exist.

- [ ] **Step 3: Implement prompt precedence and skill summaries**

Define:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
}
```

At the current role slot, emit the Flow-agent heading and prompt when an agent exists; otherwise preserve the existing role branch exactly. Append skills immediately afterward and memory after skills. Empty sections emit nothing.

In `claude_manager.rs`, expose a synchronous helper that reads only selected `~/.claude/skills/<name>.md` files, obtains `description` from YAML front matter when present, otherwise uses the first non-heading non-empty body line, and returns entries in the requested order:

```rust
pub(crate) fn selected_skill_summaries(names: &[String]) -> Vec<SkillSummary>;
```

Missing files remain listed with an empty description so a stale selection is visible in the prompt rather than silently disappearing.

- [ ] **Step 4: Verify prompt behavior and the regression fixture**

```bash
cd src-tauri && cargo test claude::prompt::tests --lib && cargo test commands::claude_manager::tests --lib
```

Expected: agent sections pass and the complete agentless fixture is byte-identical.

- [ ] **Step 5: Commit Task 3**

```bash
git add src-tauri/src/claude/prompt.rs src-tauri/src/claude/testdata/minimal-agentless-prompt.txt src-tauri/src/commands/claude_manager.rs
git commit -m "feat: inject flow agent context into prompts"
```

### Task 4: Runner precedence, tool gating, and MCP merge

**Files:**
- Modify: `src-tauri/src/claude/runner.rs`

**Interfaces:**
- Consumes: `task.agent_id`, `flow_agents::get`, and `selected_skill_summaries`.
- Produces: `EffectiveAgentSettings`, `resolve_agent_settings`, and `merge_claude_mcp_servers`.

- [ ] **Step 1: Write failing pure runner tests**

Add tests around pure helpers:

```rust
#[test]
fn task_values_beat_agent_values_and_agent_permissions_beat_project_permissions() {
    let effective = resolve_agent_settings(
        Some("opus"), Some("high"),
        Some(&agent_settings("sonnet", "medium", "allow-tools", "Read,Edit")),
        "auto-accept", "",
    );
    assert_eq!(effective.model, "opus");
    assert_eq!(effective.effort, "high");
    assert_eq!(effective.permission_mode, "allow-tools");
    assert_eq!(effective.allowed_tools, "Read,Edit");
}

#[test]
fn inherit_keeps_project_permissions() {
    let effective = resolve_agent_settings(
        None, None,
        Some(&agent_settings("sonnet", "medium", "inherit", "Read")),
        "default", "Bash",
    );
    assert_eq!(effective.permission_mode, "default");
    assert_eq!(effective.allowed_tools, "Bash");
}

#[test]
fn sidecar_wins_mcp_name_conflicts() {
    let extra = serde_json::json!({
        "claude-board": {"command": "wrong"},
        "gitlab": {"command": "gitlab-mcp"}
    });
    let merged = merge_claude_mcp_servers("/sidecar.js", 4000, Some(&extra));
    assert_eq!(merged["mcpServers"]["claude-board"]["command"], "node");
    assert_eq!(merged["mcpServers"]["gitlab"]["command"], "gitlab-mcp");
}

#[test]
fn allow_tools_adds_selected_skill_patterns_once() {
    let args = build_claude_args(
        "work", "sonnet", "medium", "allow-tools", "Read,Skill(review)",
        &["review".into(), "security".into()], None, 4000, None, &[],
    );
    let values = allowed_tool_values(&args);
    assert_eq!(values, vec!["Read", "Skill(review)", "Skill(security)"]);
}
```

- [ ] **Step 2: Run focused runner tests and verify RED**

```bash
cd src-tauri && cargo test claude::runner::tests::task_values_beat_agent_values --lib
```

Expected: compilation fails because the settings and MCP helpers do not exist.

- [ ] **Step 3: Implement effective settings and Claude-only extensions**

Use owned settings to avoid borrowing the database row into the spawned thread:

```rust
struct EffectiveAgentSettings {
    model: String,
    effort: String,
    permission_mode: String,
    allowed_tools: String,
    skill_names: Vec<String>,
    extra_mcp_servers: Option<serde_json::Value>,
}
```

Treat blank task model/effort as absent. Resolve non-empty task value, then non-empty Flow-agent value, then `sonnet`/`medium`. If the agent permission is `inherit`, preserve the project mode and tools; otherwise use the agent values.

In `start_inner`, load the optional agent beside the current role, build selected skill summaries, pass agent context into `build_prompt`, log the effective provider/model/effort/permission line, and call `build_agent_args` with skill names and extra MCP servers. For Claude, merge extra server entries first and insert `claude-board` last. For Codex, pass no extra MCP configuration and no skill tool patterns.

Extend `build_claude_args` with `skill_names: &[String]` and `extra_mcp_servers: Option<&serde_json::Value>`. In allow-tools mode, deduplicate existing allowed tools and generated `Skill(name)` entries while preserving order.

- [ ] **Step 4: Verify runner tests and all prompt call sites**

```bash
cd src-tauri && cargo test claude::runner::tests --lib && cargo test claude::prompt::tests --lib
```

Expected: all runner and prompt tests pass; no agentless argument test changes except signature plumbing with empty agent inputs.

- [ ] **Step 5: Commit Task 4**

```bash
git add src-tauri/src/claude/runner.rs
git commit -m "feat: apply flow agent execution settings"
```

### Task 5: Claude CLI compatibility spike

**Files:**
- Modify only if required by observed CLI behavior: `src-tauri/src/claude/runner.rs`
- Record results: `docs/superpowers/plans/2026-08-12-agent-flows-m1.md`

**Interfaces:**
- Verifies: explicit `--resume <session-id>` prompt execution in one directory and `Skill(<name>)` allowed-tool syntax.

- [ ] **Step 1: Inspect the installed CLI version and non-interactive help**

Run:

```bash
claude --version
claude -p --help
```

Record the version and whether help documents `--resume` and `--allowedTools` in the Results subsection below.

- [ ] **Step 2: Execute the same-directory resume probe**

Run these exact commands in a temporary Git repository. Extract the `session_id` emitted by the first stream and pass it explicitly to the second call. Do not use bare `--resume`.

```bash
probe_dir=$(mktemp -d)
git -C "$probe_dir" init
cd "$probe_dir"
claude -p "Reply with exactly FLOW_PROBE_ONE" --output-format stream-json --verbose > first.jsonl
session_id=$(jq -r 'select(.session_id != null) | .session_id' first.jsonl | tail -1)
test -n "$session_id"
claude -p "Reply with exactly FLOW_PROBE_TWO" --resume "$session_id" --output-format stream-json --verbose > second.jsonl
test "$?" -eq 0
```

- [ ] **Step 3: Execute the skill-pattern probe**

Run:

```bash
claude -p "Reply with exactly FLOW_SKILL_PROBE" --allowedTools "Skill(nonexistent-probe)" --output-format stream-json --verbose > skill.jsonl
test "$?" -eq 0
```

Success means the CLI accepts the pattern syntax even if the named skill is unavailable. If the CLI rejects the syntax, remove generated skill patterns from `build_claude_args`, retain the prompt skill section, add a test asserting the degradation, and log one warning per task with selected skills.

- [ ] **Step 4: Run runner tests after any compatibility adjustment**

```bash
cd src-tauri && cargo test claude::runner::tests --lib
```

Expected: runner tests pass under the behavior actually supported by the installed CLI.

- [ ] **Step 5: Record and commit the spike result**

Append exact version, commands, exit codes, and selected behavior under `## CLI Spike Results` at the end of this plan, then commit:

```bash
git add docs/superpowers/plans/2026-08-12-agent-flows-m1.md src-tauri/src/claude/runner.rs
git commit -m "test: verify flow agent cli compatibility"
```

### Task 6: Minimal Flow-agent library and role promotion UI

**Files:**
- Create: `client/src/features/flows/AgentLibraryPanel.jsx`
- Create: `client/src/features/flows/__tests__/AgentLibraryPanel.test.jsx`
- Modify: `client/src/features/roles/RolesModal.jsx`
- Create: `client/src/features/roles/__tests__/RolesModalFlowAgents.test.jsx`
- Modify: `client/src/i18n/locales/en.js`

**Interfaces:**
- Consumes: Flow-agent client API, `api.listCustomSkills`, `api.listMcpServers`, `api.listAgents`, and `useModels`.
- Produces: `AgentLibraryPanel({ projectId, promotedAgentId, onPromotionHandled })` for reuse by the M4 Flows view.

- [ ] **Step 1: Write failing component tests**

Cover real user behavior with mocked API boundaries:

```jsx
it('creates a project Flow agent with selected skills and parsed MCP JSON', async () => {
  render(<AgentLibraryPanel projectId={7} />);
  await user.click(await screen.findByRole('button', { name: /new flow agent/i }));
  await user.type(screen.getByLabelText(/name/i), 'Reviewer');
  await user.click(screen.getByRole('checkbox', { name: /security-review/i }));
  await user.clear(screen.getByLabelText(/additional mcp servers/i));
  await user.type(screen.getByLabelText(/additional mcp servers/i), '{"gitlab":{"command":"gitlab-mcp"}}');
  await user.click(screen.getByRole('button', { name: /^create$/i }));
  expect(api.createFlowAgent).toHaveBeenCalledWith(expect.objectContaining({
    projectId: 7,
    name: 'Reviewer',
    skills: ['security-review'],
    mcpServers: { gitlab: { command: 'gitlab-mcp' } },
  }));
});

it('promotes a role and switches to the Flow agents tab', async () => {
  render(<RolesModal projectId={7} projectName="Board" onClose={() => {}} />);
  await user.click(await screen.findByRole('button', { name: /promote developer to flow agent/i }));
  expect(api.promoteRoleToAgent).toHaveBeenCalledWith(3, 7);
  expect(await screen.findByRole('heading', { name: /flow agents/i })).toBeInTheDocument();
});
```

Also test edit, delete confirmation, invalid MCP JSON blocking save, importing a Claude Manager agent into draft fields, and memory editing.

- [ ] **Step 2: Run the component tests and verify RED**

```bash
cd client && pnpm exec vitest run src/features/flows/__tests__/AgentLibraryPanel.test.jsx src/features/roles/__tests__/RolesModalFlowAgents.test.jsx
```

Expected: imports fail because the panel and promotion UI do not exist.

- [ ] **Step 3: Implement the controlled Flow-agent form**

Build `AgentLibraryPanel` with list, create, edit, and delete states. Load skills, MCP summaries, and importable Claude agents once on mount with `Promise.all`; use `useModels()` for the model select. Keep form values controlled with `useState`, replace arrays immutably, reset draft state on cancel, and display backend errors inline.

Use this state and loading boundary:

```jsx
const [agents, setAgents] = useState([]);
const [draft, setDraft] = useState(null);
const [deletingId, setDeletingId] = useState(null);
const [skills, setSkills] = useState([]);
const [mcpServers, setMcpServers] = useState([]);
const [importableAgents, setImportableAgents] = useState([]);
const [error, setError] = useState('');
const { models } = useModels();

const reload = useCallback(async () => {
  setAgents((await api.listFlowAgents(projectId)) || []);
}, [projectId]);

useEffect(() => {
  let active = true;
  Promise.all([reload(), api.listCustomSkills(), api.listMcpServers(), api.listAgents()])
    .then(([, nextSkills, nextServers, nextImports]) => {
      if (!active) return;
      setSkills(nextSkills || []);
      setMcpServers(nextServers || []);
      setImportableAgents(nextImports || []);
    })
    .catch((cause) => active && setError(String(cause)));
  return () => { active = false; };
}, [reload]);
```

The submitted shape is exact:

```javascript
{
  projectId,
  name: name.trim(),
  description: description.trim(),
  color,
  avatarSeed: avatarSeed.trim(),
  prompt: prompt.trim(),
  model,
  thinkingEffort,
  permissionMode,
  allowedTools: allowedTools.trim(),
  skills,
  mcpServers: JSON.parse(mcpServersText || '{}'),
  memory,
}
```

Present `inherit`, `auto-accept`, `allow-tools`, and `default` permission choices. Show the allowed-tools input only for `allow-tools`. Show MCP list results as reference chips and keep the JSON textarea as the authoritative config because `list_mcp_servers` does not expose a lossless configuration object.

- [ ] **Step 4: Add the Roles modal tabs and promotion action**

Add `Roles` and `Flow agents` tabs to `RolesModal`. Keep the current Roles markup in the Roles tab. Add a labelled promotion button to each `RoleItem`; on success, switch tabs and pass the new ID to `AgentLibraryPanel` so the promoted row is highlighted. Do not change or delete the source role.

Add English strings for “Flow agents,” “Promote to Flow Agent,” empty state, validation errors, permissions, skills, MCP servers, and memory.

- [ ] **Step 5: Verify component tests, lint, and build**

```bash
cd client && pnpm exec vitest run src/features/flows/__tests__/AgentLibraryPanel.test.jsx src/features/roles/__tests__/RolesModalFlowAgents.test.jsx
cd .. && pnpm lint && pnpm build
```

Expected: focused tests pass, ESLint exits zero, and Vite produces a production bundle.

- [ ] **Step 6: Commit Task 6**

```bash
git add client/src/features/flows/AgentLibraryPanel.jsx client/src/features/flows/__tests__/AgentLibraryPanel.test.jsx client/src/features/roles/RolesModal.jsx client/src/features/roles/__tests__/RolesModalFlowAgents.test.jsx client/src/i18n/locales/en.js
git commit -m "feat: manage flow agents from roles"
```

### Task 7: Milestone regression verification

**Files:**
- Modify only for failures caused by M1: files already owned by Tasks 1–6.

**Interfaces:**
- Verifies the complete M1 boundary before M2 changes worktrees, sessions, and queue behavior.

- [ ] **Step 1: Run formatting checks**

```bash
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
pnpm format:check
```

Expected: both commands exit zero.

- [ ] **Step 2: Run the full frontend suite**

```bash
pnpm test
```

Expected: all frontend test files pass with zero failures.

- [ ] **Step 3: Run the full Rust suite with local process and port permissions**

```bash
cd src-tauri && cargo test
```

Expected: all non-ignored Rust tests pass; environment-dependent tests remain explicitly ignored.

- [ ] **Step 4: Run lint and production build**

```bash
pnpm lint
pnpm build
```

Expected: lint and the Vite production build exit zero.

- [ ] **Step 5: Inspect the final diff and commit verification-only fixes**

```bash
git status --short
git diff --check
git log --oneline -8
```

If verification required source changes, rerun the specific red-green cycle, stage only those files, and commit them as `fix: close agent flows m1 regressions`. If no source changes were needed, leave the milestone at the Task 6 commit.

## CLI Spike Results

Run on 2026-08-12 with Claude Code `2.1.222`.

- `claude -p --help` exited `0` and documents both `--resume [value]` and `--allowedTools, --allowed-tools <tools...>`.
- `claude -p "Reply with exactly FLOW_PROBE_ONE" --output-format stream-json --verbose` reached the model-call boundary but exited `1` with `Not logged in · Please run /login`. It still emitted a session ID.
- `claude -p "Reply with exactly FLOW_PROBE_TWO" --resume "<emitted-session-id>" --output-format stream-json --verbose` accepted the explicit resume syntax and exited `1` with `No conversation found with session ID` because the unauthenticated first call could not create a resumable conversation.
- `claude -p "Reply with exactly FLOW_SKILL_PROBE" --allowedTools "Skill(nonexistent-probe)" --output-format stream-json --verbose` accepted the `Skill(...)` pattern and reached authentication, then exited `1` with `Not logged in · Please run /login`.

Selected behavior: retain explicit value-bearing `--resume` and generated `Skill(<name>)` allow-tool patterns. The installed parser accepts both forms. An authenticated end-to-end response/resume check remains unavailable on this machine until `claude /login` is completed.
