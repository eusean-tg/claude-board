# Agent Flows Milestone 2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Compile saved flow graphs into ordinary grouped tasks and execute them with one stable worktree and Claude session per agent per run, including conditional skip propagation and bounded durable memory.

**Architecture:** New `db::flows` owns definitions, run snapshots, node mappings, and sessions. `services::flows` validates graphs, compiles runs, propagates impossible branches, finalizes runs, and folds memory. Existing orchestration, queue, runner, and task-group mechanisms remain the execution substrate; every flow-only runner branch is gated by a successful task run-context lookup.

**Tech Stack:** Rust 2021, rusqlite, serde/serde_json, Tauri 2, Git worktrees, existing queue/orchestration services.

## Constraints

- Reject invalid, cyclic, inaccessible-agent, multi-root, and non-single-sink graphs before save and start.
- Snapshot graphs at run start; never read the mutable saved graph during execution.
- Create all node tasks and conditional dependencies, including permanently impossible nodes, as direct group members.
- Preserve non-flow runner and queue behavior byte-for-byte outside small gated call sites.
- Serialize only tasks sharing `(run_id, agent_id)`; tasks owned by different agents may run concurrently.
- Store every agent worktree under `.worktrees/flow-a{agent}-r{run}`, park it detached between tasks, and remove it only when the run ends or stops.
- Accept `done` and `skipped` as terminal group members; only `done` work is merged.
- Keep agent memory newest-first within an approximately 4,000-character bound.

### Task 1: Flow schema, database API, and migrations

**Files:**
- Create: `src-tauri/src/db/flows.rs`
- Modify: `src-tauri/src/db/mod.rs`
- Modify: `src-tauri/src/db/schema.rs`

**Interfaces:** `Flow`, `FlowInput`, `FlowRun`, `FlowRunNode`, `FlowAgentSession`, `FlowGraph`, `FlowNode`, `FlowEdge`, CRUD/query helpers, run-context lookup, session update/clear, and migration-idempotence coverage.

- [ ] Write RED tests for flow CRUD, JSON round-trip, immutable run snapshots, run-node lookup, unique agent sessions, and deletion/reference behavior.
- [ ] Add the four tables and indexes from the accepted design with guarded/idempotent migrations.
- [ ] Implement explicit JSON parsing errors and camelCase serialization.
- [ ] Run `cd src-tauri && cargo test db::flows::tests --lib` and migration tests; commit `feat: add flow execution storage`.

### Task 2: Graph validation and run compiler

**Files:**
- Create: `src-tauri/src/services/flows.rs`
- Modify: `src-tauri/src/services/mod.rs`
- Create: `src-tauri/src/commands/flows.rs`
- Modify: `src-tauri/src/commands/mod.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `client/src/lib/api.js`

**Interfaces:** `validate_graph`, `start_flow_run_in`, `finish_flow_run`, and Tauri commands `list_flows`, `get_flow`, `save_flow`, `delete_flow`, `validate_flow`, `start_flow_run`, `list_flow_runs`, `get_flow_run`, `stop_flow_run`.

- [ ] Write RED validation tests for duplicate/dangling IDs, inaccessible agents, invalid kinds/conditions, cycles, zero/multiple deliverable sinks, and valid conditional branches.
- [ ] Write RED compiler tests proving one task per node, node overrides over agent defaults, every dependency condition preserved, direct group membership includes failure branches, one session row per distinct agent, and graph snapshot immutability.
- [ ] Implement validation with topological traversal and deliverable-sink reachability.
- [ ] Compile through existing task/dependency/group/trunk helpers in a preparation transaction; start ready members only after persistence succeeds.
- [ ] Register commands, events, and desktop client API methods. Add safe browser fallbacks for read-only agent picker methods so the library does not crash outside Tauri.
- [ ] Run focused service/command tests; commit `feat: compile and start agent flows`.

### Task 3: Skipped terminal state and propagation

**Files:**
- Modify: `src-tauri/src/claude/state_machine.rs`
- Modify: `src-tauri/src/services/flows.rs`
- Modify: `src-tauri/src/services/queue.rs`
- Modify: `src-tauri/src/claude/runner.rs`
- Modify status presentation files found by `rg 'TaskStatus|blocked|done' client/src src-tauri/src` only where exhaustive mappings require it.

- [ ] Write RED state-machine tests for parsing/displaying `skipped` and rejecting transitions out of it.
- [ ] Write RED fixpoint tests for `on_failure` after success, `on_success`/`always` after permanent failure or skip, alternative incoming paths, and transitive impossible branches.
- [ ] Write RED group-completion test with `done + skipped` members.
- [ ] Implement `propagate_skips(group_id)` without changing dependency SQL and call it from completion, permanent failure, and polling cascades.
- [ ] Update group completion to accept `done || skipped` while merging only done tasks.
- [ ] Run state-machine, flow, queue, and runner suites; commit `feat: close impossible flow branches`.

### Task 4: Per-agent worktree and session lifecycle

**Files:**
- Modify: `src-tauri/src/claude/runner.rs`
- Modify: `src-tauri/src/services/queue.rs`
- Modify: `src-tauri/src/services/flows.rs`
- Modify: `src-tauri/src/db/flows.rs`

- [ ] Write RED temp-repo tests for worktree naming, creation from trunk, branch checkout, dirty tracked/untracked stash, detached parking, branch deletion, reuse across sequential tasks, and final removal/prune.
- [ ] Write RED tests for resume lookup, session record after lifecycle completion, and clear-on-resume-failure.
- [ ] Write RED queue tests proving same-agent exclusion uses live/starting process state and does not block different agents.
- [ ] Implement gated isolation dispatch and `resolve_resume_dir` fallback, lifecycle parking/session recording, and run cleanup.
- [ ] Build the busy `(run_id, agent_id)` set alongside the existing root-concurrency guard without consuming slots for skipped candidates.
- [ ] Run focused tests plus `cargo test claude::runner services::queue --lib`; commit `feat: persist agent sessions across flow tasks`.

### Task 5: Run finalization, stop, and memory foundation

**Files:**
- Modify: `src-tauri/src/services/flows.rs`
- Modify: `src-tauri/src/services/queue.rs`
- Modify: `src-tauri/src/claude/runner.rs`
- Modify: `src-tauri/src/db/flow_agents.rs`

- [ ] Write RED tests for completed/failed/stopped run status, idempotent finalization, worktree cleanup, dated memory folding, ignored empty summaries, agent ownership, and the 4,000-character cap.
- [ ] Finalize after ordinary group landing, emit `flow_run:updated`, clean worktrees, and fold summaries in node/run order.
- [ ] Stop live members through existing runner controls, retain history, mark stopped, and clean agent worktrees.
- [ ] Run all Rust tests and frontend regression tests; commit `feat: finalize flow runs and memory`.

## Milestone Verification

- [ ] `cd src-tauri && cargo test --lib`
- [ ] `cd client && pnpm exec vitest run`
- [ ] `cd client && pnpm exec eslint .`
- [ ] `cd client && pnpm build`
- [ ] Headless smoke test: save and start a three-node flow; confirm grouped tasks, conditional skip closure, session reuse record, and trunk completion.

