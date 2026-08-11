# Agent Flows Milestone 3 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let reviewer nodes approve work, request bounded automatic revisions, or raise a human blocker through the Claude Board MCP channel.

**Architecture:** A new MCP `submit_review` tool posts to an authenticated local HTTP route. `services::flows` validates reviewer ownership and maps verdicts to existing task revision/blocker machinery. The existing task command revision implementation becomes a reusable inner function so desktop and reviewer paths share behavior.

**Tech Stack:** Rust/axum, Tauri, existing blocker and task revision services, Node MCP sidecar bundle.

### Task 1: Reviewer prompt and verdict model

**Files:**
- Modify: `src-tauri/src/claude/prompt.rs`
- Modify: `src-tauri/src/services/flows.rs`
- Modify: `src-tauri/src/db/flows.rs`

- [ ] Write RED prompt tests proving review nodes receive upstream titles, branches, commits, summaries, Git inspection instructions, reviewer task ID, and `submit_review` usage while work-node prompts remain unchanged.
- [ ] Add strict `ReviewVerdict` parsing for `approve`, `request_changes`, and `blocker`, with target task required only for change requests.
- [ ] Run focused tests; commit `feat: build reviewer task prompts`.

### Task 2: Shared request-changes implementation

**Files:**
- Modify: `src-tauri/src/commands/tasks.rs`
- Modify: `src-tauri/src/services/flows.rs`

- [ ] Write RED regression tests around the current desktop `request_changes` command.
- [ ] Extract `request_changes_inner(db, app, task_id, feedback, mcp_port)` with no behavior change and leave the Tauri command as a thin wrapper.
- [ ] Write RED flow tests for target revision creation, target backlog/reset state, reviewer backlog reset, persistent agent session retention, and unknown/non-upstream target rejection.
- [ ] Implement request-changes mapping and requeue through the existing scheduler.
- [ ] Run task-command and flow-service tests; commit `feat: add reviewer revision loop`.

### Task 3: Revision cap and blocker escalation

**Files:**
- Modify: `src-tauri/src/services/flows.rs`
- Modify: `src-tauri/src/services/blockers.rs` only if a reusable inner helper is required.

- [ ] Write RED tests showing a request below `max_auto_revisions` loops and one at the cap creates exactly one open human blocker without another revision.
- [ ] Write RED tests for explicit blocker verdict and idempotent duplicate verdict submission.
- [ ] Reuse the ordinary blocker record/resume path; include reviewer feedback and target identity in the blocker.
- [ ] Run focused tests; commit `feat: cap automatic review revisions`.

### Task 4: HTTP and MCP transport

**Files:**
- Modify: `src-tauri/src/services/http_api.rs`
- Modify: `src-tauri/resources/mcp-server.js`
- Modify generated MCP bundle file(s) identified by `package.json` scripts.

- [ ] Write RED HTTP tests for payload compatibility, missing task, non-review task, invalid verdict, and valid approve/change/blocker requests.
- [ ] Add `POST /api/tasks/{id}/review`, route body to the same flow service, and preserve current local API authorization behavior.
- [ ] Add MCP schema/handler for `submit_review` and rebuild the checked-in sidecar bundle using the repository script.
- [ ] Verify the generated bundle contains the tool exactly once and run Rust HTTP tests; commit `feat: expose review verdict tool`.

## Milestone Verification

- [ ] `cd src-tauri && cargo test --lib`
- [ ] `cd client && pnpm exec vitest run`
- [ ] `cd client && pnpm exec eslint .`
- [ ] `cd client && pnpm build`
- [ ] Reviewer smoke fixture: approve, request changes, revision-cap blocker, answer/resume.

