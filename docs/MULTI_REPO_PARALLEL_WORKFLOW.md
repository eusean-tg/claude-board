# Multi-repository parallel workflow

Claude Board should behave like one engineering organization coordinating many
repositories, not like several independent app instances sharing a database.

## Operating model

- Run one Board instance. It owns scheduling, task state, dependency edges, usage,
  branch/worktree inventory, and project memory.
- Give every project multiple repository roots. A task owns an ordered set of one
  or more writable target repositories and may also have read-only references.
- Give every implementation task, process change, plan, or overarching initiative
  its own branch. Agents never implement directly on the base branch.
- Give every active task one branch/worktree in every writable target repository.
  The coordinating agent starts in the first target and receives the other isolated
  worktrees as additional writable directories. If any unit cannot be isolated, the
  whole task refuses to start.
- Split tasks by job/outcome, not repository. “Add reactions to DMs” is one task
  spanning frontend, backend, and network services when those edits deliver one
  cohesive feature.

## Recommended hierarchy

1. Create an initiative/plan that states the outcome, affected repositories,
   contracts, rollout order, and rollback conditions.
2. Split it into independently understandable jobs. Assign every repository a job
   needs to that task's writable target set.
3. Add explicit dependency edges only for real delivery constraints. Independent
   tasks remain in the same execution wave and run concurrently.
4. Each task keeps repository-specific Git units beneath its shared task ID. Other
   tasks depend on the shared job, not on an incidental repository event.
5. Finish with a merge session: review each repository integration branch, choose PR
   or guarded rebase, run repository tests, then record the rollout result in project
   memory.

## Branch and worktree rules

- Task branches are deterministic and collision-resistant:
  `<type>/task-<id>-<title-slug>`. The same task branch name is used in every target
  repository, while each branch/worktree remains a separately tracked Git resource.
- Dependency runs use `trunk/<type>/<title-slug>` inside one repository only.
- The Branches view is the source of truth for active, removed, failed, PR-open, and
  rebased resources. Do not infer state from folders under `.worktrees`.
- A removed worktree remains in the ledger. Cleanup changes lifecycle state; it does
  not erase history.
- Never reuse one worktree for two active tasks, never let two tasks own one branch,
  and never treat a logical task as a single cross-repository Git branch.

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

Use this for shared, protected, or remotely reviewed base branches. The task action
pushes every repository branch and creates one provider-native pull/merge request per
repository. Each URL and lifecycle result is stored separately under the shared task.

### Rebase into base

Use this for a deliberate local landing. Board first preflights every repository. If
one branch, base, checkout, or worktree is not ready, no repository is changed. It
then rebases each task branch in an isolated worktree and fast-forwards that
repository's configured base branch, returning a per-repository result.

Git cannot provide an atomic transaction across unrelated repositories. The
preflight prevents known partial landings, but a later rebase conflict or an external
base-branch change can still leave earlier repositories integrated. Board preserves
and reports every repository result so the merge session can finish or revert the
change set deliberately.

For a shared repository, prefer a PR. Use direct rebase only when the user performing
the merge owns the base branch and has confirmed the branch is ready.

## Agent handoff contract

Every completed task records a project-memory handoff containing:

- what changed and why;
- every target repository and branch;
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
