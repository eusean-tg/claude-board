# Multi-repository parallel workflow

Claude Board should behave like one engineering organization coordinating many
repositories, not like several independent app instances sharing a database.

## Operating model

- Run one Board instance. It owns scheduling, task state, dependency edges, usage,
  branch/worktree inventory, and project memory.
- Give every project multiple repository roots. A task has exactly one writable
  target repository and may have any number of read-only reference repositories.
- Give every implementation task, process change, plan, or overarching initiative
  its own branch. Agents never implement directly on the base branch.
- Give every active task its own Git worktree. If isolation cannot be created, the
  task does not start; it never falls back to a shared checkout.
- Model cross-repository work as separate repository-scoped tasks connected by
  dependency edges. The dependency graph may span repositories, but a Git branch,
  worktree, or integration trunk never does.

## Recommended hierarchy

1. Create an initiative/plan that states the outcome, affected repositories,
   contracts, rollout order, and rollback conditions.
2. Split it into repository-scoped tasks. If a change touches three repositories,
   create at least three implementation tasks.
3. Add explicit dependency edges only for real delivery constraints. Independent
   tasks remain in the same execution wave and run concurrently.
4. Use one repository integration run for each repository represented in the graph.
   Cross-repository dependencies release the next repository's ready tasks after the
   upstream task is approved.
5. Finish with a merge session: review each repository integration branch, choose PR
   or guarded rebase, run repository tests, then record the rollout result in project
   memory.

## Branch and worktree rules

- Task branches are deterministic and collision-resistant:
  `<type>/task-<id>-<title-slug>`.
- Dependency runs use `trunk/<type>/<title-slug>` inside one repository only.
- The Branches view is the source of truth for active, removed, failed, PR-open, and
  rebased resources. Do not infer state from folders under `.worktrees`.
- A removed worktree remains in the ledger. Cleanup changes lifecycle state; it does
  not erase history.
- Never reuse one worktree for two active tasks, never let two tasks own one branch,
  and never allow an agent to check out another task's branch.

## Concurrency

Set the project limit to the maximum number of agents the machine and provider can
support. Then set repository limits according to test cost and conflict risk. `0`
inherits the project limit.

Good starting values:

- UI or documentation repository: 3-4 workers.
- Service repository with moderate tests: 2 workers.
- Migration, infrastructure, or lockfile-heavy repository: 1 worker.

The scheduler enforces both limits. A free project slot is not enough when that
task's repository has reached its own ceiling.

## Integration choices

### Create PR

Use this for shared, protected, or remotely reviewed base branches. The action pushes
the tracked branch and creates a provider-native pull/merge request. The resulting URL
and lifecycle state are stored in the branch ledger.

### Rebase into base

Use this for a deliberate local landing. Board rebases the tracked branch onto the
configured base branch in an isolated worktree, then fast-forwards the base branch.
It refuses dirty worktrees, missing branches, running tasks, and rebase conflicts.
Conflicts abort the rebase and leave the base branch untouched.

For a shared repository, prefer a PR. Use direct rebase only when the user performing
the merge owns the base branch and has confirmed the branch is ready.

## Agent handoff contract

Every completed task records a project-memory handoff containing:

- what changed and why;
- target repository and branch;
- commits and diff summary;
- tests run and their result;
- contracts or behavior downstream tasks must rely on;
- remaining risks, migrations, and rollout steps.

Repository-local `CLAUDE.md` or `AGENTS.md` remains the authority for local coding
rules. Project memory carries cross-task decisions and outcomes; it must not replace
repository instructions.

## Merge-session checklist

1. Freeze new tasks for the affected repository.
2. Confirm no tracked task is running and no worktree is dirty.
3. Review the Branches inventory for failed or untracked resources.
4. Land branches in dependency order, using PRs for review or guarded rebase for a
   direct local landing.
5. Run the repository's complete validation suite on the integrated base branch.
6. For cross-repository work, validate producers before consumers and deploy in the
   contract-compatible order described by the initiative.
7. Record the final result and any follow-up work in project memory.

## Recovery

- Isolation failure: fix the repository/worktree problem and restart the task. Do not
  bypass isolation.
- Rebase conflict: Board aborts and marks the ledger row failed. Resolve on a new
  dedicated conflict-resolution branch or use a PR.
- Stopped dependency run: preserve its trunk and membership until a person chooses to
  resolve or abandon it.
- Abandoned work: mark the run closed, retain the ledger history, and create a fresh
  branch for the replacement task.
