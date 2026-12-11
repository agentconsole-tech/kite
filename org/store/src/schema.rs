//! Append-only schema history (same scheme as `agent-store`): index + 1 is
//! the version a migration brings the database to, each runs once in its
//! own transaction, and a shipped migration is never edited.
//!
//! Conventions: ids are UUID text; times are RFC 3339 UTC text with
//! microseconds (sortable as text); money is INTEGER micro-dollars; enums
//! are their `as_str` text; actors are `(…_type, …_id)` pairs.
//!
//! Table names use Kite naming (companies → orgs, issues → tasks,
//! heartbeat_runs → runs, activity_log → ledger).

/// Every migration, oldest first; index + 1 is the version it brings the database to.
pub const MIGRATIONS: &[&str] = &[
    // v1 — M1 core control plane (plan/v2 08-org-port.md §8.8 step 2).
    r#"
    CREATE TABLE orgs (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        description TEXT,
        task_prefix TEXT NOT NULL UNIQUE,
        task_counter INTEGER NOT NULL DEFAULT 0,
        repo_path TEXT,
        require_board_approval_for_new_agents INTEGER NOT NULL DEFAULT 0,
        paused_at TEXT,
        archived_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE agents (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        role TEXT NOT NULL,
        title TEXT,
        icon TEXT,
        status TEXT NOT NULL,
        reports_to TEXT REFERENCES agents(id) ON DELETE SET NULL,
        capabilities TEXT,
        provider TEXT NOT NULL,
        account_id TEXT,
        model TEXT,
        effort TEXT,
        instructions TEXT NOT NULL DEFAULT '',
        autonomy INTEGER NOT NULL DEFAULT 1 CHECK (autonomy BETWEEN 0 AND 3),
        built_in INTEGER NOT NULL DEFAULT 0,
        pause_reason TEXT,
        paused_at TEXT,
        error_reason TEXT,
        last_run_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX agents_org_status ON agents(org_id, status);
    CREATE INDEX agents_org_reports_to ON agents(org_id, reports_to);

    CREATE TABLE agent_revisions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        actor_type TEXT NOT NULL,
        actor_id TEXT NOT NULL,
        source TEXT NOT NULL,
        rolled_back_from TEXT,
        changed_keys TEXT NOT NULL,
        before_config TEXT NOT NULL,
        after_config TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX agent_revisions_agent ON agent_revisions(agent_id, created_at);

    CREATE TABLE goals (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        description TEXT,
        level TEXT NOT NULL,
        status TEXT NOT NULL,
        parent_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
        owner_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
        due_date TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX goals_org ON goals(org_id);

    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
        name TEXT NOT NULL,
        description TEXT,
        status TEXT NOT NULL,
        lead_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
        repo_path TEXT,
        instructions TEXT,
        target_date TEXT,
        paused_at TEXT,
        archived_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX projects_org ON projects(org_id);

    CREATE TABLE tasks (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        identifier TEXT NOT NULL UNIQUE,
        project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
        goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
        parent_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        title TEXT NOT NULL,
        description TEXT,
        status TEXT NOT NULL,
        status_version INTEGER NOT NULL DEFAULT 0,
        priority TEXT NOT NULL,
        review_policy TEXT,
        assignee_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
        assignee_user_id TEXT,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        origin TEXT NOT NULL,
        request_depth INTEGER NOT NULL DEFAULT 0,
        billing_code TEXT,
        checkout_run_id TEXT,
        execution_run_id TEXT,
        execution_locked_at TEXT,
        worktree_path TEXT,
        started_at TEXT,
        completed_at TEXT,
        cancelled_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, number)
    );
    CREATE INDEX tasks_org_status ON tasks(org_id, status, updated_at);
    CREATE INDEX tasks_assignee ON tasks(assignee_agent_id, status);
    CREATE INDEX tasks_project ON tasks(project_id);
    CREATE INDEX tasks_parent ON tasks(parent_id);

    -- Same key + same request returns the first task (the
    -- idempotency-keys shape); same key + different request is a conflict.
    CREATE TABLE task_idempotency (
        org_id TEXT NOT NULL,
        key TEXT NOT NULL,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        request TEXT NOT NULL,
        PRIMARY KEY (org_id, key)
    );

    -- task_id is blocked by blocked_by (the issue_relations shape).
    CREATE TABLE task_blockers (
        org_id TEXT NOT NULL,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        blocked_by TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL,
        PRIMARY KEY (task_id, blocked_by)
    );
    CREATE INDEX task_blockers_by ON task_blockers(blocked_by);

    CREATE TABLE comments (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        author_type TEXT NOT NULL,
        author_id TEXT NOT NULL,
        body TEXT NOT NULL,
        run_id TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX comments_task ON comments(task_id, created_at);

    CREATE TABLE approvals (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        type TEXT NOT NULL,
        status TEXT NOT NULL,
        requested_by_type TEXT NOT NULL,
        requested_by_id TEXT NOT NULL,
        task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        payload TEXT NOT NULL,
        decision_note TEXT,
        decided_by TEXT,
        decided_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX approvals_org_status ON approvals(org_id, status, type);

    CREATE TABLE approval_comments (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL,
        approval_id TEXT NOT NULL REFERENCES approvals(id) ON DELETE CASCADE,
        author_type TEXT NOT NULL,
        author_id TEXT NOT NULL,
        body TEXT NOT NULL,
        created_at TEXT NOT NULL
    );

    CREATE TABLE runs (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        source TEXT NOT NULL,
        status TEXT NOT NULL,
        chat_id TEXT,
        error TEXT,
        cost_micros INTEGER NOT NULL DEFAULT 0,
        input_tokens INTEGER NOT NULL DEFAULT 0,
        output_tokens INTEGER NOT NULL DEFAULT 0,
        -- Estimate held against budgets until the run finishes (admission).
        reserved_micros INTEGER NOT NULL DEFAULT 0,
        started_at TEXT,
        finished_at TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX runs_org_created ON runs(org_id, created_at);
    CREATE INDEX runs_agent_status ON runs(agent_id, status);
    CREATE INDEX runs_task ON runs(task_id);

    CREATE TABLE cost_events (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL,
        run_id TEXT,
        task_id TEXT,
        project_id TEXT,
        goal_id TEXT,
        billing_code TEXT,
        provider TEXT NOT NULL,
        model TEXT NOT NULL,
        priced INTEGER NOT NULL,
        input_tokens INTEGER NOT NULL DEFAULT 0,
        output_tokens INTEGER NOT NULL DEFAULT 0,
        cost_micros INTEGER NOT NULL,
        occurred_at TEXT NOT NULL
    );
    CREATE INDEX cost_events_org_time ON cost_events(org_id, occurred_at);
    CREATE INDEX cost_events_agent_time ON cost_events(agent_id, occurred_at);
    CREATE INDEX cost_events_project_time ON cost_events(project_id, occurred_at);

    CREATE TABLE budget_policies (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        scope TEXT NOT NULL,
        scope_id TEXT NOT NULL,
        amount_micros INTEGER NOT NULL DEFAULT 0,
        warn_percent INTEGER NOT NULL DEFAULT 80 CHECK (warn_percent BETWEEN 1 AND 100),
        hard_stop INTEGER NOT NULL DEFAULT 1,
        active INTEGER NOT NULL DEFAULT 1,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, scope, scope_id)
    );

    CREATE TABLE budget_incidents (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        policy_id TEXT NOT NULL REFERENCES budget_policies(id) ON DELETE CASCADE,
        scope TEXT NOT NULL,
        scope_id TEXT NOT NULL,
        threshold TEXT NOT NULL,
        window_start TEXT NOT NULL,
        window_end TEXT NOT NULL,
        amount_limit_micros INTEGER NOT NULL,
        amount_observed_micros INTEGER NOT NULL,
        status TEXT NOT NULL,
        approval_id TEXT REFERENCES approvals(id) ON DELETE SET NULL,
        resolved_at TEXT,
        created_at TEXT NOT NULL
    );
    CREATE UNIQUE INDEX budget_incidents_open_once
        ON budget_incidents(policy_id, window_start, threshold) WHERE status = 'open';

    -- Append-only. No foreign keys, so history outlives what it describes.
    CREATE TABLE ledger (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        id TEXT NOT NULL UNIQUE,
        org_id TEXT NOT NULL,
        actor_type TEXT NOT NULL,
        actor_id TEXT NOT NULL,
        action TEXT NOT NULL,
        entity_type TEXT NOT NULL,
        entity_id TEXT NOT NULL,
        agent_id TEXT,
        run_id TEXT,
        details TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX ledger_org_seq ON ledger(org_id, seq);
    CREATE INDEX ledger_org_agent ON ledger(org_id, agent_id, seq);
    CREATE INDEX ledger_entity ON ledger(entity_type, entity_id);
    CREATE TRIGGER ledger_no_update BEFORE UPDATE ON ledger
        BEGIN SELECT RAISE(ABORT, 'The Ledger is append-only'); END;
    CREATE TRIGGER ledger_no_delete BEFORE DELETE ON ledger
        BEGIN SELECT RAISE(ABORT, 'The Ledger is append-only'); END;
    "#,
    // v2 — policy gate "always allow" rules (step 4).
    r#"
    CREATE TABLE policy_rules (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        tool TEXT NOT NULL,
        pattern TEXT NOT NULL DEFAULT '',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (agent_id, tool, pattern)
    );
    "#,
    // v3 — agent commentary (M2 slice 1).
    r#"
    CREATE TABLE commentary (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        run_id TEXT NOT NULL,
        task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        kind TEXT NOT NULL CHECK (kind IN ('complaint', 'suggestion')),
        body TEXT NOT NULL,
        idempotency_key TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (org_id, run_id, idempotency_key)
    );
    CREATE INDEX commentary_org_created ON commentary(org_id, created_at);
    "#,
    // v4 — recovery actions (M2 slice 2).
    r#"
    CREATE TABLE recovery_actions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        last_run_id TEXT,
        cause TEXT NOT NULL,
        message TEXT NOT NULL,
        uncertain_tool TEXT,
        attempts INTEGER NOT NULL DEFAULT 0,
        -- retrying | waiting_quota | needs_board | resolved
        status TEXT NOT NULL,
        next_attempt_at TEXT,
        resolution TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE UNIQUE INDEX recovery_one_open_per_task ON recovery_actions(task_id) WHERE status <> 'resolved';
    CREATE INDEX recovery_org_status ON recovery_actions(org_id, status);
    "#,
    // v5 — questions and confirmations (M2 slice 3).
    r#"
    CREATE TABLE interactions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending',
        continuation_policy TEXT NOT NULL,
        resolver_policy TEXT NOT NULL,
        supersede_on_board_comment INTEGER NOT NULL DEFAULT 0,
        idempotency_key TEXT,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        source_run_id TEXT,
        addressee_type TEXT,
        addressee_id TEXT,
        payload TEXT NOT NULL,
        response TEXT,
        -- answered | accepted | rejected | superseded_by_comment |
        -- superseded_by_newer_request | task_closed
        outcome TEXT,
        -- the superseding comment or request
        outcome_ref TEXT,
        resolved_by_type TEXT,
        resolved_by_id TEXT,
        resolved_at TEXT,
        dismissed_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE UNIQUE INDEX interactions_task_idempotency ON interactions(task_id, idempotency_key) WHERE idempotency_key IS NOT NULL;
    CREATE INDEX interactions_org_status ON interactions(org_id, status, created_at);
    CREATE INDEX interactions_task ON interactions(task_id, created_at);

    -- Content-free routing state: the answer stays on the interaction.
    CREATE TABLE interaction_deliveries (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        interaction_id TEXT NOT NULL UNIQUE REFERENCES interactions(id) ON DELETE CASCADE,
        status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'claimed', 'delivered', 'dropped')),
        target_run_id TEXT,
        attempts INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        delivered_at TEXT
    );
    CREATE INDEX deliveries_task_status ON interaction_deliveries(task_id, status);
    "#,
    // v6 — follow-ups queued while an agent works (M2 slice 4).
    r#"
    CREATE TABLE queued_messages (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        author_type TEXT NOT NULL,
        author_id TEXT NOT NULL,
        body TEXT NOT NULL,
        position INTEGER NOT NULL,
        status TEXT NOT NULL DEFAULT 'queued'
            CHECK (status IN ('queued', 'claimed', 'dispatched', 'discarded', 'dropped')),
        revision INTEGER NOT NULL DEFAULT 1,
        run_id TEXT,
        -- how it went out: prompt (next run) | steered (into a live run)
        delivery TEXT,
        comment_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        dispatched_at TEXT
    );
    CREATE INDEX queued_messages_task ON queued_messages(task_id, status, position);
    "#,
    // v7 — routines (M2 slice 5). Schedules are agent-core Recurrence JSON.
    r#"
    CREATE TABLE routines (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        description TEXT,
        assignee_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
        project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
        goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
        priority TEXT NOT NULL DEFAULT 'medium',
        status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'archived')),
        concurrency_policy TEXT NOT NULL DEFAULT 'coalesce_if_active',
        catch_up_policy TEXT NOT NULL DEFAULT 'skip_missed',
        variables TEXT NOT NULL DEFAULT '[]',
        folder TEXT,
        revision INTEGER NOT NULL DEFAULT 1,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        last_triggered_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX routines_org_status ON routines(org_id, status);

    CREATE TABLE routine_revisions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        routine_id TEXT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
        revision INTEGER NOT NULL,
        snapshot TEXT NOT NULL,
        actor_type TEXT NOT NULL,
        actor_id TEXT NOT NULL,
        restored_from INTEGER,
        created_at TEXT NOT NULL,
        UNIQUE (routine_id, revision)
    );

    CREATE TABLE routine_triggers (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        routine_id TEXT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
        kind TEXT NOT NULL DEFAULT 'schedule' CHECK (kind IN ('schedule')),
        label TEXT,
        enabled INTEGER NOT NULL DEFAULT 1,
        recurrence TEXT NOT NULL,
        next_run_at TEXT,
        last_fired_at TEXT,
        last_result TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX routine_triggers_due ON routine_triggers(enabled, next_run_at);

    -- No FK to the trigger: history outlives a deleted trigger.
    CREATE TABLE routine_runs (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        routine_id TEXT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
        trigger_id TEXT,
        source TEXT NOT NULL,
        status TEXT NOT NULL,
        revision INTEGER NOT NULL,
        inputs TEXT NOT NULL DEFAULT '{}',
        task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        reason TEXT,
        triggered_at TEXT NOT NULL
    );
    CREATE INDEX routine_runs_routine ON routine_runs(routine_id, triggered_at);
    "#,
    // v8 — documents, annotations, attachments, work products (M2 slice 6).
    // Files live in <app data>/org/assets/<sha256>.
    r#"
    CREATE TABLE documents (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        key TEXT NOT NULL,
        title TEXT,
        format TEXT NOT NULL DEFAULT 'markdown',
        body TEXT NOT NULL,
        revision INTEGER NOT NULL,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        updated_by_type TEXT NOT NULL,
        updated_by_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (task_id, key)
    );
    CREATE INDEX documents_org_updated ON documents(org_id, updated_at);

    CREATE TABLE document_revisions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
        revision INTEGER NOT NULL,
        title TEXT,
        format TEXT NOT NULL,
        body TEXT NOT NULL,
        summary TEXT,
        actor_type TEXT NOT NULL,
        actor_id TEXT NOT NULL,
        run_id TEXT,
        restored_from INTEGER,
        created_at TEXT NOT NULL,
        UNIQUE (document_id, revision)
    );

    CREATE TABLE annotation_threads (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
        status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved')),
        anchor_state TEXT NOT NULL DEFAULT 'active',
        anchor_confidence TEXT NOT NULL DEFAULT 'exact',
        original_revision INTEGER NOT NULL,
        current_revision INTEGER NOT NULL,
        -- the quote: org_core::documents::Anchor (last known place)
        anchor TEXT NOT NULL,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        resolved_by_type TEXT,
        resolved_by_id TEXT,
        resolved_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX annotation_threads_doc ON annotation_threads(document_id, status);

    CREATE TABLE annotation_comments (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        thread_id TEXT NOT NULL REFERENCES annotation_threads(id) ON DELETE CASCADE,
        body TEXT NOT NULL,
        author_type TEXT NOT NULL,
        author_id TEXT NOT NULL,
        run_id TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX annotation_comments_thread ON annotation_comments(thread_id, created_at);

    CREATE TABLE assets (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        sha256 TEXT NOT NULL,
        byte_size INTEGER NOT NULL,
        content_type TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (org_id, sha256)
    );

    CREATE TABLE attachments (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        asset_id TEXT NOT NULL REFERENCES assets(id),
        file_name TEXT NOT NULL,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        run_id TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX attachments_task ON attachments(task_id, created_at);

    CREATE TABLE work_products (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('branch', 'merge', 'link')),
        title TEXT NOT NULL,
        url TEXT,
        summary TEXT,
        metadata TEXT NOT NULL DEFAULT '{}',
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        run_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX work_products_task ON work_products(task_id, created_at);
    -- One branch product per task (updated as the branch changes).
    CREATE UNIQUE INDEX work_products_one_branch ON work_products(task_id) WHERE kind = 'branch';
    "#,
    r#"
    CREATE TABLE preferences (
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (org_id, user_id, key)
    );

    -- One row per searchable record, kept current by the triggers below, so
    -- every writer (store, agents, future importers) is indexed without knowing it.
    CREATE TABLE search_docs (
        id INTEGER PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('task', 'comment', 'document', 'annotation', 'project', 'agent')),
        record_id TEXT NOT NULL,
        task_id TEXT,
        ident TEXT NOT NULL DEFAULT '',
        title TEXT NOT NULL DEFAULT '',
        body TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL,
        UNIQUE (kind, record_id)
    );
    CREATE INDEX search_docs_org ON search_docs(org_id, kind);
    CREATE INDEX search_docs_task ON search_docs(task_id);

    CREATE VIRTUAL TABLE search_fts USING fts5(
        ident, title, body,
        content='search_docs', content_rowid='id',
        tokenize='unicode61', prefix='2 3'
    );
    CREATE TRIGGER search_docs_ai AFTER INSERT ON search_docs BEGIN
        INSERT INTO search_fts(rowid, ident, title, body) VALUES (new.id, new.ident, new.title, new.body);
    END;
    CREATE TRIGGER search_docs_ad AFTER DELETE ON search_docs BEGIN
        INSERT INTO search_fts(search_fts, rowid, ident, title, body) VALUES ('delete', old.id, old.ident, old.title, old.body);
    END;
    CREATE TRIGGER search_docs_au AFTER UPDATE ON search_docs BEGIN
        INSERT INTO search_fts(search_fts, rowid, ident, title, body) VALUES ('delete', old.id, old.ident, old.title, old.body);
        INSERT INTO search_fts(rowid, ident, title, body) VALUES (new.id, new.ident, new.title, new.body);
    END;

    CREATE TRIGGER search_tasks_ai AFTER INSERT ON tasks BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'task', new.id, new.id, new.identifier, new.title, COALESCE(new.description, ''), new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_tasks_au AFTER UPDATE OF identifier, title, description ON tasks BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'task', new.id, new.id, new.identifier, new.title, COALESCE(new.description, ''), new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_tasks_ad AFTER DELETE ON tasks BEGIN
        DELETE FROM search_docs WHERE kind = 'task' AND record_id = old.id;
    END;

    CREATE TRIGGER search_comments_ai AFTER INSERT ON comments BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'comment', new.id, new.task_id, '', '', new.body, new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_comments_au AFTER UPDATE OF body ON comments BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'comment', new.id, new.task_id, '', '', new.body, new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_comments_ad AFTER DELETE ON comments BEGIN
        DELETE FROM search_docs WHERE kind = 'comment' AND record_id = old.id;
    END;

    CREATE TRIGGER search_documents_ai AFTER INSERT ON documents BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'document', new.id, new.task_id, '', COALESCE(new.title, new.key), new.body, new.updated_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_documents_au AFTER UPDATE OF title, body ON documents BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'document', new.id, new.task_id, '', COALESCE(new.title, new.key), new.body, new.updated_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_documents_ad AFTER DELETE ON documents BEGIN
        DELETE FROM search_docs WHERE kind = 'document' AND record_id = old.id;
    END;

    CREATE TRIGGER search_annotation_comments_ai AFTER INSERT ON annotation_comments BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'annotation', new.id, (SELECT task_id FROM annotation_threads WHERE id = new.thread_id), '', '', new.body, new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_annotation_comments_au AFTER UPDATE OF body ON annotation_comments BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'annotation', new.id, (SELECT task_id FROM annotation_threads WHERE id = new.thread_id), '', '', new.body, new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_annotation_comments_ad AFTER DELETE ON annotation_comments BEGIN
        DELETE FROM search_docs WHERE kind = 'annotation' AND record_id = old.id;
    END;

    CREATE TRIGGER search_projects_ai AFTER INSERT ON projects BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'project', new.id, NULL, '', new.name, COALESCE(new.description, ''), new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_projects_au AFTER UPDATE OF name, description ON projects BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'project', new.id, NULL, '', new.name, COALESCE(new.description, ''), new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_projects_ad AFTER DELETE ON projects BEGIN
        DELETE FROM search_docs WHERE kind = 'project' AND record_id = old.id;
    END;

    CREATE TRIGGER search_agents_ai AFTER INSERT ON agents BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'agent', new.id, NULL, '', new.name, new.role || ' ' || COALESCE(new.title, '') || ' ' || COALESCE(new.capabilities, ''), new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_agents_au AFTER UPDATE OF name, role, title, capabilities ON agents BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'agent', new.id, NULL, '', new.name, new.role || ' ' || COALESCE(new.title, '') || ' ' || COALESCE(new.capabilities, ''), new.created_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_agents_ad AFTER DELETE ON agents BEGIN
        DELETE FROM search_docs WHERE kind = 'agent' AND record_id = old.id;
    END;

    -- Everything that already exists.
    INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        SELECT org_id, 'task', id, id, identifier, title, COALESCE(description, ''), created_at FROM tasks;
    INSERT INTO search_docs (org_id, kind, record_id, task_id, body, updated_at)
        SELECT org_id, 'comment', id, task_id, body, created_at FROM comments;
    INSERT INTO search_docs (org_id, kind, record_id, task_id, title, body, updated_at)
        SELECT org_id, 'document', id, task_id, COALESCE(title, key), body, updated_at FROM documents;
    INSERT INTO search_docs (org_id, kind, record_id, task_id, body, updated_at)
        SELECT c.org_id, 'annotation', c.id, t.task_id, c.body, c.created_at
        FROM annotation_comments c JOIN annotation_threads t ON t.id = c.thread_id;
    INSERT INTO search_docs (org_id, kind, record_id, title, body, updated_at)
        SELECT org_id, 'project', id, name, COALESCE(description, ''), created_at FROM projects;
    INSERT INTO search_docs (org_id, kind, record_id, title, body, updated_at)
        SELECT org_id, 'agent', id, name, role || ' ' || COALESCE(title, '') || ' ' || COALESCE(capabilities, ''), created_at FROM agents;
    "#,
    r#"
    -- Metadata only: values are in the OS Keychain, keys are stored as hashes.
    CREATE TABLE user_secret_definitions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL COLLATE NOCASE,
        usage_guidance TEXT,
        created_at TEXT NOT NULL,
        UNIQUE (org_id, name)
    );

    CREATE TABLE secrets (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        scope TEXT NOT NULL CHECK (scope IN ('company', 'user')),
        owner_user_id TEXT,
        definition_id TEXT REFERENCES user_secret_definitions(id),
        name TEXT NOT NULL COLLATE NOCASE,
        description TEXT,
        latest_version INTEGER NOT NULL,
        last_rotated_at TEXT,
        last_resolved_at TEXT,
        deleted_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE UNIQUE INDEX secrets_company_name ON secrets(org_id, name) WHERE scope = 'company' AND deleted_at IS NULL;
    CREATE UNIQUE INDEX secrets_user_value ON secrets(definition_id, owner_user_id) WHERE scope = 'user' AND deleted_at IS NULL;

    CREATE TABLE secret_versions (
        secret_id TEXT NOT NULL REFERENCES secrets(id) ON DELETE CASCADE,
        version INTEGER NOT NULL,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (secret_id, version)
    );

    CREATE TABLE secret_bindings (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        target_type TEXT NOT NULL CHECK (target_type IN ('agent', 'project')),
        target_id TEXT NOT NULL,
        env_key TEXT NOT NULL,
        secret_id TEXT REFERENCES secrets(id),
        definition_id TEXT REFERENCES user_secret_definitions(id),
        required INTEGER NOT NULL DEFAULT 1,
        created_at TEXT NOT NULL,
        CHECK ((secret_id IS NULL) <> (definition_id IS NULL)),
        UNIQUE (target_type, target_id, env_key)
    );
    CREATE INDEX secret_bindings_secret ON secret_bindings(secret_id);
    CREATE INDEX secret_bindings_definition ON secret_bindings(definition_id);

    CREATE TABLE agent_api_keys (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        key_hash TEXT NOT NULL UNIQUE,
        last_used_at TEXT,
        revoked_at TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX agent_api_keys_agent ON agent_api_keys(agent_id, created_at);
    "#,
    r#"
    CREATE TABLE org_skills (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        description TEXT,
        body TEXT NOT NULL,
        source_path TEXT NOT NULL,
        file_count INTEGER NOT NULL,
        byte_size INTEGER NOT NULL,
        has_scripts INTEGER NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (org_id, name)
    );

    -- No row means open: every agent can use every skill until the Board narrows it.
    CREATE TABLE agent_skill_policies (
        agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        mode TEXT NOT NULL,
        allowed TEXT NOT NULL DEFAULT '[]',
        updated_at TEXT NOT NULL
    );
    "#,
    r#"
    ALTER TABLE tasks ADD COLUMN conversation_agent_id TEXT REFERENCES agents(id);
    ALTER TABLE tasks ADD COLUMN conversation_user_id TEXT;
    ALTER TABLE tasks ADD COLUMN conversation_reset_at TEXT;
    ALTER TABLE tasks ADD COLUMN handoff_from_id TEXT REFERENCES tasks(id);
    -- One conversation per person and agent.
    CREATE UNIQUE INDEX tasks_one_conversation ON tasks(conversation_agent_id, conversation_user_id) WHERE conversation_agent_id IS NOT NULL;
    CREATE INDEX tasks_handoff_from ON tasks(handoff_from_id) WHERE handoff_from_id IS NOT NULL;
    "#,
    r#"
    CREATE TABLE autonomy_dismissals (
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        to_level INTEGER NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (agent_id, to_level)
    );
    CREATE INDEX tasks_goal_origin ON tasks(goal_id, origin);
    "#,
    r#"
    CREATE TABLE map_snapshots (
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        repo_path TEXT NOT NULL,
        map TEXT NOT NULL,
        scanned_at TEXT NOT NULL,
        PRIMARY KEY (org_id, repo_path)
    );

    CREATE TABLE map_owners (
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        repo_path TEXT NOT NULL,
        node_id TEXT NOT NULL,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (org_id, repo_path, node_id)
    );
    CREATE INDEX map_owners_agent ON map_owners(agent_id);
    "#,
    r#"
    ALTER TABLE map_snapshots ADD COLUMN guard_checked_at TEXT;

    CREATE TABLE findings (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        repo_path TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        check_name TEXT NOT NULL,
        severity TEXT NOT NULL CHECK (severity IN ('red', 'amber')),
        status TEXT NOT NULL CHECK (status IN ('open', 'resolved', 'dismissed')),
        title TEXT NOT NULL,
        detail TEXT NOT NULL,
        file TEXT NOT NULL,
        line INTEGER NOT NULL,
        node_id TEXT,
        task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        note TEXT,
        first_seen_at TEXT NOT NULL,
        last_seen_at TEXT NOT NULL,
        resolved_at TEXT,
        UNIQUE (org_id, repo_path, fingerprint)
    );
    CREATE INDEX findings_org_status ON findings(org_id, status);
    "#,
    r#"
    ALTER TABLE map_snapshots ADD COLUMN baseline TEXT;
    ALTER TABLE map_snapshots ADD COLUMN head TEXT;
    UPDATE map_snapshots SET baseline = map;

    CREATE TABLE map_proposals (
        goal_id TEXT PRIMARY KEY REFERENCES goals(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        repo_path TEXT NOT NULL,
        change TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    "#,
    r#"
    CREATE TABLE first_run (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        step TEXT NOT NULL,
        org_id TEXT REFERENCES orgs(id) ON DELETE SET NULL,
        repo_path TEXT,
        hired INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL
    );
    -- A goal that has taken on this finding, so Guard doesn't start its own task too.
    ALTER TABLE findings ADD COLUMN goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL;
    "#,
    r#"
    CREATE TABLE cases (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        identifier TEXT NOT NULL UNIQUE,
        case_type TEXT NOT NULL,
        title TEXT NOT NULL,
        summary TEXT,
        status TEXT NOT NULL CHECK (status IN ('draft', 'active', 'waiting', 'done', 'cancelled')),
        fields TEXT NOT NULL DEFAULT '{}',
        project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
        parent_case_id TEXT REFERENCES cases(id) ON DELETE SET NULL,
        work_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        phase TEXT,
        handoff_version INTEGER NOT NULL DEFAULT 0,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        completed_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, number)
    );
    CREATE INDEX cases_org_status ON cases(org_id, status, updated_at);
    CREATE INDEX cases_parent ON cases(parent_case_id);

    CREATE TABLE case_tasks (
        case_id TEXT NOT NULL REFERENCES cases(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL,
        PRIMARY KEY (case_id, task_id)
    );
    CREATE INDEX case_tasks_task ON case_tasks(task_id);

    CREATE TABLE case_handoffs (
        id TEXT PRIMARY KEY,
        case_id TEXT NOT NULL REFERENCES cases(id) ON DELETE CASCADE,
        version INTEGER NOT NULL,
        from_name TEXT,
        to_agent_id TEXT NOT NULL,
        to_name TEXT NOT NULL,
        phase TEXT,
        note TEXT,
        actor_type TEXT NOT NULL,
        actor_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        UNIQUE (case_id, version)
    );

    CREATE TABLE case_handoff_queue (
        run_id TEXT PRIMARY KEY,
        case_id TEXT NOT NULL REFERENCES cases(id) ON DELETE CASCADE,
        to_agent_id TEXT NOT NULL,
        phase TEXT,
        note TEXT,
        version INTEGER NOT NULL,
        actor_type TEXT NOT NULL,
        actor_id TEXT NOT NULL,
        created_at TEXT NOT NULL
    );

    CREATE TABLE status_cards (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        prompt TEXT NOT NULL,
        query TEXT,
        agent_id TEXT NOT NULL REFERENCES agents(id),
        refresh TEXT NOT NULL CHECK (refresh IN ('manual', 'daily')),
        state TEXT NOT NULL CHECK (state IN ('idle', 'refreshing', 'failed')),
        summary TEXT,
        summary_at TEXT,
        last_error TEXT,
        last_attempt_at TEXT,
        refreshing_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        pending_watched TEXT,
        archived_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX status_cards_org ON status_cards(org_id, archived_at);

    CREATE TABLE status_card_updates (
        id TEXT PRIMARY KEY,
        card_id TEXT NOT NULL REFERENCES status_cards(id) ON DELETE CASCADE,
        succeeded INTEGER NOT NULL,
        body TEXT NOT NULL,
        watched TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX status_card_updates_card ON status_card_updates(card_id, created_at);
    "#,
    r#"
    CREATE TABLE app_connections (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL UNIQUE REFERENCES orgs(id) ON DELETE CASCADE,
        secret_id TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('active', 'failed')),
        last_error TEXT,
        checked_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE app_connection_apps (
        connection_id TEXT NOT NULL REFERENCES app_connections(id) ON DELETE CASCADE,
        toolkit TEXT NOT NULL,
        accounts TEXT NOT NULL,
        check_failed INTEGER NOT NULL,
        checked_at TEXT NOT NULL,
        PRIMARY KEY (connection_id, toolkit)
    );

    CREATE TABLE app_connection_grants (
        connection_id TEXT NOT NULL REFERENCES app_connections(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        toolkit TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (connection_id, agent_id, toolkit)
    );
    CREATE INDEX app_connection_grants_agent ON app_connection_grants(agent_id);

    CREATE TABLE app_connection_policies (
        connection_id TEXT NOT NULL REFERENCES app_connections(id) ON DELETE CASCADE,
        action TEXT NOT NULL,
        policy TEXT NOT NULL CHECK (policy IN ('off', 'ask', 'allow')),
        updated_at TEXT NOT NULL,
        PRIMARY KEY (connection_id, action)
    );
    "#,
    r#"
    CREATE TABLE flows (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('check', 'vendor')),
        repo_path TEXT,
        from_node TEXT,
        to_node TEXT,
        steps TEXT NOT NULL,
        recurrence TEXT,
        next_run_at TEXT,
        allow_writes INTEGER NOT NULL DEFAULT 0,
        status TEXT NOT NULL CHECK (status IN ('never', 'passed', 'failed')),
        failures_in_a_row INTEGER NOT NULL DEFAULT 0,
        last_run_at TEXT,
        running_since TEXT,
        open_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX flows_org ON flows(org_id, name);
    CREATE INDEX flows_due ON flows(next_run_at);

    CREATE TABLE flow_runs (
        id TEXT PRIMARY KEY,
        flow_id TEXT NOT NULL REFERENCES flows(id) ON DELETE CASCADE,
        trigger TEXT NOT NULL CHECK (trigger IN ('manual', 'schedule')),
        passed INTEGER NOT NULL,
        steps TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX flow_runs_flow ON flow_runs(flow_id, created_at);
    "#,
    r#"
    CREATE TABLE org_template_installs (
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        template_id TEXT NOT NULL,
        agent_id TEXT NOT NULL REFERENCES agents(id),
        finished_at TEXT,
        created_at TEXT NOT NULL,
        PRIMARY KEY (org_id, template_id)
    );
    "#,
    r#"
    CREATE TABLE org_members (
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        email TEXT NOT NULL,
        role TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'member')),
        joined_at TEXT NOT NULL,
        PRIMARY KEY (org_id, user_id)
    );
    CREATE INDEX org_members_user ON org_members(user_id);

    CREATE TABLE org_invites (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        email TEXT NOT NULL,
        role TEXT NOT NULL CHECK (role IN ('admin', 'member')),
        token_hash TEXT NOT NULL UNIQUE,
        created_by TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        accepted_at TEXT,
        revoked_at TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX org_invites_org ON org_invites(org_id, email);
    "#,
    r#"
    CREATE TABLE org_devices (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        name TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX org_devices_org ON org_devices(org_id, user_id);

    CREATE TABLE agent_hosts (
        agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
        device_id TEXT NOT NULL REFERENCES org_devices(id) ON DELETE CASCADE
    );
    CREATE INDEX agent_hosts_device ON agent_hosts(device_id);

    CREATE TABLE run_leases (
        run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
        device_id TEXT NOT NULL REFERENCES org_devices(id) ON DELETE CASCADE,
        expires_at TEXT NOT NULL
    );
    "#,
    // v24 — hosted flow secrets (plan/v2 M6 authenticated hosted steps). Values are encrypted by
    // the server; this table only holds the ciphertext.
    r#"
    CREATE TABLE hosted_secrets (
        org_id TEXT NOT NULL,
        name TEXT NOT NULL,
        ciphertext TEXT NOT NULL,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (org_id, name)
    );
    "#,
    // v25 — personal task Inbox (read states, inbox archives): per person,
    // when they last read a task, and an archive (optionally a snooze) that hides it from their views.
    r#"
    CREATE TABLE task_read_states (
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        last_read_at TEXT NOT NULL,
        PRIMARY KEY (task_id, user_id)
    );
    CREATE TABLE task_inbox_archives (
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        archived_at TEXT NOT NULL,
        snoozed_until TEXT,
        PRIMARY KEY (task_id, user_id)
    );
    "#,
    // v26 — task tree holds: a pause on a task covers it and every
    // task below it, including ones created later. Statuses don't change; released_at ends it.
    r#"
    CREATE TABLE task_holds (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        root_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        released_at TEXT,
        released_by_type TEXT,
        released_by_id TEXT
    );
    CREATE INDEX task_holds_active ON task_holds(org_id, released_at);
    "#,
    // v27 — tree cancel snapshots: each cancel of a
    // subtree records every task's status before it and the version the cancel left, so a restore
    // puts back only what nobody changed since.
    r#"
    CREATE TABLE task_tree_cancels (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        root_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        restored_at TEXT
    );
    CREATE TABLE task_tree_cancel_members (
        cancel_id TEXT NOT NULL REFERENCES task_tree_cancels(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        previous_status TEXT NOT NULL,
        cancelled_version INTEGER NOT NULL,
        PRIMARY KEY (cancel_id, task_id)
    );
    "#,
    // v28 — company logo: the image lives in the assets folder by hash.
    r#"
    ALTER TABLE orgs ADD COLUMN logo_sha256 TEXT;
    ALTER TABLE orgs ADD COLUMN logo_type TEXT;
    "#,
    // v29 — external chat channels: a channel polls one Slack channel,
    // Gmail search, Telegram chat or GitHub issue through Composio; each external thread is one
    // conversation task; every message in or out is kept with its delivery state.
    r#"
    CREATE TABLE channels (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        provider TEXT NOT NULL,
        name TEXT NOT NULL,
        target TEXT NOT NULL,
        agent_id TEXT NOT NULL REFERENCES agents(id),
        fetch_action TEXT,
        send_action TEXT,
        enabled INTEGER NOT NULL DEFAULT 1,
        cursor TEXT,
        last_polled_at TEXT,
        last_error TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE channel_identities (
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        external_id TEXT NOT NULL,
        display_name TEXT NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (channel_id, external_id)
    );
    CREATE TABLE channel_threads (
        id TEXT PRIMARY KEY,
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        external_thread TEXT NOT NULL,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        reply_to TEXT,
        created_at TEXT NOT NULL,
        UNIQUE (channel_id, external_thread)
    );
    CREATE TABLE channel_messages (
        id TEXT PRIMARY KEY,
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        thread_id TEXT REFERENCES channel_threads(id) ON DELETE SET NULL,
        direction TEXT NOT NULL CHECK (direction IN ('in', 'out')),
        external_id TEXT NOT NULL,
        external_thread TEXT,
        sender_id TEXT,
        sender_name TEXT,
        body TEXT NOT NULL,
        state TEXT NOT NULL,
        error TEXT,
        run_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (channel_id, direction, external_id)
    );
    CREATE INDEX channel_messages_recent ON channel_messages(channel_id, created_at);
    "#,
    // v30 — cost billing and recovery:
    // whether a cost was billed per token or covered by a subscription, and when an unpriced cost
    // was filled in later without a rerun.
    r#"
    ALTER TABLE cost_events ADD COLUMN billing TEXT NOT NULL DEFAULT 'api';
    ALTER TABLE cost_events ADD COLUMN recovered_at TEXT;
    "#,
    // v31 — private tasks and projects in shared orgs:
    // an owner makes it private; grants and project members are its audience.
    r#"
    ALTER TABLE tasks ADD COLUMN private_owner TEXT;
    ALTER TABLE projects ADD COLUMN private_owner TEXT;
    CREATE TABLE task_grants (
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        granted_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (task_id, user_id)
    );
    CREATE TABLE project_members (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        user_id TEXT NOT NULL,
        added_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (project_id, user_id)
    );
    "#,
    // v32 — Skill Studio: every save of a library
    // skill is a numbered version of its text files; a bounded test run is a hidden task.
    r#"
    ALTER TABLE org_skills ADD COLUMN current_version INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE org_skills ADD COLUMN updated_at TEXT;
    CREATE TABLE skill_versions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        skill_id TEXT NOT NULL REFERENCES org_skills(id) ON DELETE CASCADE,
        version INTEGER NOT NULL,
        files TEXT NOT NULL,
        description TEXT,
        source_hash TEXT,
        note TEXT,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT,
        created_at TEXT NOT NULL,
        UNIQUE (skill_id, version)
    );
    CREATE TABLE skill_test_runs (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        skill_id TEXT NOT NULL REFERENCES org_skills(id) ON DELETE CASCADE,
        version INTEGER NOT NULL,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        input TEXT NOT NULL,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        status TEXT NOT NULL,
        output TEXT,
        error TEXT,
        created_at TEXT NOT NULL,
        finished_at TEXT
    );
    CREATE INDEX skill_test_runs_skill ON skill_test_runs(skill_id, created_at);
    "#,
    // v33 — announcements and experimental flags: dismissals are per person across companies; flags are per Mac.
    r#"
    CREATE TABLE announcement_dismissals (
        user_id TEXT NOT NULL,
        announcement_id TEXT NOT NULL,
        dismissed_at TEXT NOT NULL,
        PRIMARY KEY (user_id, announcement_id)
    );
    CREATE TABLE instance_flags (
        flag_id TEXT PRIMARY KEY,
        enabled INTEGER NOT NULL,
        updated_at TEXT NOT NULL
    );
    "#,
    // v34 — quick AI services: settings
    // per company, and a history of each decision and acknowledgement.
    r#"
    CREATE TABLE company_ai_settings (
        org_id TEXT PRIMARY KEY REFERENCES orgs(id) ON DELETE CASCADE,
        decision_enabled INTEGER NOT NULL DEFAULT 0,
        decision_model TEXT,
        decision_background INTEGER NOT NULL DEFAULT 0,
        fast_enabled INTEGER NOT NULL DEFAULT 0,
        fast_model TEXT,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE ai_invocations (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        service TEXT NOT NULL,
        feature TEXT NOT NULL,
        model TEXT,
        status TEXT NOT NULL,
        outcome TEXT,
        error TEXT,
        task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
        duration_ms INTEGER NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX ai_invocations_org ON ai_invocations(org_id, service, created_at);
    "#,
    // v35 — the conference room: one thread per company,
    // and which agent's conversation still owes a reply to which room message.
    r#"
    CREATE TABLE conference_messages (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        author_type TEXT NOT NULL,
        author_id TEXT,
        body TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX conference_messages_org ON conference_messages(org_id, created_at);
    CREATE TABLE conference_waits (
        message_id TEXT NOT NULL REFERENCES conference_messages(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL,
        answered_at TEXT,
        PRIMARY KEY (message_id, agent_id)
    );
    "#,
    // v36 — feedback on agent output:
    // one vote per person per agent comment.
    r#"
    CREATE TABLE feedback_votes (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        comment_id TEXT NOT NULL REFERENCES comments(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL,
        run_id TEXT,
        user_id TEXT NOT NULL,
        vote TEXT NOT NULL,
        reason TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (comment_id, user_id)
    );
    CREATE INDEX feedback_votes_org ON feedback_votes(org_id, updated_at);
    "#,
    // v37 — the kite CLI's sign-in: login requests carry only the
    // hash of a token the CLI made; an approved one becomes a token row. No token value is stored.
    r#"
    CREATE TABLE cli_logins (
        device_code TEXT PRIMARY KEY,
        user_code TEXT NOT NULL UNIQUE,
        client_name TEXT NOT NULL,
        token_hash TEXT NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        decided_at TEXT
    );
    CREATE TABLE cli_tokens (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        token_hash TEXT NOT NULL UNIQUE,
        created_at TEXT NOT NULL,
        last_used_at TEXT,
        revoked_at TEXT
    );
    "#,
    // v38 — assistant connections: a token's kind, company and
    // scope. CLI tokens stay every company, write.
    r#"
    ALTER TABLE cli_logins ADD COLUMN kind TEXT NOT NULL DEFAULT 'cli';
    ALTER TABLE cli_logins ADD COLUMN org_id TEXT;
    ALTER TABLE cli_logins ADD COLUMN scope TEXT NOT NULL DEFAULT 'write';
    ALTER TABLE cli_tokens ADD COLUMN kind TEXT NOT NULL DEFAULT 'cli';
    ALTER TABLE cli_tokens ADD COLUMN org_id TEXT REFERENCES orgs(id) ON DELETE CASCADE;
    ALTER TABLE cli_tokens ADD COLUMN scope TEXT NOT NULL DEFAULT 'write';
    "#,
    // v39 — tool gateways and access profiles: profiles list app
    // actions, gateways serve one profile, gateway tokens are cli_tokens of kind 'gateway'.
    r#"
    CREATE TABLE tool_profiles (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        actions TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, name)
    );
    CREATE TABLE gateways (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        profile_id TEXT NOT NULL REFERENCES tool_profiles(id),
        enabled INTEGER NOT NULL DEFAULT 1,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, name)
    );
    CREATE TABLE gateway_activity (
        id TEXT PRIMARY KEY,
        gateway_id TEXT NOT NULL REFERENCES gateways(id) ON DELETE CASCADE,
        token_id TEXT,
        kind TEXT NOT NULL,
        action TEXT,
        ok INTEGER NOT NULL,
        error TEXT,
        duration_ms INTEGER NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX gateway_activity_recent ON gateway_activity(gateway_id, created_at);
    ALTER TABLE cli_tokens ADD COLUMN gateway_id TEXT REFERENCES gateways(id) ON DELETE CASCADE;
    "#,
    // v40 — M8 runtime: execution environments and their assignments, per-company observability
    // and prompt-injection guard settings with detections, vault-reference secrets, and workspace
    // services.
    r#"
    CREATE TABLE environments (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        kind TEXT NOT NULL,
        target TEXT NOT NULL DEFAULT '{}',
        last_probe TEXT,
        probed_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, name)
    );
    CREATE TABLE environment_bindings (
        target_type TEXT NOT NULL,
        target_id TEXT NOT NULL,
        environment_id TEXT NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
        PRIMARY KEY (target_type, target_id)
    );
    CREATE TABLE company_runtime_settings (
        org_id TEXT PRIMARY KEY REFERENCES orgs(id) ON DELETE CASCADE,
        observability TEXT NOT NULL DEFAULT '{}',
        guard TEXT NOT NULL DEFAULT '{}',
        updated_at TEXT NOT NULL
    );
    CREATE TABLE guard_events (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        source TEXT NOT NULL,
        findings TEXT NOT NULL,
        action TEXT NOT NULL,
        agent_id TEXT,
        task_id TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX guard_events_org ON guard_events(org_id, created_at);
    ALTER TABLE secrets ADD COLUMN external_ref TEXT;
    CREATE TABLE workspace_services (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        command TEXT NOT NULL,
        status TEXT NOT NULL,
        handle TEXT,
        url TEXT,
        exit_detail TEXT,
        started_at TEXT NOT NULL,
        stopped_at TEXT
    );
    "#,
    // v41 — access/login: the Kite account that claimed the local Board (one row);
    // routines/triggers: webhook triggers (secret in the Keychain) and one-time receipts;
    // skills/discovery: git repositories as skill sources; runs-adapters/model-accounts: account pools;
    // chat-channels/outbound-email: a new email's subject (channel_messages.subject);
    // chat-channels/attachments: each file a message carried, with its state.
    r#"
    CREATE TABLE board_owner (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        user_id TEXT NOT NULL,
        email TEXT NOT NULL,
        claimed_at TEXT NOT NULL
    );
    CREATE TABLE routine_webhooks (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        routine_id TEXT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
        label TEXT NOT NULL,
        public_id TEXT NOT NULL UNIQUE,
        signing TEXT NOT NULL,
        replay_window_secs INTEGER NOT NULL DEFAULT 300,
        enabled INTEGER NOT NULL DEFAULT 1,
        secret_version INTEGER NOT NULL DEFAULT 1,
        last_delivery_at TEXT,
        last_delivery_status TEXT,
        created_at TEXT NOT NULL,
        rotated_at TEXT
    );
    CREATE INDEX routine_webhooks_routine ON routine_webhooks(routine_id);
    CREATE TABLE skill_sources (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        url TEXT NOT NULL,
        git_ref TEXT,
        commit_sha TEXT,
        last_checked_at TEXT,
        last_error TEXT,
        created_at TEXT NOT NULL,
        UNIQUE (org_id, url, git_ref)
    );
    CREATE TABLE account_pools (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        config TEXT NOT NULL,
        last_member TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE agent_account_pools (
        agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
        pool_id TEXT NOT NULL REFERENCES account_pools(id) ON DELETE CASCADE
    );
    CREATE TABLE account_pool_pins (
        pool_id TEXT NOT NULL REFERENCES account_pools(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        account_id TEXT NOT NULL,
        PRIMARY KEY (pool_id, agent_id, task_id)
    );
    ALTER TABLE channel_messages ADD COLUMN subject TEXT;
    CREATE TABLE channel_files (
        id TEXT PRIMARY KEY,
        channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        message_id TEXT NOT NULL REFERENCES channel_messages(id) ON DELETE CASCADE,
        direction TEXT NOT NULL CHECK (direction IN ('in', 'out')),
        name TEXT NOT NULL,
        source TEXT NOT NULL DEFAULT '{}',
        attachment_id TEXT,
        state TEXT NOT NULL,
        error TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX channel_files_message ON channel_files(message_id);
    CREATE TABLE routine_webhook_receipts (
        webhook_id TEXT NOT NULL REFERENCES routine_webhooks(id) ON DELETE CASCADE,
        key_hash TEXT NOT NULL,
        received_at TEXT NOT NULL,
        PRIMARY KEY (webhook_id, key_hash)
    );
    "#,
    // v42 — onboarding/adapter: the edited team (harness, model, account,
    // environment) survives a reload, so the wizard resumes the Board's choices.
    r#"
    ALTER TABLE first_run ADD COLUMN team_json TEXT NOT NULL DEFAULT '[]';
    "#,
    // v43 — budgets-costs/subscriptions: paid accounts/seats, their fees and
    // duplicate links, separate from per-token cost events.
    r#"
    CREATE TABLE ai_subscriptions (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        label TEXT NOT NULL,
        provider TEXT NOT NULL,
        plan TEXT,
        price_micros INTEGER NOT NULL,
        currency TEXT NOT NULL DEFAULT 'USD',
        interval TEXT NOT NULL CHECK (interval IN ('monthly', 'annual')),
        status TEXT NOT NULL CHECK (status IN ('active', 'ended', 'excluded')),
        linked_to TEXT REFERENCES ai_subscriptions(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX ai_subscriptions_org ON ai_subscriptions(org_id);
    "#,
    // v44 — plugins: a local plugin host. Installation and lifecycle are
    // instance-level; configuration is per company.
    r#"
    CREATE TABLE plugins (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        version TEXT NOT NULL,
        description TEXT,
        path TEXT NOT NULL,
        manifest TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 0,
        installed_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE UNIQUE INDEX plugins_name ON plugins(name);
    CREATE TABLE plugin_config (
        plugin_id TEXT NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        config TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (plugin_id, org_id)
    );
    "#,
    // v45 — agents/managed-agent-setup: a pinned Anthropic Managed Agents
    // profile (Agent id + version + Environment id + qualification).
    r#"
    CREATE TABLE managed_agent_profiles (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        profile_key TEXT NOT NULL,
        display_name TEXT NOT NULL,
        anthropic_agent_id TEXT NOT NULL,
        agent_version TEXT NOT NULL,
        environment_id TEXT NOT NULL,
        model TEXT NOT NULL,
        max_session_cost_micros INTEGER NOT NULL,
        api_key_secret TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 0,
        retention_acknowledged INTEGER NOT NULL DEFAULT 0,
        qualification TEXT NOT NULL,
        qualified_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (org_id, profile_key)
    );
    "#,
    // v46 — liveness for delegated work: a manager parked on the tasks it
    // delegated records since when, so the orchestrator can wake it with an
    // explanation instead of leaving it `blocked` forever on a child that can
    // never start (no assignee, a paused or terminated agent, the backlog, a
    // run that never ends). Cleared by any move out of `blocked`.
    r#"
    ALTER TABLE tasks ADD COLUMN delegation_wait_at TEXT;
    "#,
    // v47 — at most one live (queued or running) run per task, as a database
    // rule rather than only the scheduler's filtering. Older databases could
    // hold two (the finish/result race); keep the newest and fail the rest.
    r#"
    UPDATE runs SET status = 'failed', error = 'Another run of this task was already live',
                    reserved_micros = 0, finished_at = COALESCE(finished_at, created_at)
     WHERE task_id IS NOT NULL AND status IN ('queued', 'running')
       AND rowid NOT IN (SELECT MAX(rowid) FROM runs WHERE task_id IS NOT NULL AND status IN ('queued', 'running') GROUP BY task_id);
    CREATE UNIQUE INDEX runs_one_live_per_task ON runs(task_id)
     WHERE task_id IS NOT NULL AND status IN ('queued', 'running');
    "#,
    // v48 — the per-company OS sandbox switch (org_core::sandbox), off until set.
    r#"
    ALTER TABLE company_runtime_settings ADD COLUMN sandbox TEXT NOT NULL DEFAULT '{}';
    "#,
    // v49 — Ledger hash chain (ledger.rs): each new row stores the SHA-256 of
    // the previous row's hash and its own fields. Older rows stay unchained
    // (the append-only trigger forbids filling them in).
    r#"
    ALTER TABLE ledger ADD COLUMN hash TEXT;
    "#,
    // v50 — where Board notifications have read the Ledger up to, so actions
    // taken while Kite was closed still notify on the next start (one row; no
    // Ledger entry, like instance flags: it's this Mac's read position).
    r#"
    CREATE TABLE notify_cursor (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        seq INTEGER NOT NULL
    );
    "#,
    // v51 — diagram search text. A diagram body is JSON (spec + Excalidraw
    // skeletons); indexing it whole put element keys and coordinates into FTS.
    // Rust derives a label-only `search_text` on save, and the trigger indexes
    // that for `format = 'excalidraw'` while every other document keeps its
    // body. Existing diagrams keep their old body in the index until resaved
    // (no search result is lost by the migration).
    r#"
    ALTER TABLE documents ADD COLUMN search_text TEXT;
    UPDATE documents SET search_text = body WHERE format = 'excalidraw';
    DROP TRIGGER IF EXISTS search_documents_ai;
    DROP TRIGGER IF EXISTS search_documents_au;
    CREATE TRIGGER search_documents_ai AFTER INSERT ON documents BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'document', new.id, new.task_id, '', COALESCE(new.title, new.key),
                CASE WHEN new.format = 'excalidraw' THEN COALESCE(new.search_text, '') ELSE new.body END,
                new.updated_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    CREATE TRIGGER search_documents_au AFTER UPDATE OF title, body, search_text ON documents BEGIN
        INSERT INTO search_docs (org_id, kind, record_id, task_id, ident, title, body, updated_at)
        VALUES (new.org_id, 'document', new.id, new.task_id, '', COALESCE(new.title, new.key),
                CASE WHEN new.format = 'excalidraw' THEN COALESCE(new.search_text, '') ELSE new.body END,
                new.updated_at)
        ON CONFLICT (kind, record_id) DO UPDATE SET task_id = excluded.task_id, ident = excluded.ident,
            title = excluded.title, body = excluded.body, updated_at = excluded.updated_at;
    END;
    "#,
    // v52 — links from a diagram element to a real record (`customData.kiteRef`).
    // Derived on every save, never hand-edited: the scene remains the source and
    // this table only answers "which diagrams show this task/agent/project?".
    r#"
    CREATE TABLE diagram_links (
        org_id TEXT NOT NULL,
        document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
        element_id TEXT NOT NULL,
        entity_type TEXT NOT NULL,
        entity_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (document_id, element_id, entity_type, entity_id)
    );
    CREATE INDEX diagram_links_entity ON diagram_links(org_id, entity_type, entity_id);
    "#,
    // v53 — a cached SVG preview per diagram revision. Derived and cheap to
    // regenerate; the scene stays canonical. One row per current revision
    // (a save replaces the previous preview).
    r#"
    CREATE TABLE document_previews (
        document_id TEXT PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL,
        revision INTEGER NOT NULL,
        svg TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    "#,
    // v54 — intake and running notes.
    //
    // `task_intake` is the queue's memory: a task with no assignee is queued,
    // and this row records when, which router claimed it and when it was
    // triaged. Rows are created on claim, not on creation, so tasks that
    // existed before this migration are still picked up.
    //
    // `agent_notes` is one running note per agent per company: durable context
    // the agent writes for itself (and every later prompt includes). It is
    // replaced, not appended, so it can't grow without bound.
    r#"
    CREATE TABLE task_intake (
        task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL,
        queued_at TEXT NOT NULL,
        claimed_at TEXT,
        router_agent_id TEXT,
        triaged_at TEXT
    );
    CREATE INDEX task_intake_org ON task_intake(org_id, triaged_at);

    CREATE TABLE agent_notes (
        org_id TEXT NOT NULL,
        agent_id TEXT NOT NULL,
        body TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        updated_by_type TEXT NOT NULL,
        updated_by_id TEXT NOT NULL,
        PRIMARY KEY (org_id, agent_id)
    );
    "#,
    // v55 — the company's automation switch. JSON like observability and the
    // guard; off when the column is NULL, so existing companies upgrade with
    // full automation disabled.
    r#"
    ALTER TABLE company_runtime_settings ADD COLUMN automation TEXT NOT NULL DEFAULT '{}';
    "#,
    // v56 — agent-built maps: one row per build of a repo's system design or a
    // service's data flow; the drawing itself is the hidden task's diagram document.
    r#"
    CREATE TABLE IF NOT EXISTS map_builds (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        repo_path TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('system', 'service')),
        service_id TEXT,
        service_label TEXT,
        agent_id TEXT NOT NULL REFERENCES agents(id),
        task_id TEXT NOT NULL REFERENCES tasks(id),
        document_key TEXT NOT NULL,
        document_id TEXT,
        revision INTEGER,
        commit_sha TEXT,
        state TEXT NOT NULL CHECK (state IN ('building', 'ready', 'failed')),
        error TEXT,
        created_at TEXT NOT NULL,
        finished_at TEXT
    );
    CREATE INDEX IF NOT EXISTS map_builds_target ON map_builds(org_id, repo_path, kind, service_id, created_at);
    CREATE UNIQUE INDEX IF NOT EXISTS map_builds_task ON map_builds(task_id);
    "#,
    // v57 — sprints: the Board's time-boxed commitments. Planning only: a task
    // joins a sprint through this column and nothing about its status, assignee
    // or lock changes. One partial index keeps a company to one active sprint;
    // the result columns are the immutable record written when it closes.
    r#"
    CREATE TABLE sprints (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        goal TEXT,
        goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
        status TEXT NOT NULL,
        starts_on TEXT NOT NULL,
        ends_on TEXT NOT NULL,
        spend_cap_micros INTEGER,
        started_at TEXT,
        completed_at TEXT,
        cancelled_at TEXT,
        result_total INTEGER,
        result_done INTEGER,
        result_cancelled INTEGER,
        result_carried INTEGER,
        result_spend_micros INTEGER,
        created_by_type TEXT NOT NULL,
        created_by_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX sprints_org_status ON sprints(org_id, status, starts_on DESC);
    CREATE UNIQUE INDEX sprints_one_active ON sprints(org_id) WHERE status = 'active';

    ALTER TABLE tasks ADD COLUMN sprint_id TEXT REFERENCES sprints(id) ON DELETE SET NULL;
    CREATE INDEX tasks_sprint ON tasks(sprint_id, status);
    "#,
    // v58 — a planning task's target sprint. Kept apart from `sprint_id` so the
    // planner is never counted as committed work; `plan_submit` copies it into
    // the plan, and approving the plan creates the tasks in that sprint.
    r#"
    ALTER TABLE tasks ADD COLUMN plan_sprint_id TEXT REFERENCES sprints(id) ON DELETE SET NULL;
    "#,
    // v59 — the first run's first win and the morning brief's settings. One
    // `first_wins` row per company: its task, the agent, whether Kite resumed
    // that agent just for it (so it pauses again after), and whether the Board
    // has since started the team (then it keeps running). The brief's on/off
    // and hour are JSON beside the other per-company runtime settings.
    r#"
    CREATE TABLE first_wins (
        org_id TEXT PRIMARY KEY REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        resumed_agent INTEGER NOT NULL DEFAULT 0,
        keep_running INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL
    );
    CREATE INDEX first_wins_task ON first_wins(task_id);
    ALTER TABLE company_runtime_settings ADD COLUMN brief TEXT;
    "#,
    // v60 — repo agents: an agent bound to one repository inside a project
    // (`repo` is relative to the project folder, `.` = the folder itself), with
    // its own repo knowledge and the commit that knowledge was written at. One
    // agent per repository; ordinary agents have no row and are unchanged.
    r#"
    CREATE TABLE repo_agents (
        agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        repo TEXT NOT NULL,
        knowledge TEXT NOT NULL DEFAULT '',
        knowledge_commit TEXT,
        knowledge_updated_at TEXT,
        knowledge_updated_by_type TEXT,
        knowledge_updated_by_id TEXT,
        created_at TEXT NOT NULL
    );
    CREATE UNIQUE INDEX repo_agents_one_per_repo ON repo_agents(project_id, repo);
    CREATE INDEX repo_agents_org ON repo_agents(org_id);
    "#,
    // v61 — tasks parked on a Board approval. When a tool call waits on the
    // Board past the gate's grace, the run ends and the task is parked here
    // (blocked) so the agent is free; the decision settles the row, sends the
    // task back to work, and an approval is spent by the one call it allowed.
    r#"
    CREATE TABLE approval_waits (
        approval_id TEXT PRIMARY KEY REFERENCES approvals(id) ON DELETE CASCADE,
        org_id TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        run_id TEXT NOT NULL,
        tool TEXT NOT NULL,
        input TEXT NOT NULL,
        parked_at TEXT NOT NULL,
        settled_at TEXT,
        outcome TEXT,
        used_at TEXT
    );
    CREATE INDEX approval_waits_task ON approval_waits(task_id, settled_at);
    "#,
];
