# Agent Flows Milestones 5–6 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Generate editable flow proposals from a prompt and finish durable memory viewing, editing, clearing, and cross-run injection.

**Architecture:** Planning factors its current JSON extraction and process streaming into reusable helpers. Flow planning supplies the agent/skill/MCP roster and a strict graph schema, then parses either existing-agent references or new-agent proposals. Approval materializes missing agents and saves the edited graph; it starts only when explicitly requested. Memory remains mechanical and bounded.

**Tech Stack:** Rust/Tauri planning process, serde_json, React 19, existing PlanLogFeed and planning events.

### Task 1: Shared planning extraction and stream helpers

**Files:**
- Modify: `src-tauri/src/commands/planning.rs`

- [ ] Lock existing task-planning parser behavior with RED/characterization fixtures for fenced, unfenced, prose-wrapped, and malformed JSON.
- [ ] Extract JSON candidate selection and the spawn/stream loop without changing task-planning events or results.
- [ ] Run all planning tests; commit `refactor: share planning stream helpers`.

### Task 2: Flow planning prompt and parser

**Files:**
- Modify: `src-tauri/src/commands/planning.rs`
- Modify: `src-tauri/src/commands/claude_manager.rs` only to expose existing read helpers if needed.

- [ ] Write RED parser fixtures for fenced/unfenced graph JSON, existing agents by ID/reference, proposed agents, duplicate references, inaccessible agents, bad kinds/conditions, dangling edges, and garbage.
- [ ] Write RED prompt tests for existing-agent reuse guidance, skill/MCP roster, single-repository constraint, node/edge schema, and explicit no-run-on-approval semantics.
- [ ] Implement `start_flow_planning` using the shared stream helper and `mode: "flow"` events.
- [ ] Return a normalized editable proposal with validation warnings separated from errors.
- [ ] Run focused tests; commit `feat: generate agent flow proposals`.

### Task 3: Approval materialization and commands

**Files:**
- Modify: `src-tauri/src/commands/planning.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `client/src/lib/api.js`

- [ ] Write RED tests that approval reuses referenced agents, creates proposed agents once, rewrites node refs to IDs, saves the graph, does not run by default, and runs only with `start_now=true`.
- [ ] Make approval atomic enough to avoid a partially saved graph; cleanly report duplicate-agent conflicts.
- [ ] Register Tauri commands and desktop API methods.
- [ ] Run planning/flow tests; commit `feat: approve and materialize flow plans`.

### Task 4: Prompt-to-flow panel

**Files:**
- Create: `client/src/features/flows/PromptToFlowPanel.jsx`
- Modify: `client/src/features/flows/FlowsView.jsx`
- Modify: `client/src/i18n/locales/en.js`
- Add component tests.

- [ ] Write RED tests for prompt submission, streaming logs, cancellation/error state, proposal loading into the editable canvas, save-only approval, and explicit start-now approval.
- [ ] Reuse `PlanLogFeed`; preserve the proposed graph in local canvas state until the user saves or discards it.
- [ ] Run focused tests; commit `feat: add prompt to flow experience`.

### Task 5: Memory polish and cross-run verification

**Files:**
- Modify: `client/src/features/flows/AgentLibraryPanel.jsx`
- Modify: `src-tauri/src/services/flows.rs`
- Modify/add tests in both areas.

- [ ] Write RED UI tests for viewing, editing, saving, and clearing memory without losing other agent settings.
- [ ] Write RED integration test proving run one’s summaries are folded and run two’s first agent prompt contains them.
- [ ] Confirm newest summaries survive the cap and malicious/empty summaries cannot break prompt section boundaries.
- [ ] Implement memory controls and sanitization while retaining mechanical synthesis.
- [ ] Run focused tests; commit `feat: finish durable flow agent memory`.

## Final Verification and Delivery

- [ ] `cd src-tauri && cargo fmt --check`
- [ ] `cd src-tauri && cargo test --lib`
- [ ] `cd client && pnpm exec vitest run`
- [ ] `cd client && pnpm exec eslint .`
- [ ] `cd client && pnpm build`
- [ ] Run changed-file formatting checks and distinguish pre-existing repository formatting failures from new ones.
- [ ] Execute headless fixtures for flow compilation, reviewer loops, skip closure, sessions/worktrees, prompt approval, and memory.
- [ ] Run desktop UI smoke tests for the Flows tab and reported New-button bug.
- [ ] Request code review, address verified findings, rerun the complete suite, merge into `feature/agent-view`, restart `pnpm tauri:dev`, and confirm the updated app is visible.

