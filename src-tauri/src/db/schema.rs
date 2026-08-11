use rusqlite::{params, Connection};

pub fn create_tables(conn: &Connection) {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS projects (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL, slug TEXT NOT NULL UNIQUE, working_dir TEXT NOT NULL,
            icon TEXT DEFAULT 'marble', icon_seed TEXT DEFAULT '',
            permission_mode TEXT DEFAULT 'auto-accept', allowed_tools TEXT DEFAULT '',
            auto_queue INTEGER DEFAULT 0, max_concurrent INTEGER DEFAULT 1,
            auto_branch INTEGER DEFAULT 1, auto_pr INTEGER DEFAULT 0, auto_push INTEGER DEFAULT 0, auto_merge INTEGER DEFAULT 0, pr_base_branch TEXT DEFAULT 'main',
            project_key TEXT DEFAULT '', task_counter INTEGER DEFAULT 1000,
            task_timeout_minutes INTEGER DEFAULT 0,
            max_retries INTEGER DEFAULT 0, auto_test INTEGER DEFAULT 0, test_prompt TEXT DEFAULT '',
            github_repo TEXT DEFAULT '', github_sync_enabled INTEGER DEFAULT 0,
            max_auto_revisions INTEGER DEFAULT 0, retry_base_delay_secs INTEGER DEFAULT 0, retry_max_delay_secs INTEGER DEFAULT 0,
            auto_test_model TEXT DEFAULT '',
            -- Model and thinking effort for tasks that resolve a stopped run's
            -- merge conflict. Empty means the default: Opus at high effort.
            resolve_model TEXT DEFAULT '', resolve_effort TEXT DEFAULT '',
            circuit_breaker_threshold INTEGER DEFAULT 0,
            circuit_breaker_active INTEGER DEFAULT 0, consecutive_failures INTEGER DEFAULT 0,
            require_approval INTEGER DEFAULT 0, gsd_enabled INTEGER DEFAULT 0,
            shared_artifact_tag TEXT DEFAULT '',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL, title TEXT NOT NULL, description TEXT DEFAULT '',
            -- Unconstrained on purpose: the legal values and the legal transitions
            -- between them live in claude::state_machine, and a CHECK here is a
            -- second list that silently rejects statuses the app already uses.
            status TEXT DEFAULT 'backlog',
            priority INTEGER DEFAULT 0,
            task_type TEXT DEFAULT 'feature' CHECK(task_type IN ('feature','bugfix','refactor','docs','test','chore')),
            acceptance_criteria TEXT DEFAULT '', model TEXT DEFAULT 'sonnet', thinking_effort TEXT DEFAULT 'medium',
            sort_order INTEGER DEFAULT 0, queue_position INTEGER DEFAULT 0,
            branch_name TEXT, claude_session_id TEXT,
            input_tokens INTEGER DEFAULT 0, output_tokens INTEGER DEFAULT 0,
            cache_read_tokens INTEGER DEFAULT 0, cache_creation_tokens INTEGER DEFAULT 0,
            total_cost REAL DEFAULT 0, num_turns INTEGER DEFAULT 0, rate_limit_hits INTEGER DEFAULT 0,
            revision_count INTEGER DEFAULT 0, model_used TEXT,
            started_at DATETIME, completed_at DATETIME,
            work_duration_ms INTEGER DEFAULT 0, last_resumed_at DATETIME,
            commits TEXT DEFAULT '[]', pr_url TEXT, diff_stat TEXT,
            role_id INTEGER, agent_id INTEGER, task_key TEXT DEFAULT '', primary_root_id INTEGER,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS project_roots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            path TEXT NOT NULL,
            label TEXT DEFAULT '',
            is_primary INTEGER DEFAULT 0,
            access_mode TEXT DEFAULT 'write' CHECK(access_mode IN ('read','write')),
            -- Zero inherits the project-wide concurrency ceiling.
            max_concurrent INTEGER DEFAULT 0,
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            UNIQUE(project_id, path)
        );

        CREATE TABLE IF NOT EXISTS task_roots (
            task_id INTEGER NOT NULL,
            root_id INTEGER NOT NULL,
            role TEXT NOT NULL DEFAULT 'reference' CHECK(role IN ('primary','reference')),
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            PRIMARY KEY (task_id, root_id),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            FOREIGN KEY (root_id) REFERENCES project_roots(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS task_repo_targets (
            task_id INTEGER NOT NULL,
            root_id INTEGER NOT NULL,
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            PRIMARY KEY (task_id, root_id),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            FOREIGN KEY (root_id) REFERENCES project_roots(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS project_memory_entries (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            root_id INTEGER,
            task_id INTEGER,
            kind TEXT NOT NULL DEFAULT 'completion',
            title TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            details TEXT DEFAULT '{}',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            FOREIGN KEY (root_id) REFERENCES project_roots(id) ON DELETE SET NULL,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_project_roots_project ON project_roots(project_id, sort_order);
        CREATE INDEX IF NOT EXISTS idx_task_repo_targets_task ON task_repo_targets(task_id, sort_order);
        CREATE INDEX IF NOT EXISTS idx_project_memory_project ON project_memory_entries(project_id, created_at DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_project_memory_task_completion
            ON project_memory_entries(task_id, kind) WHERE task_id IS NOT NULL AND kind='completion';

        CREATE TABLE IF NOT EXISTS orchestrator_threads (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            parent_thread_id INTEGER,
            forked_from_message_id INTEGER,
            kind TEXT NOT NULL DEFAULT 'main',
            title TEXT NOT NULL DEFAULT 'Team Lead',
            provider TEXT NOT NULL DEFAULT 'claude',
            model TEXT NOT NULL DEFAULT 'sonnet',
            effort TEXT NOT NULL DEFAULT 'high',
            speed TEXT NOT NULL DEFAULT 'standard',
            status TEXT NOT NULL DEFAULT 'idle',
            session_id TEXT,
            resolved_model TEXT,
            context_summary TEXT NOT NULL DEFAULT '',
            merge_summary TEXT NOT NULL DEFAULT '',
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            total_cost REAL NOT NULL DEFAULT 0,
            last_error TEXT,
            is_primary INTEGER NOT NULL DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            FOREIGN KEY (parent_thread_id) REFERENCES orchestrator_threads(id) ON DELETE SET NULL,
            FOREIGN KEY (forked_from_message_id) REFERENCES orchestrator_messages(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS orchestrator_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id INTEGER NOT NULL,
            role TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            message_kind TEXT NOT NULL DEFAULT 'message',
            metadata TEXT NOT NULL DEFAULT '{}',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (thread_id) REFERENCES orchestrator_threads(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_orchestrator_threads_project
            ON orchestrator_threads(project_id, is_primary DESC, updated_at DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_orchestrator_primary_thread
            ON orchestrator_threads(project_id) WHERE is_primary=1;
        CREATE INDEX IF NOT EXISTS idx_orchestrator_messages_thread
            ON orchestrator_messages(thread_id, id);

        CREATE TABLE IF NOT EXISTS task_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT, task_id INTEGER NOT NULL, message TEXT NOT NULL,
            log_type TEXT DEFAULT 'info' CHECK(log_type IN ('info','error','success','claude','tool','tool_result','system')),
            meta TEXT,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS task_revisions (
            id INTEGER PRIMARY KEY AUTOINCREMENT, task_id INTEGER NOT NULL,
            revision_number INTEGER NOT NULL, feedback TEXT NOT NULL,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS claude_limits (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            rate_limit_type TEXT, status TEXT, resets_at INTEGER,
            overage_status TEXT, is_using_overage INTEGER DEFAULT 0,
            last_model TEXT, last_cost_usd REAL DEFAULT 0,
            context_window INTEGER DEFAULT 0, max_output_tokens INTEGER DEFAULT 0,
            updated_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        CREATE TABLE IF NOT EXISTS activity_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER NOT NULL,
            task_id INTEGER, event_type TEXT NOT NULL, message TEXT NOT NULL, metadata TEXT DEFAULT '{}',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS context_snippets (
            id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER NOT NULL,
            title TEXT NOT NULL, content TEXT NOT NULL, enabled INTEGER DEFAULT 1,
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS task_attachments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL, filename TEXT NOT NULL, original_name TEXT NOT NULL,
            mime_type TEXT, size INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS prompt_templates (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL, name TEXT NOT NULL, description TEXT,
            template TEXT NOT NULL, variables TEXT,
            task_type TEXT DEFAULT 'feature', model TEXT DEFAULT 'sonnet', thinking_effort TEXT DEFAULT 'medium',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS roles (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER, name TEXT NOT NULL, description TEXT DEFAULT '',
            prompt TEXT DEFAULT '', color TEXT DEFAULT '#6B7280',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS webhooks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL, name TEXT NOT NULL, url TEXT NOT NULL,
            platform TEXT DEFAULT 'custom' CHECK(platform IN ('slack','discord','teams','custom')),
            events TEXT DEFAULT '[]', enabled INTEGER DEFAULT 1,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS auth_config (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            api_key_hash TEXT, enabled INTEGER DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS task_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL,
            event_type TEXT NOT NULL,
            event_data TEXT NOT NULL DEFAULT '{}',
            timestamp_ms INTEGER NOT NULL,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS task_dependencies (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL,
            depends_on_id INTEGER NOT NULL,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            FOREIGN KEY (depends_on_id) REFERENCES tasks(id) ON DELETE CASCADE,
            UNIQUE(task_id, depends_on_id)
        );

        CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL DEFAULT '',
            updated_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        CREATE TABLE IF NOT EXISTS custom_models (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            model_id TEXT NOT NULL UNIQUE,
            label TEXT NOT NULL,
            color TEXT,
            input_cost_per_mtok REAL,
            output_cost_per_mtok REAL,
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        CREATE TABLE IF NOT EXISTS upstream_models (
            model_id TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            color TEXT,
            input_cost_per_mtok REAL,
            output_cost_per_mtok REAL,
            sort_order INTEGER DEFAULT 0,
            synced_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        CREATE TABLE IF NOT EXISTS model_tombstones (
            model_id TEXT PRIMARY KEY,
            created_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        CREATE TABLE IF NOT EXISTS scans (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            scan_type TEXT DEFAULT 'full',
            content TEXT NOT NULL,
            summary TEXT,
            tech_stack TEXT,
            file_count INTEGER DEFAULT 0,
            line_count INTEGER DEFAULT 0,
            languages TEXT,
            project_types TEXT,
            created_at TEXT DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS artifacts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            -- Filename inside the artifact root. Generated from the title, never
            -- taken from input.
            stored_name TEXT NOT NULL,
            -- Given by whoever saved the document, not guessed from its prose.
            title TEXT,
            kind TEXT DEFAULT 'other',
            -- JSON array, matching how tasks.tags is stored so TagList renders both.
            tags TEXT DEFAULT '[]',
            -- Derived from content: a display convenience, not identity.
            preview TEXT DEFAULT '',
            size INTEGER DEFAULT 0,
            -- Provenance only, and nullable: documents saved explicitly have no
            -- repository path. Carries the old source_rel_path for rows that
            -- predate explicit saves.
            origin TEXT,
            origin_task_id INTEGER,
            last_task_id INTEGER,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            -- SET NULL, not CASCADE: deleting a task must not delete the document
            -- it produced. The document is the point.
            FOREIGN KEY (origin_task_id) REFERENCES tasks(id) ON DELETE SET NULL,
            FOREIGN KEY (last_task_id) REFERENCES tasks(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS task_artifact_refs (
            task_id INTEGER NOT NULL,
            artifact_id INTEGER NOT NULL,
            -- What the reference is for: reading context, tracking progress, or
            -- the subject of a blocker. Open-ended on purpose; a new role needs
            -- no migration.
            role TEXT NOT NULL DEFAULT 'reference',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            -- role is part of the key, so one task can both read a document for
            -- context and track progress against it.
            PRIMARY KEY (task_id, artifact_id, role),
            -- CASCADE on both sides, unlike the authorship columns above: a
            -- reference is a statement about a pair, so it stops meaning anything
            -- when either end goes. Authorship is a historical fact and survives.
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE
        );

        -- A question an agent stopped to ask, and the answer it got.
        CREATE TABLE IF NOT EXISTS task_blockers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('single_choice','multi_choice','free_text')),
            -- Short chip above the question, the way Claude Code heads a prompt.
            header TEXT DEFAULT '',
            question TEXT NOT NULL,
            -- What the agent had established before it got stuck.
            context TEXT DEFAULT '',
            -- The document under discussion, when the question is about one.
            artifact_id INTEGER,
            status TEXT DEFAULT 'open' CHECK(status IN ('open','answered','cancelled')),
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            answered_at DATETIME,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            -- SET NULL, not CASCADE: deleting the document under discussion must
            -- not delete the question, which the agent is still waiting on.
            FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS task_blocker_options (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            blocker_id INTEGER NOT NULL,
            label TEXT NOT NULL,
            description TEXT DEFAULT '',
            sort_order INTEGER DEFAULT 0,
            FOREIGN KEY (blocker_id) REFERENCES task_blockers(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS task_blocker_responses (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            blocker_id INTEGER NOT NULL,
            -- NULL for a free-text answer, or for the escape offered alongside
            -- options when none of them fit.
            option_id INTEGER,
            -- Context the user typed against one chosen option.
            note TEXT,
            free_text TEXT,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (blocker_id) REFERENCES task_blockers(id) ON DELETE CASCADE,
            FOREIGN KEY (option_id) REFERENCES task_blocker_options(id) ON DELETE CASCADE
        );

        -- Talking about a task's direction without touching its work.
        --
        -- Separate from task_revisions, which records a rejection and feeds
        -- max_auto_revisions. A discussion changes the approach and leaves those
        -- counters alone.
        CREATE TABLE IF NOT EXISTS task_discussion_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL,
            role TEXT NOT NULL CHECK(role IN ('user','agent')),
            body TEXT NOT NULL,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        -- A dependency chain running together on a shared trunk branch.
        --
        -- The group exists for the length of one chain: its trunk is cut from the
        -- base branch, every member task branches off the trunk instead of the
        -- base, and the trunk lands on the base when the target task completes.
        CREATE TABLE IF NOT EXISTS task_groups (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            root_id INTEGER,
            trunk_branch TEXT NOT NULL,
            base_branch TEXT NOT NULL DEFAULT 'main',
            -- The task the user actually asked for. The rest are its prerequisites.
            target_task_id INTEGER NOT NULL,
            -- No CHECK: a run gained a fourth state ('stopped') and the constraint
            -- could only be extended by rebuilding the table on every existing
            -- install. set_status validates the name in Rust, where adding a state
            -- costs nothing. See migrate_task_groups_status_check.
            status TEXT DEFAULT 'active',
            -- The task created to resolve a merge conflict that stopped this run.
            -- Outlives the run: membership is released when a group finishes, but
            -- this column is the row's record of how the conflict was handled.
            resolve_task_id INTEGER,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            FOREIGN KEY (root_id) REFERENCES project_roots(id) ON DELETE SET NULL,
            FOREIGN KEY (target_task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );

        -- Durable inventory of every branch/worktree created by orchestration.
        -- Rows remain after cleanup or landing so the project retains an audit trail.
        CREATE TABLE IF NOT EXISTS git_resources (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            root_id INTEGER,
            task_id INTEGER,
            group_id INTEGER,
            kind TEXT NOT NULL CHECK(kind IN ('task','integration')),
            branch_name TEXT NOT NULL,
            base_branch TEXT NOT NULL DEFAULT 'main',
            worktree_path TEXT,
            status TEXT NOT NULL DEFAULT 'active',
            pr_url TEXT,
            last_error TEXT,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            removed_at DATETIME,
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            FOREIGN KEY (root_id) REFERENCES project_roots(id) ON DELETE SET NULL,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE SET NULL,
            FOREIGN KEY (group_id) REFERENCES task_groups(id) ON DELETE SET NULL,
            UNIQUE(project_id, root_id, branch_name)
        );

        -- UNIQUE(task_id) rather than UNIQUE(group_id, task_id): a task in two
        -- groups would have two trunks and no correct merge target. Membership is
        -- released when a group finishes, so the constraint binds only while a
        -- group is live and a task can join a later one.
        CREATE TABLE IF NOT EXISTS task_group_members (
            group_id INTEGER NOT NULL,
            task_id INTEGER NOT NULL,
            FOREIGN KEY (group_id) REFERENCES task_groups(id) ON DELETE CASCADE,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            UNIQUE(task_id)
        );
        ",
    )
    .expect("Failed to create tables");

    ext_agent_tables(conn);
    flow_agent_tables(conn);
    flow_tables(conn);

    // Indexes
    let indexes = [
        "CREATE INDEX IF NOT EXISTS idx_task_logs_task_id ON task_logs(task_id)",
        "CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status)",
        "CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_tasks_project_status ON tasks(project_id, status)",
        "CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at)",
        "CREATE INDEX IF NOT EXISTS idx_projects_slug ON projects(slug)",
        "CREATE INDEX IF NOT EXISTS idx_task_revisions_task_id ON task_revisions(task_id)",
        "CREATE INDEX IF NOT EXISTS idx_activity_project ON activity_log(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_activity_created ON activity_log(created_at)",
        "CREATE INDEX IF NOT EXISTS idx_context_snippets_project ON context_snippets(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_attachments_task ON task_attachments(task_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_blockers_task ON task_blockers(task_id, status)",
        // One open blocker per task, enforced rather than assumed. Two open
        // questions would leave the runner with no single answer to resume on and
        // the board with no one thing to render.
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_task_blockers_one_open
            ON task_blockers(task_id) WHERE status = 'open'",
        "CREATE INDEX IF NOT EXISTS idx_task_blocker_options_blocker
            ON task_blocker_options(blocker_id, sort_order)",
        "CREATE INDEX IF NOT EXISTS idx_task_blocker_responses_blocker
            ON task_blocker_responses(blocker_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_discussion_task
            ON task_discussion_messages(task_id, id)",
        "CREATE INDEX IF NOT EXISTS idx_task_group_members_group
            ON task_group_members(group_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_groups_project
            ON task_groups(project_id, status)",
        "CREATE INDEX IF NOT EXISTS idx_git_resources_project
            ON git_resources(project_id, updated_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_prompt_templates_project ON prompt_templates(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_webhooks_project ON webhooks(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_roles_project ON roles(project_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_events_task ON task_events(task_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_deps_task ON task_dependencies(task_id)",
        "CREATE INDEX IF NOT EXISTS idx_task_deps_parent ON task_dependencies(depends_on_id)",
        "CREATE INDEX IF NOT EXISTS idx_artifacts_project ON artifacts(project_id, updated_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_artifact_refs_artifact ON task_artifact_refs(artifact_id)",
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_key_unique ON tasks(task_key) WHERE task_key != ''",
        "CREATE INDEX IF NOT EXISTS idx_scans_project ON scans(project_id, created_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_task_logs_task_type ON task_logs(task_id, log_type)",
    ];
    for idx in indexes {
        conn.execute_batch(idx).ok();
    }
}

/// Tables behind the Agents view and the attention inbox.
///
/// One function called from both [`create_tables`] and [`run_migrations`], rather
/// than the same DDL written twice: these arrived after the first release, so a
/// fresh database and an upgraded one have to end up identical, and two copies of
/// a `CREATE TABLE` drift the moment one of them gains a column.
///
/// `ext_` prefixes the agent tables because "agent" already means two other
/// things here — a running task's child process, and a Claude Code subagent
/// definition. These rows are neither: they are long-lived processes outside this
/// app that the board only watches.
fn ext_agent_tables(conn: &Connection) {
    conn.execute_batch(
        "
        -- A process running outside this app that the board tails and reports on.
        CREATE TABLE IF NOT EXISTS ext_agents (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            -- How the avatar is drawn: a boring-avatars variant plus its seed, so
            -- renaming an agent does not have to change its face.
            avatar_variant TEXT DEFAULT 'beam',
            avatar_seed TEXT DEFAULT '',
            -- 'file' is tailed with `tail -F`; 'command' is spawned and followed.
            source_kind TEXT NOT NULL DEFAULT 'file' CHECK(source_kind IN ('file','command')),
            source TEXT NOT NULL,
            enabled INTEGER DEFAULT 1,
            -- Quiet for this long and a working agent is called idle.
            idle_after_secs INTEGER DEFAULT 45,
            -- Optional line patterns that sharpen the derived status. Empty means
            -- 'any output counts as working, nothing else is inferred'.
            working_pattern TEXT DEFAULT '',
            error_pattern TEXT DEFAULT '',
            help_pattern TEXT DEFAULT '',
            done_pattern TEXT DEFAULT '',
            -- A line saying the agent produced something for the user to act on —
            -- a merge request, a report. Unlike the patterns above it does not
            -- change the agent's status: producing an MR is not a state an agent
            -- is in, it keeps working. It raises an item in the inbox instead.
            action_pattern TEXT DEFAULT '',
            -- Unconstrained, like tasks.status: the legal values live in
            -- services/agent_watch.rs, and a new one should not need a migration.
            status TEXT DEFAULT 'offline',
            last_line TEXT DEFAULT '',
            last_seen_at DATETIME,
            -- Retention, per agent: a firehose source must not grow the database
            -- without bound.
            max_lines INTEGER DEFAULT 5000,
            -- The process this agent is currently being tailed by, so a crash or a
            -- force quit can be cleaned up after at the next launch. Cleared when
            -- the watch ends normally; a value here on boot means the last run did
            -- not get to.
            watch_pid INTEGER,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime'))
        );

        -- Output lines, plus the status transitions interleaved among them.
        --
        -- Transitions live here rather than in their own table so the console
        -- reads as one chronological story: the overnight narrative is 'working at
        -- 08:47, asked for help at 08:52', and that only holds if both kinds share
        -- an ordering.
        CREATE TABLE IF NOT EXISTS ext_agent_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            agent_id INTEGER NOT NULL,
            line TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'line' CHECK(kind IN ('line','status')),
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (agent_id) REFERENCES ext_agents(id) ON DELETE CASCADE
        );

        -- Something an agent needs the user for, and the conversation that settles it.
        --
        -- Deliberately not task_blockers: that table requires a task_id, and the
        -- callers here have no task — a launchd job, a headless `claude -p` run, a
        -- watched deployment. The two feed one inbox at the command layer instead.
        CREATE TABLE IF NOT EXISTS agent_requests (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            -- Set when a registered agent asked; NULL for an ad-hoc caller.
            agent_id INTEGER,
            -- Free text so an unregistered caller still has a name to show.
            agent_name TEXT NOT NULL DEFAULT 'agent',
            title TEXT NOT NULL DEFAULT '',
            -- 'question' expects a reply; 'action' expects the user to go and do
            -- something. Both wait on the user, which is why they share a table,
            -- but only one of them has an answer.
            kind TEXT NOT NULL DEFAULT 'question'
                CHECK(kind IN ('question','action')),
            -- Where the thing to act on lives. Doubles as the identity of an
            -- action: the same merge request must not be raised twice.
            link TEXT DEFAULT '',
            -- open: waiting on the user. answered: the user has replied.
            -- closed: the agent is done with it, either way.
            status TEXT NOT NULL DEFAULT 'open'
                CHECK(status IN ('open','answered','closed')),
            -- Bumped whenever either side speaks, so the inbox sorts by liveness
            -- without joining the message table.
            last_activity_at DATETIME DEFAULT (datetime('now','localtime')),
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            -- SET NULL, not CASCADE: deleting a watched agent must not delete the
            -- question it asked, which may still be the reason the user is here.
            FOREIGN KEY (agent_id) REFERENCES ext_agents(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS agent_request_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            request_id INTEGER NOT NULL,
            role TEXT NOT NULL CHECK(role IN ('agent','user')),
            body TEXT NOT NULL,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (request_id) REFERENCES agent_requests(id) ON DELETE CASCADE
        );
        ",
    )
    .expect("Failed to create ext agent tables");

    // Columns added after these tables first shipped. Guarded the same way the
    // main migration list is, and kept here rather than there because that list
    // runs before this function creates the tables — an ALTER against a table that
    // does not exist yet would be a silent no-op on a fresh database.
    let added = [
        (
            "ext_agents",
            "action_pattern",
            "ALTER TABLE ext_agents ADD COLUMN action_pattern TEXT DEFAULT ''",
        ),
        (
            "ext_agents",
            "watch_pid",
            "ALTER TABLE ext_agents ADD COLUMN watch_pid INTEGER",
        ),
        (
            "agent_requests",
            "kind",
            "ALTER TABLE agent_requests ADD COLUMN kind TEXT NOT NULL DEFAULT 'question'",
        ),
        (
            "agent_requests",
            "link",
            "ALTER TABLE agent_requests ADD COLUMN link TEXT DEFAULT ''",
        ),
    ];
    for (table, column, sql) in added {
        if !col_exists(conn, table, column) {
            if let Err(e) = conn.execute_batch(sql) {
                log::error!("adding {table}.{column}: {e}");
            }
        }
    }

    let indexes = [
        "CREATE INDEX IF NOT EXISTS idx_ext_agent_logs_agent
            ON ext_agent_logs(agent_id, id)",
        // Actions are looked up by link to keep the same merge request from being
        // raised on every cycle that mentions it.
        "CREATE INDEX IF NOT EXISTS idx_agent_requests_link
            ON agent_requests(link) WHERE link != ''",
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_ext_agents_name ON ext_agents(name)",
        // The inbox reads open requests newest-first on every render and on every
        // change event, so it gets its own partial index.
        "CREATE INDEX IF NOT EXISTS idx_agent_requests_open
            ON agent_requests(last_activity_at DESC) WHERE status != 'closed'",
        "CREATE INDEX IF NOT EXISTS idx_agent_request_messages_request
            ON agent_request_messages(request_id, id)",
    ];
    for idx in indexes {
        conn.execute_batch(idx).ok();
    }
}

fn flow_agent_tables(conn: &Connection) {
    conn.execute_batch(
        "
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
        CREATE INDEX IF NOT EXISTS idx_flow_agents_project
            ON flow_agents(project_id, name COLLATE NOCASE);
        ",
    )
    .expect("Failed to create flow agent tables");
}

fn flow_tables(conn: &Connection) {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS flows (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            graph TEXT NOT NULL DEFAULT '{\"nodes\":[],\"edges\":[]}',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY(project_id) REFERENCES projects(id) ON DELETE CASCADE
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_flows_project_name
            ON flows(project_id, name COLLATE NOCASE);

        CREATE TABLE IF NOT EXISTS flow_runs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            flow_id INTEGER,
            project_id INTEGER NOT NULL,
            group_id INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            graph_snapshot TEXT NOT NULL,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            started_at DATETIME DEFAULT (datetime('now','localtime')),
            completed_at DATETIME,
            FOREIGN KEY(flow_id) REFERENCES flows(id) ON DELETE SET NULL,
            FOREIGN KEY(project_id) REFERENCES projects(id) ON DELETE CASCADE,
            FOREIGN KEY(group_id) REFERENCES task_groups(id) ON DELETE CASCADE
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_flow_runs_group ON flow_runs(group_id);
        CREATE INDEX IF NOT EXISTS idx_flow_runs_project ON flow_runs(project_id, id DESC);

        CREATE TABLE IF NOT EXISTS flow_run_nodes (
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            task_id INTEGER NOT NULL UNIQUE,
            agent_id INTEGER NOT NULL,
            kind TEXT NOT NULL,
            PRIMARY KEY(run_id, node_id),
            FOREIGN KEY(run_id) REFERENCES flow_runs(id) ON DELETE CASCADE,
            FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_flow_run_nodes_run ON flow_run_nodes(run_id);

        CREATE TABLE IF NOT EXISTS flow_agent_sessions (
            run_id INTEGER NOT NULL,
            agent_id INTEGER NOT NULL,
            claude_session_id TEXT,
            worktree_path TEXT,
            last_task_id INTEGER,
            PRIMARY KEY(run_id, agent_id),
            FOREIGN KEY(run_id) REFERENCES flow_runs(id) ON DELETE CASCADE,
            FOREIGN KEY(last_task_id) REFERENCES tasks(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS flow_review_verdicts (
            reviewer_task_id INTEGER PRIMARY KEY,
            verdict TEXT NOT NULL,
            target_task_id INTEGER,
            feedback TEXT NOT NULL DEFAULT '',
            blocker_id INTEGER,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY(reviewer_task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            FOREIGN KEY(target_task_id) REFERENCES tasks(id) ON DELETE SET NULL,
            FOREIGN KEY(blocker_id) REFERENCES task_blockers(id) ON DELETE SET NULL
        );
        ",
    )
    .expect("Failed to create flow tables");
}

fn col_exists(conn: &Connection, table: &str, col: &str) -> bool {
    let sql = format!("PRAGMA table_info({})", table);
    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(e) => {
            log::error!("col_exists prepare: {}", e);
            return false;
        }
    };
    let rows = match stmt.query_map([], |row| row.get::<_, String>(1)) {
        Ok(r) => r,
        Err(e) => {
            log::error!("col_exists query: {}", e);
            return false;
        }
    };
    for name in rows.flatten() {
        if name == col {
            return true;
        }
    }
    false
}

pub fn run_migrations(conn: &Connection) {
    let migrations: Vec<(&str, &str, &str)> = vec![
        (
            "projects",
            "icon",
            "ALTER TABLE projects ADD COLUMN icon TEXT DEFAULT 'marble'",
        ),
        (
            "projects",
            "icon_seed",
            "ALTER TABLE projects ADD COLUMN icon_seed TEXT DEFAULT ''",
        ),
        (
            "projects",
            "permission_mode",
            "ALTER TABLE projects ADD COLUMN permission_mode TEXT DEFAULT 'auto-accept'",
        ),
        (
            "projects",
            "allowed_tools",
            "ALTER TABLE projects ADD COLUMN allowed_tools TEXT DEFAULT ''",
        ),
        (
            "projects",
            "auto_queue",
            "ALTER TABLE projects ADD COLUMN auto_queue INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "max_concurrent",
            "ALTER TABLE projects ADD COLUMN max_concurrent INTEGER DEFAULT 1",
        ),
        (
            "projects",
            "auto_branch",
            "ALTER TABLE projects ADD COLUMN auto_branch INTEGER DEFAULT 1",
        ),
        (
            "projects",
            "auto_pr",
            "ALTER TABLE projects ADD COLUMN auto_pr INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "pr_base_branch",
            "ALTER TABLE projects ADD COLUMN pr_base_branch TEXT DEFAULT 'main'",
        ),
        (
            "projects",
            "project_key",
            "ALTER TABLE projects ADD COLUMN project_key TEXT DEFAULT ''",
        ),
        (
            "projects",
            "task_counter",
            "ALTER TABLE projects ADD COLUMN task_counter INTEGER DEFAULT 1000",
        ),
        (
            "tasks",
            "started_at",
            "ALTER TABLE tasks ADD COLUMN started_at DATETIME",
        ),
        (
            "tasks",
            "completed_at",
            "ALTER TABLE tasks ADD COLUMN completed_at DATETIME",
        ),
        (
            "tasks",
            "task_type",
            "ALTER TABLE tasks ADD COLUMN task_type TEXT DEFAULT 'feature'",
        ),
        (
            "tasks",
            "acceptance_criteria",
            "ALTER TABLE tasks ADD COLUMN acceptance_criteria TEXT DEFAULT ''",
        ),
        (
            "tasks",
            "model",
            "ALTER TABLE tasks ADD COLUMN model TEXT DEFAULT 'sonnet'",
        ),
        (
            "tasks",
            "thinking_effort",
            "ALTER TABLE tasks ADD COLUMN thinking_effort TEXT DEFAULT 'medium'",
        ),
        (
            "tasks",
            "input_tokens",
            "ALTER TABLE tasks ADD COLUMN input_tokens INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "output_tokens",
            "ALTER TABLE tasks ADD COLUMN output_tokens INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "cache_read_tokens",
            "ALTER TABLE tasks ADD COLUMN cache_read_tokens INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "cache_creation_tokens",
            "ALTER TABLE tasks ADD COLUMN cache_creation_tokens INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "total_cost",
            "ALTER TABLE tasks ADD COLUMN total_cost REAL DEFAULT 0",
        ),
        (
            "tasks",
            "num_turns",
            "ALTER TABLE tasks ADD COLUMN num_turns INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "rate_limit_hits",
            "ALTER TABLE tasks ADD COLUMN rate_limit_hits INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "model_used",
            "ALTER TABLE tasks ADD COLUMN model_used TEXT",
        ),
        (
            "tasks",
            "revision_count",
            "ALTER TABLE tasks ADD COLUMN revision_count INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "queue_position",
            "ALTER TABLE tasks ADD COLUMN queue_position INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "commits",
            "ALTER TABLE tasks ADD COLUMN commits TEXT DEFAULT '[]'",
        ),
        (
            "tasks",
            "pr_url",
            "ALTER TABLE tasks ADD COLUMN pr_url TEXT",
        ),
        (
            "tasks",
            "diff_stat",
            "ALTER TABLE tasks ADD COLUMN diff_stat TEXT",
        ),
        (
            "tasks",
            "work_duration_ms",
            "ALTER TABLE tasks ADD COLUMN work_duration_ms INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "last_resumed_at",
            "ALTER TABLE tasks ADD COLUMN last_resumed_at DATETIME",
        ),
        (
            "tasks",
            "role_id",
            "ALTER TABLE tasks ADD COLUMN role_id INTEGER",
        ),
        (
            "tasks",
            "agent_id",
            "ALTER TABLE tasks ADD COLUMN agent_id INTEGER",
        ),
        (
            "tasks",
            "task_key",
            "ALTER TABLE tasks ADD COLUMN task_key TEXT DEFAULT ''",
        ),
        (
            "task_logs",
            "meta",
            "ALTER TABLE task_logs ADD COLUMN meta TEXT",
        ),
        (
            "tasks",
            "depends_on",
            "ALTER TABLE tasks ADD COLUMN depends_on INTEGER",
        ),
        (
            "tasks",
            "retry_count",
            "ALTER TABLE tasks ADD COLUMN retry_count INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "max_retries",
            "ALTER TABLE projects ADD COLUMN max_retries INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "test_report",
            "ALTER TABLE tasks ADD COLUMN test_report TEXT",
        ),
        (
            "projects",
            "auto_test",
            "ALTER TABLE projects ADD COLUMN auto_test INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "test_prompt",
            "ALTER TABLE projects ADD COLUMN test_prompt TEXT DEFAULT ''",
        ),
        // Orchestration: context handoff & conditional workflows
        (
            "tasks",
            "context_summary",
            "ALTER TABLE tasks ADD COLUMN context_summary TEXT",
        ),
        (
            "task_dependencies",
            "condition_type",
            "ALTER TABLE task_dependencies ADD COLUMN condition_type TEXT DEFAULT 'always'",
        ),
        // Sub-task spawning
        (
            "tasks",
            "parent_task_id",
            "ALTER TABLE tasks ADD COLUMN parent_task_id INTEGER",
        ),
        (
            "tasks",
            "awaiting_subtasks",
            "ALTER TABLE tasks ADD COLUMN awaiting_subtasks INTEGER DEFAULT 0",
        ),
        // Tags
        (
            "tasks",
            "tags",
            "ALTER TABLE tasks ADD COLUMN tags TEXT DEFAULT '[]'",
        ),
        // Lifecycle summary
        (
            "tasks",
            "lifecycle_summary",
            "ALTER TABLE tasks ADD COLUMN lifecycle_summary TEXT",
        ),
        // Task timeout
        (
            "projects",
            "task_timeout_minutes",
            "ALTER TABLE projects ADD COLUMN task_timeout_minutes INTEGER DEFAULT 0",
        ),
        // Retry backoff: timestamp after which task can be retried
        (
            "tasks",
            "retry_after",
            "ALTER TABLE tasks ADD COLUMN retry_after DATETIME",
        ),
        // GitHub Issues sync
        (
            "projects",
            "github_repo",
            "ALTER TABLE projects ADD COLUMN github_repo TEXT DEFAULT ''",
        ),
        (
            "projects",
            "github_sync_enabled",
            "ALTER TABLE projects ADD COLUMN github_sync_enabled INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "github_issue_number",
            "ALTER TABLE tasks ADD COLUMN github_issue_number INTEGER",
        ),
        (
            "tasks",
            "github_issue_url",
            "ALTER TABLE tasks ADD COLUMN github_issue_url TEXT",
        ),
        // Soft delete
        (
            "tasks",
            "deleted_at",
            "ALTER TABLE tasks ADD COLUMN deleted_at TEXT DEFAULT NULL",
        ),
        // Engine configuration (extracted hard-coded values)
        (
            "projects",
            "max_auto_revisions",
            "ALTER TABLE projects ADD COLUMN max_auto_revisions INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "retry_base_delay_secs",
            "ALTER TABLE projects ADD COLUMN retry_base_delay_secs INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "retry_max_delay_secs",
            "ALTER TABLE projects ADD COLUMN retry_max_delay_secs INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "auto_test_model",
            "ALTER TABLE projects ADD COLUMN auto_test_model TEXT DEFAULT ''",
        ),
        // Model and thinking effort for tasks that resolve a stopped run's merge
        // conflict. Empty means the default: Opus at high effort, because a wrong
        // resolution is silent and lands on the trunk.
        (
            "projects",
            "resolve_model",
            "ALTER TABLE projects ADD COLUMN resolve_model TEXT DEFAULT ''",
        ),
        (
            "projects",
            "resolve_effort",
            "ALTER TABLE projects ADD COLUMN resolve_effort TEXT DEFAULT ''",
        ),
        // Circuit breaker
        (
            "projects",
            "circuit_breaker_threshold",
            "ALTER TABLE projects ADD COLUMN circuit_breaker_threshold INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "circuit_breaker_active",
            "ALTER TABLE projects ADD COLUMN circuit_breaker_active INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "consecutive_failures",
            "ALTER TABLE projects ADD COLUMN consecutive_failures INTEGER DEFAULT 0",
        ),
        // Approval gates
        (
            "projects",
            "require_approval",
            "ALTER TABLE projects ADD COLUMN require_approval INTEGER DEFAULT 0",
        ),
        (
            "tasks",
            "agent_name",
            "ALTER TABLE tasks ADD COLUMN agent_name TEXT DEFAULT ''",
        ),
        // GSD Roadmap
        (
            "tasks",
            "phase_plan_id",
            "ALTER TABLE tasks ADD COLUMN phase_plan_id INTEGER",
        ),
        (
            "projects",
            "gsd_enabled",
            "ALTER TABLE projects ADD COLUMN gsd_enabled INTEGER DEFAULT 0",
        ),
        (
            "projects",
            "auto_push",
            "ALTER TABLE projects ADD COLUMN auto_push INTEGER DEFAULT 0",
        ),
        // PR provider override (auto / github / gitlab / azure_devops / gitea / none)
        (
            "projects",
            "pr_provider",
            "ALTER TABLE projects ADD COLUMN pr_provider TEXT DEFAULT 'auto'",
        ),
        // Artifacts carrying this tag are named in every task's prompt for the
        // project. Empty means no sharing — a tag rather than a boolean so a
        // one-off plan does not land in every unrelated prompt.
        (
            "projects",
            "shared_artifact_tag",
            "ALTER TABLE projects ADD COLUMN shared_artifact_tag TEXT DEFAULT ''",
        ),
        // Merge a completed task's branch into the base branch. Off by default:
        // it moves the base branch and briefly switches the checkout, which is
        // not something to start doing to an existing project unasked.
        (
            "projects",
            "auto_merge",
            "ALTER TABLE projects ADD COLUMN auto_merge INTEGER DEFAULT 0",
        ),
        // The task created to resolve the merge conflict that stopped a run. Kept
        // after the run ends: the group row is the record of how it was handled.
        (
            "task_groups",
            "resolve_task_id",
            "ALTER TABLE task_groups ADD COLUMN resolve_task_id INTEGER",
        ),
        (
            "tasks",
            "primary_root_id",
            "ALTER TABLE tasks ADD COLUMN primary_root_id INTEGER",
        ),
        (
            "project_roots",
            "max_concurrent",
            "ALTER TABLE project_roots ADD COLUMN max_concurrent INTEGER DEFAULT 0",
        ),
        (
            "task_groups",
            "root_id",
            "ALTER TABLE task_groups ADD COLUMN root_id INTEGER",
        ),
    ];

    for (table, col, sql) in migrations {
        if !col_exists(conn, table, col) {
            if let Err(e) = conn.execute_batch(sql) {
                log::error!(
                    "Migration failed for {}.{}: {} — sql: {}",
                    table,
                    col,
                    e,
                    sql
                );
            }
        }
    }

    // Migrate tasks table to support 'failed' status (remove old CHECK constraint)
    // SQLite doesn't support ALTER CHECK, so we recreate the table if needed
    {
        // Check if 'failed' status is allowed by trying a dummy update
        let needs_migration = conn
            .execute("UPDATE tasks SET status='failed' WHERE id=-1", [])
            .is_err();
        if needs_migration {
            log::info!("Migrating tasks table to support 'failed' status...");
            let tx_result: Result<(), rusqlite::Error> = (|| {
                conn.execute_batch("BEGIN IMMEDIATE")?;

                conn.execute_batch("
                    CREATE TABLE IF NOT EXISTS tasks_new (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        project_id INTEGER NOT NULL, title TEXT NOT NULL, description TEXT DEFAULT '',
                        status TEXT DEFAULT 'backlog' CHECK(status IN ('backlog','in_progress','testing','done','failed')),
                        priority INTEGER DEFAULT 0,
                        task_type TEXT DEFAULT 'feature' CHECK(task_type IN ('feature','bugfix','refactor','docs','test','chore')),
                        acceptance_criteria TEXT DEFAULT '', model TEXT DEFAULT 'sonnet', thinking_effort TEXT DEFAULT 'medium',
                        sort_order INTEGER DEFAULT 0, queue_position INTEGER DEFAULT 0,
                        branch_name TEXT, claude_session_id TEXT,
                        input_tokens INTEGER DEFAULT 0, output_tokens INTEGER DEFAULT 0,
                        cache_read_tokens INTEGER DEFAULT 0, cache_creation_tokens INTEGER DEFAULT 0,
                        total_cost REAL DEFAULT 0, num_turns INTEGER DEFAULT 0, rate_limit_hits INTEGER DEFAULT 0,
                        revision_count INTEGER DEFAULT 0, model_used TEXT,
                        started_at DATETIME, completed_at DATETIME,
                        work_duration_ms INTEGER DEFAULT 0, last_resumed_at DATETIME,
                        commits TEXT DEFAULT '[]', pr_url TEXT, diff_stat TEXT,
                        role_id INTEGER, agent_id INTEGER, task_key TEXT DEFAULT '',
                        created_at DATETIME DEFAULT (datetime('now','localtime')),
                        updated_at DATETIME DEFAULT (datetime('now','localtime')),
                        test_report TEXT, depends_on INTEGER, retry_count INTEGER DEFAULT 0,
                        context_summary TEXT, parent_task_id INTEGER, awaiting_subtasks INTEGER DEFAULT 0,
                        tags TEXT DEFAULT '[]', lifecycle_summary TEXT, retry_after DATETIME,
                        FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
                    )")?;

                conn.execute_batch(
                    "
                    INSERT INTO tasks_new SELECT
                        id, project_id, title, description, status, priority, task_type,
                        acceptance_criteria, model, thinking_effort, sort_order, queue_position,
                        branch_name, claude_session_id,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        total_cost, num_turns, rate_limit_hits, revision_count, model_used,
                        started_at, completed_at, work_duration_ms, last_resumed_at,
                        commits, pr_url, diff_stat, role_id, agent_id, task_key,
                        created_at, updated_at,
                        test_report, depends_on, retry_count,
                        context_summary, parent_task_id, awaiting_subtasks,
                        tags, lifecycle_summary, retry_after
                    FROM tasks",
                )?;

                conn.execute_batch("DROP TABLE tasks")?;
                conn.execute_batch("ALTER TABLE tasks_new RENAME TO tasks")?;

                conn.execute_batch("
                    CREATE INDEX IF NOT EXISTS idx_task_logs_task_id ON task_logs(task_id);
                    CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
                    CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id);
                    CREATE INDEX IF NOT EXISTS idx_tasks_project_status ON tasks(project_id, status);
                    CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at)")?;

                conn.execute_batch("COMMIT")?;
                Ok(())
            })();

            if let Err(e) = tx_result {
                log::error!("Migration failed, rolling back: {}", e);
                conn.execute_batch("ROLLBACK").ok();
            } else {
                log::info!("Tasks table migration completed");
            }
        }
    }

    // Create workflow_templates table
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS workflow_templates (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            description TEXT DEFAULT '',
            steps TEXT DEFAULT '[]',
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        )
    ",
    )
    .ok();

    // Lift the four-value CHECK on tasks.status so every status the state machine
    // defines can actually be stored.
    migrate_tasks_status_check(conn);
    migrate_task_groups_status_check(conn);

    // Achievements table
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS achievements (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            achievement_key TEXT NOT NULL,
            unlocked_at DATETIME DEFAULT (datetime('now','localtime')),
            meta TEXT DEFAULT '{}',
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            UNIQUE(project_id, achievement_key)
        )
    ",
    )
    .ok();
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_achievements_project ON achievements(project_id)",
    )
    .ok();

    // GSD Roadmap tables
    conn.execute_batch("
        CREATE TABLE IF NOT EXISTS milestones (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            version TEXT NOT NULL,
            title TEXT NOT NULL,
            description TEXT DEFAULT '',
            status TEXT DEFAULT 'active' CHECK(status IN ('active','completed','archived')),
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS phases (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            milestone_id INTEGER NOT NULL,
            project_id INTEGER NOT NULL,
            phase_number TEXT NOT NULL,
            title TEXT NOT NULL,
            description TEXT DEFAULT '',
            goal TEXT DEFAULT '',
            success_criteria TEXT DEFAULT '[]',
            status TEXT DEFAULT 'pending' CHECK(status IN ('pending','planning','in_progress','verifying','completed','failed')),
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (milestone_id) REFERENCES milestones(id) ON DELETE CASCADE,
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS phase_plans (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            phase_id INTEGER NOT NULL,
            plan_number TEXT NOT NULL,
            title TEXT NOT NULL,
            description TEXT DEFAULT '',
            status TEXT DEFAULT 'pending' CHECK(status IN ('pending','in_progress','completed','failed')),
            wave_index INTEGER DEFAULT 0,
            sort_order INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (phase_id) REFERENCES phases(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS phase_plan_tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            plan_id INTEGER NOT NULL,
            task_id INTEGER NOT NULL,
            checkpoint_type TEXT DEFAULT 'auto' CHECK(checkpoint_type IN ('auto','human-verify','decision','human-action')),
            sort_order INTEGER DEFAULT 0,
            FOREIGN KEY (plan_id) REFERENCES phase_plans(id) ON DELETE CASCADE,
            FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
            UNIQUE(plan_id, task_id)
        );
    ").ok();

    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_milestones_project ON milestones(project_id);
        CREATE INDEX IF NOT EXISTS idx_phases_milestone ON phases(milestone_id);
        CREATE INDEX IF NOT EXISTS idx_phases_project ON phases(project_id);
        CREATE INDEX IF NOT EXISTS idx_phase_plans_phase ON phase_plans(phase_id);
        CREATE INDEX IF NOT EXISTS idx_phase_plan_tasks_plan ON phase_plan_tasks(plan_id);
        CREATE INDEX IF NOT EXISTS idx_phase_plan_tasks_task ON phase_plan_tasks(task_id);
    ",
    )
    .ok();

    // Backfill empty model fields
    conn.execute(
        "UPDATE tasks SET model='sonnet' WHERE model IS NULL OR model=''",
        [],
    )
    .ok();

    // Migrate depends_on → task_dependencies table
    conn.execute_batch(
        "INSERT OR IGNORE INTO task_dependencies (task_id, depends_on_id)
         SELECT id, depends_on FROM tasks WHERE depends_on IS NOT NULL",
    )
    .ok();

    // Generate project_key for projects that don't have one
    backfill_project_keys(conn);
    backfill_task_keys(conn);

    // Split the formerly-seeded defaults out of custom_models so the upstream
    // sync can own them (see services::model_catalog).
    migrate_models_v2(conn);

    // Reshape the artifacts table for explicit saves: no captured_hash or
    // conflict_at, no UNIQUE on a repository path, and a tags column.
    migrate_artifacts_v2(conn);

    // Agents view and attention inbox. Same call as create_tables makes, so an
    // upgraded database ends up with exactly the fresh-install shape.
    ext_agent_tables(conn);
    flow_agent_tables(conn);
    flow_tables(conn);
    migrate_flow_history_agent_fks(conn);
}

fn table_references(conn: &Connection, table: &str, parent: &str) -> bool {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA foreign_key_list({table})")) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(2)) else {
        return false;
    };
    let found = rows.flatten().any(|referenced| referenced == parent);
    found
}

/// Remove the agent foreign keys shipped by the first Agent Flows builds.
///
/// Run history deliberately keeps the numeric agent identity after an agent is
/// deleted. SQLite cannot remove a foreign key in place, so upgraded databases
/// need both history tables rebuilt once. Fresh databases already have the new
/// shape and return before taking a write lock.
pub(crate) fn migrate_flow_history_agent_fks(conn: &Connection) {
    let rebuild_nodes = table_references(conn, "flow_run_nodes", "flow_agents");
    let rebuild_sessions = table_references(conn, "flow_agent_sessions", "flow_agents");
    if !rebuild_nodes && !rebuild_sessions {
        return;
    }

    let foreign_keys_enabled = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
        .unwrap_or(1)
        != 0;
    conn.execute_batch("PRAGMA foreign_keys = OFF").ok();
    let rebuilt: Result<(), rusqlite::Error> = (|| {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        if rebuild_nodes {
            conn.execute_batch(
                "
                CREATE TABLE flow_run_nodes_history_v2 (
                    run_id INTEGER NOT NULL,
                    node_id TEXT NOT NULL,
                    task_id INTEGER NOT NULL UNIQUE,
                    agent_id INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    PRIMARY KEY(run_id, node_id),
                    FOREIGN KEY(run_id) REFERENCES flow_runs(id) ON DELETE CASCADE,
                    FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
                );
                INSERT INTO flow_run_nodes_history_v2
                    (run_id, node_id, task_id, agent_id, kind)
                SELECT run_id, node_id, task_id, agent_id, kind FROM flow_run_nodes;
                DROP TABLE flow_run_nodes;
                ALTER TABLE flow_run_nodes_history_v2 RENAME TO flow_run_nodes;
                CREATE INDEX idx_flow_run_nodes_run ON flow_run_nodes(run_id);
                ",
            )?;
        }
        if rebuild_sessions {
            conn.execute_batch(
                "
                CREATE TABLE flow_agent_sessions_history_v2 (
                    run_id INTEGER NOT NULL,
                    agent_id INTEGER NOT NULL,
                    claude_session_id TEXT,
                    worktree_path TEXT,
                    last_task_id INTEGER,
                    PRIMARY KEY(run_id, agent_id),
                    FOREIGN KEY(run_id) REFERENCES flow_runs(id) ON DELETE CASCADE,
                    FOREIGN KEY(last_task_id) REFERENCES tasks(id) ON DELETE SET NULL
                );
                INSERT INTO flow_agent_sessions_history_v2
                    (run_id, agent_id, claude_session_id, worktree_path, last_task_id)
                SELECT run_id, agent_id, claude_session_id, worktree_path, last_task_id
                  FROM flow_agent_sessions;
                DROP TABLE flow_agent_sessions;
                ALTER TABLE flow_agent_sessions_history_v2 RENAME TO flow_agent_sessions;
                ",
            )?;
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    })();
    if let Err(error) = rebuilt {
        log::error!(
            "Removing Flow-agent foreign keys from run history failed: {}",
            error
        );
        conn.execute_batch("ROLLBACK").ok();
    }
    if foreign_keys_enabled {
        conn.execute_batch("PRAGMA foreign_keys = ON").ok();
    }
}

/// Cuts the `CHECK(status IN (...))` clause out of a `CREATE TABLE` statement,
/// returning it verbatim so the caller can remove exactly that substring.
///
/// Matched by paren counting rather than a literal, because the clause names its
/// allowed values and those differ between installs of different vintages.
fn status_check_clause(sql: &str) -> Option<String> {
    let mut from = 0;
    while let Some(rel) = sql[from..].find("CHECK") {
        let start = from + rel;
        from = start + "CHECK".len();
        let open = sql[start..].find('(').map(|i| start + i)?;
        // `CHECK(task_type IN (...))` and friends are other columns' business.
        let constrains_status = sql[open + 1..]
            .trim_start()
            .strip_prefix("status")
            .is_some_and(|rest| rest.starts_with(char::is_whitespace));
        if !constrains_status {
            continue;
        }
        let mut depth = 0;
        for (i, c) in sql[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(sql[start..open + i + c.len_utf8()].to_string());
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    None
}

/// Rebuilds `tasks` without the `CHECK` constraint on `status`.
///
/// Databases created before this migration carry `CHECK(status IN ('backlog',
/// 'in_progress','testing','done'))`, which rejects `failed`, `awaiting_approval`
/// and `blocked` — three statuses the app sets. SQLite cannot drop a constraint,
/// so lifting it means rebuilding the table.
///
/// Detection reads the constraint out of `sqlite_master`. A write probe cannot
/// tell: a CHECK is evaluated per row, so a statement matching no rows succeeds
/// whether the constraint is there or not.
///
/// The replacement table is the live definition with that one clause cut out, so
/// every column, default and foreign key carries over unchanged. A hand-written
/// column list drifts from the real table as later migrations add columns, and
/// drops whatever it has not caught up with.
pub(crate) fn migrate_tasks_status_check(conn: &Connection) {
    let Ok(sql) = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='tasks'",
        [],
        |r| r.get::<_, String>(0),
    ) else {
        return;
    };
    let Some(check) = status_check_clause(&sql) else {
        return;
    };
    let Some(body) = sql.find('(').map(|i| &sql[i..]) else {
        return;
    };

    log::info!("Lifting the CHECK constraint on tasks.status");

    // Foreign keys must be off across the swap: DROP TABLE performs an implicit
    // DELETE FROM, and eight child tables cascade off tasks(id) — a live database
    // would lose every task log and event. The pragma is a no-op inside a
    // transaction, so it is set before BEGIN and restored after COMMIT.
    conn.execute_batch("PRAGMA foreign_keys = OFF").ok();
    let rebuilt: Result<(), rusqlite::Error> = (|| {
        // Indexes are dropped with the table. Replaying their own DDL rebuilds
        // whatever the database actually has; a hardcoded list rebuilds only the
        // indexes that existed when the list was written.
        let indexes: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT sql FROM sqlite_master
                  WHERE type='index' AND tbl_name='tasks' AND sql IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };

        conn.execute_batch("BEGIN IMMEDIATE")?;
        conn.execute_batch(&format!(
            "CREATE TABLE tasks_status_v4 {}",
            body.replace(&check, "")
        ))?;
        // SELECT * is safe here, and only here: tasks_status_v4 was built from the
        // live definition, so its columns match tasks in both name and order.
        conn.execute_batch("INSERT INTO tasks_status_v4 SELECT * FROM tasks")?;
        conn.execute_batch("DROP TABLE tasks")?;
        conn.execute_batch("ALTER TABLE tasks_status_v4 RENAME TO tasks")?;
        for idx in &indexes {
            conn.execute_batch(idx)?;
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    })();
    if let Err(e) = rebuilt {
        log::error!("Lifting the tasks.status CHECK failed, rolling back: {}", e);
        conn.execute_batch("ROLLBACK").ok();
    }
    conn.execute_batch("PRAGMA foreign_keys = ON").ok();
}

/// Lift the CHECK constraint on `task_groups.status`.
///
/// The table shipped with `CHECK(status IN ('active','completed','failed'))`, and a
/// run then gained a fourth state: `stopped`, meaning it is waiting for someone to
/// merge its trunk. Writing that state into a database built with the old constraint
/// fails, and it fails inside branch cleanup where the error is only logged — the run
/// would look like it simply carried on.
///
/// Detection reads the stored DDL rather than probing with an UPDATE. A CHECK is
/// evaluated per row, so an UPDATE that matches nothing never trips it and reports
/// success on a database that would reject the write.
pub(crate) fn migrate_task_groups_status_check(conn: &Connection) {
    let Ok(sql) = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='task_groups'",
        [],
        |r| r.get::<_, String>(0),
    ) else {
        return;
    };
    let Some(check) = status_check_clause(&sql) else {
        return;
    };
    let Some(body) = sql.find('(').map(|i| &sql[i..]) else {
        return;
    };

    log::info!("Lifting the CHECK constraint on task_groups.status");

    // task_group_members cascades off task_groups(id), and DROP TABLE performs an
    // implicit DELETE FROM. With foreign keys on, the swap below would release every
    // member of every live run.
    conn.execute_batch("PRAGMA foreign_keys = OFF").ok();
    let rebuilt: Result<(), rusqlite::Error> = (|| {
        let indexes: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT sql FROM sqlite_master
                  WHERE type='index' AND tbl_name='task_groups' AND sql IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };

        conn.execute_batch("BEGIN IMMEDIATE")?;
        conn.execute_batch(&format!(
            "CREATE TABLE task_groups_status_v2 {}",
            body.replace(&check, "")
        ))?;
        // SELECT * is safe because the new table was built from the live definition,
        // so its columns match in name and order.
        conn.execute_batch("INSERT INTO task_groups_status_v2 SELECT * FROM task_groups")?;
        conn.execute_batch("DROP TABLE task_groups")?;
        conn.execute_batch("ALTER TABLE task_groups_status_v2 RENAME TO task_groups")?;
        for idx in &indexes {
            conn.execute_batch(idx)?;
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    })();
    if let Err(e) = rebuilt {
        log::error!(
            "Lifting the task_groups.status CHECK failed, rolling back: {}",
            e
        );
        conn.execute_batch("ROLLBACK").ok();
    }
    conn.execute_batch("PRAGMA foreign_keys = ON").ok();
}

/// Rebuild `artifacts` for explicitly-saved documents.
///
/// A rebuild rather than ALTER: the capture-era table carried
/// `UNIQUE(project_id, source_rel_path)`, and SQLite cannot drop a constraint or
/// a column that an index covers. Existing rows are preserved, with
/// `source_rel_path` moving to the nullable `origin` column as provenance.
pub(crate) fn migrate_artifacts_v2(conn: &Connection) {
    // The old shape is identifiable by a column no new install has.
    if !col_exists(conn, "artifacts", "source_rel_path") {
        return;
    }

    let rebuilt = conn.execute_batch(
        "
        BEGIN;
        CREATE TABLE artifacts_v2 (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL,
            stored_name TEXT NOT NULL,
            title TEXT,
            kind TEXT DEFAULT 'other',
            tags TEXT DEFAULT '[]',
            preview TEXT DEFAULT '',
            size INTEGER DEFAULT 0,
            origin TEXT,
            origin_task_id INTEGER,
            last_task_id INTEGER,
            created_at DATETIME DEFAULT (datetime('now','localtime')),
            updated_at DATETIME DEFAULT (datetime('now','localtime')),
            FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
            FOREIGN KEY (origin_task_id) REFERENCES tasks(id) ON DELETE SET NULL,
            FOREIGN KEY (last_task_id) REFERENCES tasks(id) ON DELETE SET NULL
        );
        INSERT INTO artifacts_v2
            (id, project_id, stored_name, title, kind, tags, preview, size, origin,
             origin_task_id, last_task_id, created_at, updated_at)
        SELECT id, project_id, stored_name, title, kind, '[]', preview, size,
               source_rel_path, origin_task_id, last_task_id, created_at, updated_at
          FROM artifacts;
        DROP TABLE artifacts;
        ALTER TABLE artifacts_v2 RENAME TO artifacts;
        COMMIT;
        ",
    );
    match rebuilt {
        Ok(()) => log::info!("Rebuilt the artifacts table for explicit saves"),
        Err(e) => log::error!("migrate_artifacts_v2 failed: {}", e),
    }
}

/// Marks the model split as done so it never runs twice.
fn mark_models_migrated(conn: &Connection) {
    conn.execute(
        "INSERT INTO app_settings (key, value) VALUES ('models_migrated_v2', 'true')
         ON CONFLICT(key) DO UPDATE SET value='true'",
        [],
    )
    .ok();
}

/// Splits the legacy one-shot seed out of `custom_models`.
///
/// Before the upstream sync existed, `custom_models` held both the shipped
/// defaults and the user's own rows with nothing to tell them apart. This
/// resolves each row against the legacy seed exactly once: an untouched default
/// is dropped (upstream supplies it), an edited default or a user-added row is
/// kept as an override, and a seed id that is missing altogether becomes a
/// tombstone so the sync does not resurrect something the user deleted.
pub(crate) fn migrate_models_v2(conn: &Connection) {
    let already = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key='models_migrated_v2'",
            [],
            |r| r.get::<_, String>(0),
        )
        .map(|v| v == "true")
        .unwrap_or(false);
    if already {
        return;
    }

    let legacy_seeded = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key='models_seeded'",
            [],
            |r| r.get::<_, String>(0),
        )
        .map(|v| v == "true")
        .unwrap_or(false);
    if !legacy_seeded {
        // Fresh install: nothing was ever seeded, so there is nothing to split.
        mark_models_migrated(conn);
        return;
    }

    for (model_id, label, color, input, output) in crate::commands::models::default_seed_models() {
        let row = conn.query_row(
            "SELECT label, color, input_cost_per_mtok, output_cost_per_mtok
             FROM custom_models WHERE model_id=?1",
            params![model_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<f64>>(2)?,
                    r.get::<_, Option<f64>>(3)?,
                ))
            },
        );

        match row {
            Ok((got_label, got_color, got_input, got_output)) => {
                let untouched = got_label == label
                    && got_color.as_deref() == Some(color)
                    && got_input == Some(input)
                    && got_output == Some(output);
                if untouched {
                    conn.execute(
                        "DELETE FROM custom_models WHERE model_id=?1",
                        params![model_id],
                    )
                    .ok();
                }
            }
            Err(_) => {
                // The user deleted this default — keep it deleted.
                conn.execute(
                    "INSERT OR IGNORE INTO model_tombstones (model_id) VALUES (?1)",
                    params![model_id],
                )
                .ok();
            }
        }
    }

    mark_models_migrated(conn);
}

pub fn generate_project_key(slug: &str) -> String {
    if slug.is_empty() {
        return "PRJ".to_string();
    }
    let cleaned: String = slug
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-')
        .collect();
    let parts: Vec<&str> = cleaned.split('-').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        parts
            .iter()
            .map(|p| p.chars().next().unwrap_or('X'))
            .collect::<String>()
            .to_uppercase()
            .chars()
            .take(4)
            .collect()
    } else {
        let alpha: String = slug.chars().filter(|c| c.is_alphabetic()).collect();
        let key: String = alpha.chars().take(3).collect();
        if key.is_empty() {
            "PRJ".to_string()
        } else {
            key.to_uppercase()
        }
    }
}

fn backfill_project_keys(conn: &Connection) {
    let mut stmt = match conn.prepare("SELECT id, slug, project_key FROM projects") {
        Ok(s) => s,
        Err(e) => {
            log::error!("backfill_project_keys prepare: {}", e);
            return;
        }
    };
    let rows: Vec<(i64, String, Option<String>)> =
        match stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))) {
            Ok(r) => r.flatten().collect(),
            Err(e) => {
                log::error!("backfill_project_keys query: {}", e);
                return;
            }
        };

    for (id, slug, key) in rows {
        if key.as_deref().unwrap_or("").is_empty() {
            let new_key = generate_project_key(&slug);
            conn.execute(
                "UPDATE projects SET project_key=?1 WHERE id=?2",
                rusqlite::params![new_key, id],
            )
            .ok();
        }
    }
}

pub fn get_type_prefix(task_type: &str) -> &str {
    match task_type {
        "feature" => "FTR",
        "bugfix" => "BUG",
        "refactor" => "RFT",
        "docs" => "DOC",
        "test" => "TST",
        "chore" => "CHR",
        _ => "TSK",
    }
}

fn backfill_task_keys(conn: &Connection) {
    let mut stmt = match conn.prepare(
        "SELECT t.id, t.task_type, t.project_id, p.project_key FROM tasks t JOIN projects p ON p.id=t.project_id WHERE t.task_key IS NULL OR t.task_key='' ORDER BY t.project_id, t.id"
    ) {
        Ok(s) => s,
        Err(e) => { log::error!("backfill_task_keys prepare: {}", e); return; }
    };
    let rows: Vec<(i64, String, i64, String)> = match stmt.query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, String>(3).unwrap_or_default(),
        ))
    }) {
        Ok(r) => r.flatten().collect(),
        Err(e) => {
            log::error!("backfill_task_keys query: {}", e);
            return;
        }
    };

    if rows.is_empty() {
        return;
    }

    // Load counters
    let mut counters = std::collections::HashMap::new();
    let mut cstmt = match conn.prepare("SELECT id, task_counter FROM projects") {
        Ok(s) => s,
        Err(e) => {
            log::error!("backfill_task_keys counters: {}", e);
            return;
        }
    };
    let crow: Vec<(i64, i64)> = match cstmt.query_map([], |row| {
        Ok((row.get(0)?, row.get::<_, i64>(1).unwrap_or(1000)))
    }) {
        Ok(r) => r.flatten().collect(),
        Err(e) => {
            log::error!("backfill_task_keys counter query: {}", e);
            return;
        }
    };
    for (pid, counter) in crow {
        counters.insert(pid, counter);
    }

    for (tid, task_type, project_id, project_key) in &rows {
        let counter = counters.entry(*project_id).or_insert(1000);
        *counter += 1;
        let prefix = get_type_prefix(task_type);
        let pkey = if project_key.is_empty() {
            "PRJ"
        } else {
            project_key.as_str()
        };
        let key = format!("{}-{}-{}", prefix, pkey, counter);
        conn.execute(
            "UPDATE tasks SET task_key=?1 WHERE id=?2",
            rusqlite::params![key, tid],
        )
        .ok();
    }

    for (pid, counter) in &counters {
        conn.execute(
            "UPDATE projects SET task_counter=?1 WHERE id=?2",
            rusqlite::params![counter, pid],
        )
        .ok();
    }
}

pub use generate_project_key as project_key_from_slug;
pub use get_type_prefix as type_prefix;

#[cfg(test)]
mod model_migration_tests {
    use super::*;
    use rusqlite::Connection;

    /// A database at the pre-migration state: schema in place, defaults seeded
    /// the old way, `models_seeded` already set.
    fn seeded_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        create_tables(&conn);
        for (i, (model_id, label, color, input, output)) in
            crate::commands::models::default_seed_models()
                .iter()
                .enumerate()
        {
            conn.execute(
                "INSERT INTO custom_models (model_id, label, color, input_cost_per_mtok, output_cost_per_mtok, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![model_id, label, color, input, output, (i as i64) * 10],
            ).unwrap();
        }
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('models_seeded','true')",
            [],
        )
        .unwrap();
        conn
    }

    fn ids(conn: &Connection, sql: &str) -> Vec<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.flatten().collect()
    }

    #[test]
    fn drops_untouched_defaults_so_upstream_can_own_them() {
        let conn = seeded_db();
        migrate_models_v2(&conn);
        assert!(ids(&conn, "SELECT model_id FROM custom_models").is_empty());
        assert!(ids(&conn, "SELECT model_id FROM model_tombstones").is_empty());
    }

    #[test]
    fn keeps_a_default_the_user_edited() {
        let conn = seeded_db();
        conn.execute(
            "UPDATE custom_models SET label='My Opus' WHERE model_id='opus'",
            [],
        )
        .unwrap();
        migrate_models_v2(&conn);
        assert_eq!(
            ids(&conn, "SELECT model_id FROM custom_models"),
            vec!["opus"]
        );
    }

    #[test]
    fn keeps_a_default_whose_cost_the_user_changed() {
        let conn = seeded_db();
        conn.execute(
            "UPDATE custom_models SET input_cost_per_mtok=99.0 WHERE model_id='sonnet'",
            [],
        )
        .unwrap();
        migrate_models_v2(&conn);
        assert_eq!(
            ids(&conn, "SELECT model_id FROM custom_models"),
            vec!["sonnet"]
        );
    }

    #[test]
    fn keeps_rows_the_user_added() {
        let conn = seeded_db();
        conn.execute(
            "INSERT INTO custom_models (model_id, label) VALUES ('my-local-model','Local')",
            [],
        )
        .unwrap();
        migrate_models_v2(&conn);
        assert_eq!(
            ids(&conn, "SELECT model_id FROM custom_models"),
            vec!["my-local-model"]
        );
    }

    #[test]
    fn tombstones_defaults_the_user_deleted() {
        let conn = seeded_db();
        conn.execute(
            "DELETE FROM custom_models WHERE model_id='claude-opus-4-6'",
            [],
        )
        .unwrap();
        migrate_models_v2(&conn);
        assert_eq!(
            ids(&conn, "SELECT model_id FROM model_tombstones"),
            vec!["claude-opus-4-6"]
        );
    }

    #[test]
    fn runs_once_and_leaves_later_user_rows_alone() {
        let conn = seeded_db();
        migrate_models_v2(&conn);
        conn.execute(
            "INSERT INTO custom_models (model_id, label) VALUES ('opus','Re-added by user')",
            [],
        )
        .unwrap();
        migrate_models_v2(&conn);
        assert_eq!(
            ids(&conn, "SELECT model_id FROM custom_models"),
            vec!["opus"]
        );
    }

    #[test]
    fn fresh_install_migrates_to_an_empty_catalog() {
        let conn = Connection::open_in_memory().unwrap();
        create_tables(&conn);
        migrate_models_v2(&conn);
        assert!(ids(&conn, "SELECT model_id FROM custom_models").is_empty());
        assert!(ids(&conn, "SELECT model_id FROM model_tombstones").is_empty());
    }

    // ─── tasks.status CHECK constraint ──────────────────────────────────────

    fn tasks_sql(conn: &Connection) -> String {
        conn.query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='tasks'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// A database in the shape every install shipped with: `tasks.status` pinned
    /// to four values, a cascading child table, a column added by a later
    /// migration, and an index that is not one of the four the old rebuild knew.
    fn legacy_tasks_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE projects (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT);
            CREATE TABLE tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL,
                title TEXT NOT NULL,
                status TEXT DEFAULT 'backlog' CHECK(status IN ('backlog','in_progress','testing','done')),
                task_type TEXT DEFAULT 'feature' CHECK(task_type IN ('feature','bugfix')),
                task_key TEXT DEFAULT '',
                agent_name TEXT DEFAULT '',
                FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
            );
            CREATE TABLE task_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id INTEGER NOT NULL,
                message TEXT,
                FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE
            );
            CREATE UNIQUE INDEX idx_tasks_key_unique ON tasks(task_key) WHERE task_key != '';
            INSERT INTO projects (id, name) VALUES (1, 'p');
            INSERT INTO tasks (id, project_id, title, task_key, agent_name)
                VALUES (1, 1, 't', 'FTR-CB-1', 'scout');
            INSERT INTO task_logs (task_id, message) VALUES (1, 'kept');
            ",
        )
        .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn
    }

    #[test]
    fn a_legacy_database_stores_every_status_after_migrating() {
        let conn = legacy_tasks_db();
        // The four-value CHECK is why these are rejected beforehand. Until it is
        // lifted, adding a variant to TaskStatus changes nothing the app can save.
        assert!(conn
            .execute("UPDATE tasks SET status='blocked' WHERE id=1", [])
            .is_err());

        migrate_tasks_status_check(&conn);

        for s in ["blocked", "failed", "awaiting_approval", "in_progress"] {
            conn.execute("UPDATE tasks SET status=?1 WHERE id=1", [s])
                .unwrap_or_else(|e| panic!("{s} must be storable after the migration: {e}"));
        }
    }

    #[test]
    fn migrating_keeps_child_rows_late_columns_and_indexes() {
        let conn = legacy_tasks_db();

        migrate_tasks_status_check(&conn);

        // DROP TABLE performs an implicit DELETE FROM, so with foreign keys on,
        // every task_logs row cascades away with the old table.
        let logs: i64 = conn
            .query_row("SELECT COUNT(*) FROM task_logs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(logs, 1, "child rows must survive the rebuild");
        // A hand-written column list drops whatever a later migration added.
        let agent: String = conn
            .query_row("SELECT agent_name FROM tasks WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(agent, "scout");
        // Indexes are dropped with the table and have to be replayed.
        let idx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                  WHERE type='index' AND name='idx_tasks_key_unique'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx, 1, "the unique task_key index must be replayed");
        // Every other constraint on the table is none of this migration's business.
        assert!(conn
            .execute("UPDATE tasks SET task_type='nonsense' WHERE id=1", [])
            .is_err());
    }

    /// A database built before a run could be `stopped`.
    fn legacy_groups_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE projects (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT);
             CREATE TABLE task_groups (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL,
                trunk_branch TEXT NOT NULL,
                base_branch TEXT NOT NULL DEFAULT 'main',
                target_task_id INTEGER NOT NULL,
                status TEXT DEFAULT 'active' CHECK(status IN ('active','completed','failed')),
                created_at DATETIME, updated_at DATETIME,
                FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
                FOREIGN KEY (target_task_id) REFERENCES tasks(id) ON DELETE CASCADE
             );
             CREATE TABLE task_group_members (
                group_id INTEGER NOT NULL,
                task_id INTEGER NOT NULL,
                FOREIGN KEY (group_id) REFERENCES task_groups(id) ON DELETE CASCADE,
                FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE,
                UNIQUE(task_id)
             );
             CREATE INDEX idx_task_groups_project_status ON task_groups(project_id, status);
             INSERT INTO projects (id,name) VALUES (1,'p');
             INSERT INTO tasks (id,title) VALUES (1,'a'),(2,'b');
             INSERT INTO task_groups (id,project_id,trunk_branch,base_branch,target_task_id)
                VALUES (1,1,'trunk/x','main',2);
             INSERT INTO task_group_members (group_id,task_id) VALUES (1,1),(1,2);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn lifting_the_group_status_check_admits_a_stopped_run() {
        let conn = legacy_groups_db();
        // The state the constraint refuses, and the reason the migration exists: it
        // is written from inside branch cleanup, where the error is only logged, so
        // the run would look like it simply carried on.
        assert!(conn
            .execute("UPDATE task_groups SET status='stopped' WHERE id=1", [])
            .is_err());

        migrate_task_groups_status_check(&conn);

        assert!(conn
            .execute("UPDATE task_groups SET status='stopped' WHERE id=1", [])
            .is_ok());
        // DROP TABLE performs an implicit DELETE FROM, and membership cascades off
        // task_groups(id). With foreign keys left on, the rebuild releases every
        // member of every live run.
        let members: i64 = conn
            .query_row("SELECT COUNT(*) FROM task_group_members", [], |r| r.get(0))
            .unwrap();
        assert_eq!(members, 2, "membership must survive the rebuild");
        let trunk: String = conn
            .query_row("SELECT trunk_branch FROM task_groups WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(trunk, "trunk/x");
        // Indexes go with the old table and have to be replayed.
        let idx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                  WHERE type='index' AND name='idx_task_groups_project_status'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx, 1);
        // And foreign keys must be back on afterwards.
        let on: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(on, 1);
    }

    #[test]
    fn migrating_groups_twice_changes_nothing_the_second_time() {
        let conn = legacy_groups_db();
        let sql = |c: &Connection| -> String {
            c.query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='task_groups'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        migrate_task_groups_status_check(&conn);
        let after_first = sql(&conn);

        migrate_task_groups_status_check(&conn);

        assert_eq!(sql(&conn), after_first, "a second run must be a no-op");
    }

    #[test]
    fn migrating_restores_foreign_key_enforcement() {
        let conn = legacy_tasks_db();

        migrate_tasks_status_check(&conn);

        // The swap turns foreign keys off. Leaving them off would silently drop
        // every cascade and every reference check for the rest of the session.
        let on: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(on, 1);
        assert!(
            conn.execute("INSERT INTO task_logs (task_id) VALUES (999)", [])
                .is_err(),
            "a log row for a task that does not exist must still be refused"
        );
    }

    #[test]
    fn migrating_twice_changes_nothing_the_second_time() {
        let conn = legacy_tasks_db();
        migrate_tasks_status_check(&conn);
        let after_first = tasks_sql(&conn);

        migrate_tasks_status_check(&conn);

        assert_eq!(
            tasks_sql(&conn),
            after_first,
            "a second run must be a no-op"
        );
    }

    #[test]
    fn upgraded_flow_history_survives_agent_deletion() {
        let conn = Connection::open_in_memory().unwrap();
        create_tables(&conn);
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            INSERT INTO projects (id, name, slug, working_dir)
                VALUES (1, 'Board', 'board', '/tmp/board');
            INSERT INTO tasks (id, project_id, title) VALUES (1, 1, 'Build');
            INSERT INTO task_groups
                (id, project_id, trunk_branch, base_branch, target_task_id)
                VALUES (1, 1, 'trunk/flow/1', 'main', 1);
            INSERT INTO flow_agents (id, project_id, name) VALUES (1, 1, 'Builder');
            INSERT INTO flows (id, project_id, name) VALUES (1, 1, 'Ship');
            INSERT INTO flow_runs
                (id, flow_id, project_id, group_id, graph_snapshot)
                VALUES (1, 1, 1, 1, '{}');
            PRAGMA foreign_keys = OFF;
            DROP TABLE flow_run_nodes;
            DROP TABLE flow_agent_sessions;
            CREATE TABLE flow_run_nodes (
                run_id INTEGER NOT NULL,
                node_id TEXT NOT NULL,
                task_id INTEGER NOT NULL UNIQUE,
                agent_id INTEGER NOT NULL,
                kind TEXT NOT NULL,
                PRIMARY KEY(run_id, node_id),
                FOREIGN KEY(run_id) REFERENCES flow_runs(id) ON DELETE CASCADE,
                FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE,
                FOREIGN KEY(agent_id) REFERENCES flow_agents(id) ON DELETE RESTRICT
            );
            CREATE INDEX idx_flow_run_nodes_run ON flow_run_nodes(run_id);
            CREATE TABLE flow_agent_sessions (
                run_id INTEGER NOT NULL,
                agent_id INTEGER NOT NULL,
                claude_session_id TEXT,
                worktree_path TEXT,
                last_task_id INTEGER,
                PRIMARY KEY(run_id, agent_id),
                FOREIGN KEY(run_id) REFERENCES flow_runs(id) ON DELETE CASCADE,
                FOREIGN KEY(agent_id) REFERENCES flow_agents(id) ON DELETE RESTRICT,
                FOREIGN KEY(last_task_id) REFERENCES tasks(id) ON DELETE SET NULL
            );
            INSERT INTO flow_run_nodes VALUES (1, 'build', 1, 1, 'work');
            INSERT INTO flow_agent_sessions VALUES (1, 1, 'session-1', '/tmp/wt', 1);
            PRAGMA foreign_keys = ON;
            ",
        )
        .unwrap();

        assert!(conn
            .execute("DELETE FROM flow_agents WHERE id=1", [])
            .is_err());

        migrate_flow_history_agent_fks(&conn);
        migrate_flow_history_agent_fks(&conn);

        assert!(!table_references(&conn, "flow_run_nodes", "flow_agents"));
        assert!(!table_references(
            &conn,
            "flow_agent_sessions",
            "flow_agents"
        ));
        conn.execute("DELETE FROM flow_agents WHERE id=1", [])
            .unwrap();
        let nodes: i64 = conn
            .query_row("SELECT COUNT(*) FROM flow_run_nodes", [], |row| row.get(0))
            .unwrap();
        let sessions: i64 = conn
            .query_row("SELECT COUNT(*) FROM flow_agent_sessions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!((nodes, sessions), (1, 1));
        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);
    }

    #[test]
    fn a_fresh_install_never_had_the_status_check() {
        // Fresh installs get their table from create_tables, so the CREATE has to
        // permit every status on its own — the migration only repairs old files.
        let conn = Connection::open_in_memory().unwrap();
        create_tables(&conn);

        let sql = tasks_sql(&conn);

        assert!(!sql.contains("CHECK(status IN"), "still constrained: {sql}");
        conn.execute(
            "INSERT INTO projects (id, name, slug, working_dir) VALUES (1, 'p', 'p', '/tmp/p')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (project_id, title, status) VALUES (1, 't', 'blocked')",
            [],
        )
        .unwrap();
    }
}
