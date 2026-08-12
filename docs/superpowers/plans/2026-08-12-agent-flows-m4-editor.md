# Agent Flows Milestone 4 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Apply frontend-design guidance for the canvas and editor surfaces. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a clear project-level Flows tab where users can create Flow agents, hand-build and edit graphs, start runs, and observe live node status.

**Architecture:** `FlowsView` owns saved-flow/run selection. `FlowCanvas` uses controlled `@xyflow/react` nodes/edges and stable module-level node types. Pure graph conversion/layout/validation lives in `lib/flowGraph.js`. Side drawers edit selected nodes and edges; the existing agent library becomes a resilient embedded panel.

**Tech Stack:** React 19, `@xyflow/react`, Vitest/Testing Library, Tailwind CSS, Tauri events.

## Visual Direction

- Treat the canvas as an operator workbench: dark neutral field, compact left library, spacious graph, right properties drawer, and one high-contrast Run action.
- Make Work and Review nodes visibly distinct without novelty gradients; use the agent’s color/avatar and a small state ring.
- Keep desktop density high but preserve readable 14px controls, keyboard focus, empty/error states, and narrow-window fallback.

### Task 1: Install React Flow and pure graph library

**Files:**
- Modify: `client/package.json`
- Modify: `pnpm-lock.yaml`
- Create: `client/src/features/flows/lib/flowGraph.js`
- Create: `client/src/features/flows/lib/__tests__/flowGraph.test.js`

- [ ] Add `@xyflow/react` with pnpm.
- [ ] Write RED tests for graph-to-canvas/canvas-to-graph round trips, viewport persistence, condition mapping, deterministic wave layout, cycle/dangling/duplicate/sink validation, and run-status overlay mapping.
- [ ] Implement pure converters with no React dependency beyond exported constants.
- [ ] Run the focused Vitest file; commit `feat: add flow graph mapping`.

### Task 2: Canvas nodes, edges, and properties

**Files:**
- Create: `client/src/features/flows/AgentNode.jsx`
- Create: `client/src/features/flows/FlowCanvas.jsx`
- Create: `client/src/features/flows/EdgeConditionPopover.jsx`
- Create: `client/src/features/flows/FlowPropertiesPanel.jsx`
- Create tests under `client/src/features/flows/__tests__/`.

- [ ] Write RED component tests for custom handles, selecting nodes/edges, connecting with default `on_success`, editing all four conditions, deleting elements, updating node kind/agent/title/criteria, and keyboard-accessible controls.
- [ ] Implement a controlled React Flow canvas with stable module-level `nodeTypes`, `useNodesState`, `useEdgesState`, `addEdge`, `Background`, `Controls`, `MiniMap`, fit-view, and persisted `toObject()` viewport.
- [ ] Render agent avatar/model/kind/live state and a clear missing-agent state.
- [ ] Run focused tests; commit `feat: build visual flow canvas`.

### Task 3: Flows tab, CRUD, and agent-library bug fix

**Files:**
- Create: `client/src/features/flows/FlowsView.jsx`
- Modify: `client/src/features/flows/AgentLibraryPanel.jsx`
- Modify: `client/src/features/flows/__tests__/AgentLibraryPanel.test.jsx`
- Modify: `client/src/features/board/Board.jsx`
- Modify: `client/src/i18n/locales/en.js`
- Modify: `client/src/lib/api.js`

- [ ] Write RED tests reproducing the reported New-button failure when optional Claude-manager APIs are absent or return malformed values.
- [ ] Normalize picker results to arrays and make optional desktop-only discovery calls non-fatal; ensure New always opens the form.
- [ ] Write RED FlowsView tests for the visible project tab, empty state, new/save/update/delete flow, graph validation feedback, and explicit start.
- [ ] Add the lazy-loaded Flows tab to Board navigation and all English copy.
- [ ] Keep flow mutation APIs desktop-only but expose safe no-op/discovery fallbacks for browser development.
- [ ] Run focused and full frontend tests; commit `feat: add agent flows editor tab`.

### Task 4: Live run overlay and task-log navigation

**Files:**
- Create: `client/src/features/flows/FlowRunOverlay.jsx`
- Modify: `client/src/features/flows/FlowsView.jsx`
- Modify: `client/src/features/flows/FlowCanvas.jsx`
- Add component tests.

- [ ] Write RED tests for initial run-node mapping, `task:updated` and `flow_run:updated` event updates, skipped/blocked/running/done colors, event cleanup, and node click-through.
- [ ] Subscribe through the existing Tauri event wrapper; never mutate the saved graph from live state.
- [ ] Route node clicks through Board’s existing task-detail callback.
- [ ] Run tests and production build; commit `feat: show live flow run state`.

## Milestone Verification

- [ ] `cd client && pnpm exec vitest run`
- [ ] `cd client && pnpm exec eslint .`
- [ ] `cd client && pnpm build`
- [ ] `cd src-tauri && cargo test --lib`
- [ ] Desktop smoke test: open Flows tab, create three nodes, connect/edit conditions, save, run, observe state, open task logs.
- [ ] Browser development smoke test: opening Flow agents and pressing New produces the editor instead of an ErrorBoundary.

