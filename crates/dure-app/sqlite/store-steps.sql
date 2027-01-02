-- The steps that take this store from one version to the next, oldest
-- first, each with the SQL it runs on a store that every step before it
-- made. The store's tests fail while this file differs from the code,
-- and `pnpm store:write` writes it. A step that is on main never changes:
-- `pnpm store:check` compares this file with main's, numbers new steps
-- and says which need the lead.

-- version 1
CREATE TABLE IF NOT EXISTS store_metadata (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version > 0),
    min_reader_version INTEGER NOT NULL CHECK (min_reader_version > 0),
    min_writer_version INTEGER NOT NULL CHECK (min_writer_version > 0),
    migration_from_version INTEGER,
    migration_to_version INTEGER,
    migration_backup_path TEXT,
    CHECK (
        (
            migration_from_version IS NULL
            AND migration_to_version IS NULL
            AND migration_backup_path IS NULL
        )
        OR
        (
            migration_from_version IS NOT NULL
            AND migration_to_version IS NOT NULL
            AND migration_backup_path IS NOT NULL
        )
    )
);
CREATE TABLE IF NOT EXISTS projects (
    project_id TEXT PRIMARY KEY,
    root_path TEXT NOT NULL,
    display_name TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workspaces (
    workspace_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(project_id) ON DELETE RESTRICT,
    root_path TEXT NOT NULL,
    base_commit_sha TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS agents (
    agent_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id) ON DELETE RESTRICT,
    provider_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS session_bindings (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    runtime_kind_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    provider_conversation_id TEXT,
    credential_reference_id TEXT,
    binding_generation INTEGER NOT NULL CHECK (binding_generation > 0),
    bound_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS operation_events (
    event_id TEXT PRIMARY KEY,
    operation_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    body_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (operation_id, sequence)
);

-- step 1 -> 2 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS operation_receipts (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    operation_kind TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'succeeded', 'failed')),
    last_sequence INTEGER NOT NULL CHECK (last_sequence > 0),
    current_stage TEXT,
    terminal_code TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

-- step 2 -> 3 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS review_targets (
    review_id TEXT PRIMARY KEY,
    worktree_path TEXT NOT NULL,
    worktree_git_dir TEXT NOT NULL,
    base_ref TEXT NOT NULL,
    base_commit_sha TEXT NOT NULL,
    head_commit_sha TEXT NOT NULL,
    source_session_id TEXT,
    feedback_agent_id TEXT,
    created_at_ms INTEGER NOT NULL
);

-- step 3 -> 4 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS review_target_lifecycle (
    review_id TEXT PRIMARY KEY REFERENCES review_targets(review_id) ON DELETE CASCADE,
    inactive_since_ms INTEGER,
    observed_at_ms INTEGER NOT NULL,
    CHECK (inactive_since_ms IS NULL OR inactive_since_ms <= observed_at_ms)
);
INSERT INTO review_target_lifecycle (
    review_id,
    inactive_since_ms,
    observed_at_ms
)
SELECT
    review_id,
    created_at_ms,
    created_at_ms
FROM review_targets
WHERE 1
ON CONFLICT(review_id) DO NOTHING;

-- step 4 -> 5 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS plugin_apply_events (
    event_id TEXT PRIMARY KEY,
    operation_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    body_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0),
    UNIQUE (operation_id, sequence)
);
CREATE TABLE IF NOT EXISTS plugin_apply_receipts (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    plugin_id TEXT NOT NULL,
    plugin_version TEXT NOT NULL,
    operation_kind TEXT NOT NULL CHECK (operation_kind IN ('install', 'uninstall')),
    state TEXT NOT NULL CHECK (
        state IN (
            'applying',
            'inspect_before_retry',
            'recovery_required',
            'compensating',
            'succeeded'
        )
    ),
    last_sequence INTEGER NOT NULL CHECK (last_sequence > 0),
    receipt_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);

-- step 5 -> 6 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS plugin_native_ownership_events (
    revision INTEGER PRIMARY KEY AUTOINCREMENT,
    journal_event_id TEXT NOT NULL UNIQUE
        REFERENCES plugin_apply_events(event_id) ON DELETE RESTRICT,
    operation_id TEXT NOT NULL,
    step_index INTEGER NOT NULL CHECK (step_index >= 0),
    attempt INTEGER NOT NULL CHECK (attempt > 0),
    ownership_key TEXT NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('claimed', 'released')),
    body_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS plugin_native_ownership (
    ownership_key TEXT PRIMARY KEY,
    ledger_revision INTEGER NOT NULL UNIQUE
        REFERENCES plugin_native_ownership_events(revision) ON DELETE RESTRICT,
    receipt_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);

-- step 6 -> 7 (oldest reader 1, oldest writer 1)
ALTER TABLE plugin_apply_receipts RENAME TO plugin_apply_receipts_v6;
CREATE TABLE IF NOT EXISTS plugin_apply_receipts (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    plugin_id TEXT NOT NULL,
    plugin_version TEXT NOT NULL,
    operation_kind TEXT NOT NULL CHECK (operation_kind IN ('install', 'uninstall')),
    state TEXT NOT NULL CHECK (
        state IN (
            'applying',
            'inspect_before_retry',
            'recovery_required',
            'compensating',
            'compensated',
            'succeeded'
        )
    ),
    last_sequence INTEGER NOT NULL CHECK (last_sequence > 0),
    receipt_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);
INSERT INTO plugin_apply_receipts (
    operation_id,
    idempotency_key,
    plugin_id,
    plugin_version,
    operation_kind,
    state,
    last_sequence,
    receipt_json,
    created_at_ms,
    updated_at_ms
)
SELECT
    operation_id,
    idempotency_key,
    plugin_id,
    plugin_version,
    operation_kind,
    state,
    last_sequence,
    receipt_json,
    created_at_ms,
    updated_at_ms
FROM plugin_apply_receipts_v6;
DROP TABLE plugin_apply_receipts_v6;

-- step 7 -> 8 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_checkpoints (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    checkpoint_text TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_by_session_id TEXT NOT NULL,
    updated_by_binding_generation INTEGER NOT NULL
        CHECK (updated_by_binding_generation > 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS agent_checkpoint_receipts (
    idempotency_key TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    binding_generation INTEGER NOT NULL CHECK (binding_generation > 0),
    expected_revision INTEGER NOT NULL CHECK (expected_revision >= 0),
    checkpoint_text TEXT NOT NULL,
    result_revision INTEGER NOT NULL CHECK (result_revision > 0),
    result_updated_at_ms INTEGER NOT NULL CHECK (result_updated_at_ms >= 0)
);

-- step 8 -> 9 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_checkpoints (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    checkpoint_text TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_by_session_id TEXT NOT NULL,
    updated_by_binding_generation INTEGER NOT NULL
        CHECK (updated_by_binding_generation > 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS agent_checkpoint_receipts (
    idempotency_key TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    binding_generation INTEGER NOT NULL CHECK (binding_generation > 0),
    expected_revision INTEGER NOT NULL CHECK (expected_revision >= 0),
    checkpoint_text TEXT NOT NULL,
    result_revision INTEGER NOT NULL CHECK (result_revision > 0),
    result_updated_at_ms INTEGER NOT NULL CHECK (result_updated_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS plugin_native_target_bindings (
    physical_target_key TEXT PRIMARY KEY,
    role TEXT NOT NULL CHECK (role IN ('profile_root', 'workspace_root')),
    canonical_path_identity TEXT NOT NULL UNIQUE,
    filesystem_object_identity TEXT NOT NULL UNIQUE,
    authority_generation_identity TEXT NOT NULL,
    authority_identity TEXT NOT NULL,
    binding_identity TEXT NOT NULL,
    bound_by_operation_id TEXT NOT NULL,
    bound_by_event_id TEXT NOT NULL
        REFERENCES plugin_apply_events(event_id) ON DELETE RESTRICT,
    bound_at_ms INTEGER NOT NULL CHECK (bound_at_ms >= 0)
);

-- step 9 -> 10 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_checkpoint_binding_authorities (
    agent_id TEXT PRIMARY KEY REFERENCES session_bindings(agent_id) ON DELETE CASCADE,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    session_id TEXT NOT NULL,
    runtime_workspace_id TEXT NOT NULL,
    runner_principal TEXT NOT NULL,
    runner_instance TEXT NOT NULL,
    channel_epoch TEXT NOT NULL,
    host_instance_id TEXT NOT NULL,
    terminal_epoch TEXT NOT NULL,
    binding_generation INTEGER NOT NULL CHECK (binding_generation > 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);

-- step 10 -> 11 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS client_view_authorities (
    tenant_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    client_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    client_generation INTEGER NOT NULL CHECK (client_generation > 0),
    client_instance_id TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    PRIMARY KEY (tenant_id, user_id, client_id)
);
CREATE TABLE IF NOT EXISTS client_view_generation_receipts (
    idempotency_key TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    tenant_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    client_id TEXT NOT NULL,
    expected_generation INTEGER NOT NULL CHECK (expected_generation >= 0),
    expected_instance_id TEXT,
    next_instance_id TEXT NOT NULL,
    result_generation INTEGER NOT NULL CHECK (result_generation > 0),
    result_updated_at_ms INTEGER NOT NULL CHECK (result_updated_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS client_views (
    tenant_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    client_id TEXT NOT NULL,
    view_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    client_generation INTEGER NOT NULL CHECK (client_generation > 0),
    client_instance_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    presentation_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    PRIMARY KEY (tenant_id, user_id, client_id, view_id),
    FOREIGN KEY (tenant_id, user_id, client_id)
        REFERENCES client_view_authorities(tenant_id, user_id, client_id)
        ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS client_view_write_receipts (
    idempotency_key TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    tenant_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    client_id TEXT NOT NULL,
    client_generation INTEGER NOT NULL CHECK (client_generation > 0),
    client_instance_id TEXT NOT NULL,
    view_id TEXT NOT NULL,
    expected_revision INTEGER NOT NULL CHECK (expected_revision >= 0),
    presentation_json TEXT NOT NULL,
    result_revision INTEGER NOT NULL CHECK (result_revision > 0),
    result_updated_at_ms INTEGER NOT NULL CHECK (result_updated_at_ms >= 0)
);

-- step 11 -> 12 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_spawn_events (
    event_id TEXT PRIMARY KEY,
    operation_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    plan_token TEXT NOT NULL,
    idempotency_key TEXT UNIQUE,
    body_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0),
    UNIQUE (operation_id, sequence),
    CHECK (
        (sequence = 1 AND idempotency_key IS NOT NULL)
        OR (sequence > 1 AND idempotency_key IS NULL)
    )
);
CREATE TABLE IF NOT EXISTS agent_spawn_receipts (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    plan_token TEXT NOT NULL,
    state TEXT NOT NULL CHECK (
        state IN (
            'applying',
            'ready_to_succeed',
            'inspect_before_retry',
            'retry_required',
            'prompt_delivery_uncertain',
            'succeeded',
            'failed',
            'manual_intervention_required'
        )
    ),
    last_sequence INTEGER NOT NULL CHECK (last_sequence > 0),
    receipt_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);

-- step 12 -> 13 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS workflow_runs (
    run_id TEXT PRIMARY KEY,
    contribution_id TEXT NOT NULL,
    coordinator_agent_id TEXT NOT NULL,
    coordinator_session_id TEXT NOT NULL,
    coordinator_binding_generation INTEGER NOT NULL
        CHECK (coordinator_binding_generation > 0),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS workflow_tasks (
    task_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES workflow_runs(run_id) ON DELETE RESTRICT,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    summary TEXT NOT NULL,
    instructions TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('dispatched', 'completed')),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);
CREATE TABLE IF NOT EXISTS workflow_dispatches (
    dispatch_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES workflow_tasks(task_id) ON DELETE RESTRICT,
    provider_id TEXT NOT NULL,
    runtime_kind_id TEXT NOT NULL,
    target_reference TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    state TEXT NOT NULL CHECK (state IN ('starting', 'completed')),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    UNIQUE (task_id, generation)
);
CREATE TABLE IF NOT EXISTS workflow_delegate_once_receipts (
    idempotency_key TEXT PRIMARY KEY,
    request_digest TEXT NOT NULL UNIQUE,
    run_id TEXT NOT NULL UNIQUE REFERENCES workflow_runs(run_id) ON DELETE RESTRICT,
    task_id TEXT NOT NULL UNIQUE REFERENCES workflow_tasks(task_id) ON DELETE RESTRICT,
    dispatch_id TEXT NOT NULL UNIQUE
        REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT
);

-- step 13 -> 14 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS workflow_dispatch_launches (
    dispatch_id TEXT PRIMARY KEY
        REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    launch_idempotency_key TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (state IN ('starting', 'active', 'start_failed')),
    session_id TEXT,
    workspace_id TEXT,
    provider_id TEXT,
    runner_principal TEXT,
    runner_instance TEXT,
    channel_epoch TEXT,
    host_instance_id TEXT,
    terminal_epoch TEXT,
    start_error_code TEXT,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    CHECK (
        (
            state = 'starting'
            AND session_id IS NULL
            AND workspace_id IS NULL
            AND provider_id IS NULL
            AND runner_principal IS NULL
            AND runner_instance IS NULL
            AND channel_epoch IS NULL
            AND host_instance_id IS NULL
            AND terminal_epoch IS NULL
            AND start_error_code IS NULL
        )
        OR
        (
            state = 'active'
            AND session_id IS NOT NULL
            AND workspace_id IS NOT NULL
            AND provider_id IS NOT NULL
            AND runner_principal IS NOT NULL
            AND runner_instance IS NOT NULL
            AND channel_epoch IS NOT NULL
            AND host_instance_id IS NOT NULL
            AND terminal_epoch IS NOT NULL
            AND start_error_code IS NULL
        )
        OR
        (
            state = 'start_failed'
            AND session_id IS NULL
            AND workspace_id IS NULL
            AND provider_id IS NULL
            AND runner_principal IS NULL
            AND runner_instance IS NULL
            AND channel_epoch IS NULL
            AND host_instance_id IS NULL
            AND terminal_epoch IS NULL
            AND start_error_code IS NOT NULL
        )
    )
);
INSERT INTO workflow_dispatch_launches (
    dispatch_id,
    launch_idempotency_key,
    state,
    start_error_code,
    updated_at_ms
)
SELECT
    dispatch_id,
    'workflow:' || dispatch_id,
    CASE WHEN state = 'completed' THEN 'start_failed' ELSE 'starting' END,
    CASE
        WHEN state = 'completed' THEN 'legacy_session_generation_unavailable'
        ELSE NULL
    END,
    updated_at_ms
FROM workflow_dispatches
WHERE 1
ON CONFLICT(dispatch_id) DO NOTHING;

-- step 14 -> 15 (oldest reader 1, oldest writer 1)
ALTER TABLE workflow_dispatch_launches RENAME TO workflow_dispatch_launches_v13;
CREATE TABLE IF NOT EXISTS workflow_dispatch_launches (
    dispatch_id TEXT PRIMARY KEY
        REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    launch_idempotency_key TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (state IN ('starting', 'active', 'start_failed')),
    session_id TEXT,
    workspace_id TEXT,
    provider_id TEXT,
    runner_principal TEXT,
    runner_instance TEXT,
    channel_epoch TEXT,
    host_instance_id TEXT,
    terminal_epoch TEXT,
    start_error_code TEXT,
    prompt_delivery_idempotency_key TEXT UNIQUE,
    prompt_delivery_state TEXT CHECK (
        prompt_delivery_state IN ('pending', 'uncertain', 'written_to_pty', 'failed')
    ),
    prompt_delivery_evidence_json TEXT,
    prompt_delivery_error_code TEXT,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    CHECK (
        (
            state = 'starting'
            AND session_id IS NULL
            AND workspace_id IS NULL
            AND provider_id IS NULL
            AND runner_principal IS NULL
            AND runner_instance IS NULL
            AND channel_epoch IS NULL
            AND host_instance_id IS NULL
            AND terminal_epoch IS NULL
            AND start_error_code IS NULL
            AND prompt_delivery_idempotency_key IS NULL
            AND prompt_delivery_state IS NULL
            AND prompt_delivery_evidence_json IS NULL
            AND prompt_delivery_error_code IS NULL
        )
        OR
        (
            state = 'active'
            AND session_id IS NOT NULL
            AND workspace_id IS NOT NULL
            AND provider_id IS NOT NULL
            AND runner_principal IS NOT NULL
            AND runner_instance IS NOT NULL
            AND channel_epoch IS NOT NULL
            AND host_instance_id IS NOT NULL
            AND terminal_epoch IS NOT NULL
            AND start_error_code IS NULL
            AND prompt_delivery_idempotency_key IS NOT NULL
            AND (
                (
                    prompt_delivery_state IN ('pending', 'uncertain')
                    AND prompt_delivery_evidence_json IS NULL
                    AND prompt_delivery_error_code IS NULL
                )
                OR
                (
                    prompt_delivery_state = 'written_to_pty'
                    AND prompt_delivery_evidence_json IS NOT NULL
                    AND prompt_delivery_error_code IS NULL
                )
                OR
                (
                    prompt_delivery_state = 'failed'
                    AND prompt_delivery_evidence_json IS NULL
                    AND prompt_delivery_error_code IS NOT NULL
                )
            )
        )
        OR
        (
            state = 'start_failed'
            AND session_id IS NULL
            AND workspace_id IS NULL
            AND provider_id IS NULL
            AND runner_principal IS NULL
            AND runner_instance IS NULL
            AND channel_epoch IS NULL
            AND host_instance_id IS NULL
            AND terminal_epoch IS NULL
            AND start_error_code IS NOT NULL
            AND prompt_delivery_idempotency_key IS NULL
            AND prompt_delivery_state IS NULL
            AND prompt_delivery_evidence_json IS NULL
            AND prompt_delivery_error_code IS NULL
        )
    )
);
INSERT INTO workflow_dispatch_launches (
    dispatch_id,
    launch_idempotency_key,
    state,
    session_id,
    workspace_id,
    provider_id,
    runner_principal,
    runner_instance,
    channel_epoch,
    host_instance_id,
    terminal_epoch,
    start_error_code,
    prompt_delivery_idempotency_key,
    prompt_delivery_state,
    updated_at_ms
)
SELECT
    dispatch_id,
    launch_idempotency_key,
    state,
    session_id,
    workspace_id,
    provider_id,
    runner_principal,
    runner_instance,
    channel_epoch,
    host_instance_id,
    terminal_epoch,
    start_error_code,
    CASE WHEN state = 'active' THEN 'prompt:' || launch_idempotency_key ELSE NULL END,
    CASE WHEN state = 'active' THEN 'uncertain' ELSE NULL END,
    updated_at_ms
FROM workflow_dispatch_launches_v13;
DROP TABLE workflow_dispatch_launches_v13;

-- step 15 -> 16 (oldest reader 1, oldest writer 1)

-- step 16 -> 17 (oldest reader 1, oldest writer 1)
ALTER TABLE workflow_dispatches ADD COLUMN completion_result TEXT;

-- step 17 -> 18 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS workflow_interaction_authorities (
    dispatch_id TEXT PRIMARY KEY
        REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    authority_key TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id) ON DELETE RESTRICT,
    tenant_ref TEXT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    blocked_by TEXT,
    interaction_capability TEXT NOT NULL,
    completion_capability TEXT NOT NULL,
    worker_endpoint_json TEXT NOT NULL,
    worker_session_json TEXT NOT NULL,
    coordinator_grant_json TEXT NOT NULL,
    deadline_json TEXT,
    coordinator_reply_capability TEXT NOT NULL,
    negotiation_idempotency_key TEXT NOT NULL,
    negotiation_digest TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    UNIQUE (authority_key, dispatch_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_interactions (
    authority_key TEXT NOT NULL,
    interaction_id TEXT NOT NULL,
    dispatch_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (authority_key, interaction_id),
    FOREIGN KEY (authority_key, dispatch_id)
        REFERENCES workflow_interaction_authorities(authority_key, dispatch_id)
        ON DELETE RESTRICT
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_interaction_events (
    authority_key TEXT NOT NULL,
    cursor INTEGER NOT NULL CHECK (cursor > 0),
    event_json TEXT NOT NULL,
    PRIMARY KEY (authority_key, cursor)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_interaction_deliveries (
    authority_key TEXT NOT NULL,
    receipt_id TEXT NOT NULL,
    event_cursor INTEGER NOT NULL CHECK (event_cursor > 0),
    delivery_json TEXT NOT NULL,
    wake_held_at_ms INTEGER,
    PRIMARY KEY (authority_key, receipt_id),
    FOREIGN KEY (authority_key, event_cursor)
        REFERENCES workflow_interaction_events(authority_key, cursor) ON DELETE RESTRICT
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_interaction_idempotency (
    authority_key TEXT NOT NULL,
    operation_key TEXT NOT NULL,
    entry_json TEXT NOT NULL,
    PRIMARY KEY (authority_key, operation_key)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_interaction_acknowledgements (
    authority_key TEXT NOT NULL,
    operation_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    PRIMARY KEY (authority_key, operation_key)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS workflow_interaction_cursors (
    authority_key TEXT PRIMARY KEY,
    next_cursor INTEGER NOT NULL CHECK (next_cursor > 0)
) WITHOUT ROWID;

-- step 18 -> 19 (oldest reader 1, oldest writer 1)
ALTER TABLE workflow_dispatch_launches RENAME TO workflow_dispatch_launches_v18;
CREATE TABLE IF NOT EXISTS workflow_dispatch_launches (
    dispatch_id TEXT PRIMARY KEY
        REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    launch_idempotency_key TEXT NOT NULL UNIQUE,
    delivery_mode TEXT NOT NULL DEFAULT 'pty_prompt'
        CHECK (delivery_mode IN ('pty_prompt', 'durable_inbox')),
    state TEXT NOT NULL CHECK (state IN ('starting', 'active', 'start_failed')),
    session_id TEXT,
    workspace_id TEXT,
    provider_id TEXT,
    runner_principal TEXT,
    runner_instance TEXT,
    channel_epoch TEXT,
    host_instance_id TEXT,
    terminal_epoch TEXT,
    start_error_code TEXT,
    prompt_delivery_idempotency_key TEXT UNIQUE,
    prompt_delivery_state TEXT CHECK (
        prompt_delivery_state IN ('pending', 'uncertain', 'written_to_pty', 'failed')
    ),
    prompt_delivery_evidence_json TEXT,
    prompt_delivery_error_code TEXT,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    CHECK (
        (
            state = 'starting'
            AND delivery_mode = 'pty_prompt'
            AND session_id IS NULL
            AND workspace_id IS NULL
            AND provider_id IS NULL
            AND runner_principal IS NULL
            AND runner_instance IS NULL
            AND channel_epoch IS NULL
            AND host_instance_id IS NULL
            AND terminal_epoch IS NULL
            AND start_error_code IS NULL
            AND prompt_delivery_idempotency_key IS NULL
            AND prompt_delivery_state IS NULL
            AND prompt_delivery_evidence_json IS NULL
            AND prompt_delivery_error_code IS NULL
        )
        OR
        (
            state = 'active'
            AND session_id IS NOT NULL
            AND workspace_id IS NOT NULL
            AND provider_id IS NOT NULL
            AND runner_principal IS NOT NULL
            AND runner_instance IS NOT NULL
            AND channel_epoch IS NOT NULL
            AND host_instance_id IS NOT NULL
            AND terminal_epoch IS NOT NULL
            AND start_error_code IS NULL
            AND (
                (
                    delivery_mode = 'durable_inbox'
                    AND prompt_delivery_idempotency_key IS NULL
                    AND prompt_delivery_state IS NULL
                    AND prompt_delivery_evidence_json IS NULL
                    AND prompt_delivery_error_code IS NULL
                )
                OR
                (
                    delivery_mode = 'pty_prompt'
                    AND prompt_delivery_idempotency_key IS NOT NULL
                    AND (
                        (
                            prompt_delivery_state IN ('pending', 'uncertain')
                            AND prompt_delivery_evidence_json IS NULL
                            AND prompt_delivery_error_code IS NULL
                        )
                        OR
                        (
                            prompt_delivery_state = 'written_to_pty'
                            AND prompt_delivery_evidence_json IS NOT NULL
                            AND prompt_delivery_error_code IS NULL
                        )
                        OR
                        (
                            prompt_delivery_state = 'failed'
                            AND prompt_delivery_evidence_json IS NULL
                            AND prompt_delivery_error_code IS NOT NULL
                        )
                    )
                )
            )
        )
        OR
        (
            state = 'start_failed'
            AND delivery_mode = 'pty_prompt'
            AND session_id IS NULL
            AND workspace_id IS NULL
            AND provider_id IS NULL
            AND runner_principal IS NULL
            AND runner_instance IS NULL
            AND channel_epoch IS NULL
            AND host_instance_id IS NULL
            AND terminal_epoch IS NULL
            AND start_error_code IS NOT NULL
            AND prompt_delivery_idempotency_key IS NULL
            AND prompt_delivery_state IS NULL
            AND prompt_delivery_evidence_json IS NULL
            AND prompt_delivery_error_code IS NULL
        )
    )
);
INSERT INTO workflow_dispatch_launches (
    dispatch_id,
    launch_idempotency_key,
    delivery_mode,
    state,
    session_id,
    workspace_id,
    provider_id,
    runner_principal,
    runner_instance,
    channel_epoch,
    host_instance_id,
    terminal_epoch,
    start_error_code,
    prompt_delivery_idempotency_key,
    prompt_delivery_state,
    prompt_delivery_evidence_json,
    prompt_delivery_error_code,
    updated_at_ms
)
SELECT
    dispatch_id,
    launch_idempotency_key,
    'pty_prompt',
    state,
    session_id,
    workspace_id,
    provider_id,
    runner_principal,
    runner_instance,
    channel_epoch,
    host_instance_id,
    terminal_epoch,
    start_error_code,
    prompt_delivery_idempotency_key,
    prompt_delivery_state,
    prompt_delivery_evidence_json,
    prompt_delivery_error_code,
    updated_at_ms
FROM workflow_dispatch_launches_v18;
DROP TABLE workflow_dispatch_launches_v18;

-- step 19 -> 20 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS schedules (
    schedule_id TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    revision INTEGER NOT NULL CHECK (revision > 0),
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    expression TEXT NOT NULL,
    timezone TEXT NOT NULL,
    run_template_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    deleted_at_ms INTEGER CHECK (deleted_at_ms >= updated_at_ms),
    admitted_through_ms INTEGER CHECK (
        admitted_through_ms IS NULL
        OR (admitted_through_ms >= 0 AND admitted_through_ms % 60000 = 0)
    )
);
CREATE TABLE IF NOT EXISTS schedule_mutation_receipts (
    idempotency_key TEXT PRIMARY KEY,
    request_digest TEXT NOT NULL,
    mutation_kind TEXT NOT NULL CHECK (mutation_kind IN ('put', 'delete')),
    schedule_id TEXT NOT NULL,
    result_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS schedule_occurrences (
    schedule_id TEXT NOT NULL REFERENCES schedules(schedule_id) ON DELETE RESTRICT,
    scheduled_for_ms INTEGER NOT NULL CHECK (scheduled_for_ms >= 0),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    schedule_revision INTEGER NOT NULL CHECK (schedule_revision > 0),
    idempotency_key TEXT NOT NULL UNIQUE,
    run_template_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'succeeded', 'failed')),
    operation_id TEXT,
    error_code TEXT,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    PRIMARY KEY (schedule_id, scheduled_for_ms),
    CHECK (
        (state = 'running' AND operation_id IS NULL AND error_code IS NULL)
        OR (state = 'succeeded' AND operation_id IS NOT NULL AND error_code IS NULL)
        OR (state = 'failed' AND error_code IS NOT NULL)
    )
);

-- step 20 -> 21 (oldest reader 1, oldest writer 1)
UPDATE schedules
SET admitted_through_ms = (
    SELECT MAX(schedule_occurrences.scheduled_for_ms)
    FROM schedule_occurrences
    WHERE schedule_occurrences.schedule_id = schedules.schedule_id
)
WHERE EXISTS (
    SELECT 1
    FROM schedule_occurrences
    WHERE schedule_occurrences.schedule_id = schedules.schedule_id
);
DELETE FROM schedule_occurrences
WHERE rowid IN (
    SELECT rowid
    FROM (
        SELECT
            rowid,
            ROW_NUMBER() OVER (
                PARTITION BY schedule_id
                ORDER BY scheduled_for_ms DESC
            ) AS retention_rank
        FROM schedule_occurrences
        WHERE state != 'running'
    )
    WHERE retention_rank > 256
);
CREATE INDEX IF NOT EXISTS schedule_occurrences_pending_idx
ON schedule_occurrences (scheduled_for_ms, schedule_id)
WHERE state = 'running';

-- step 21 -> 22 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS provider_launch_defaults (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    revision INTEGER NOT NULL CHECK (revision > 0),
    defaults_json TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS provider_launch_defaults_put_receipts (
    idempotency_key TEXT PRIMARY KEY,
    request_json TEXT NOT NULL,
    receipt_json TEXT NOT NULL
);

-- step 22 -> 23 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_interaction_sessions (
    interaction_session_id TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    agent_id TEXT NOT NULL UNIQUE REFERENCES agents(agent_id) ON DELETE CASCADE,
    provider_id TEXT NOT NULL,
    execution_profile_json TEXT NOT NULL,
    provider_conversation_ref TEXT,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    timeline_epoch TEXT NOT NULL,
    binding_revision INTEGER NOT NULL CHECK (binding_revision > 0),
    history_complete INTEGER NOT NULL CHECK (history_complete IN (0, 1)),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);
CREATE TABLE IF NOT EXISTS agent_provider_streams (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    committed_through_sequence INTEGER NOT NULL CHECK (committed_through_sequence >= 0),
    pending_snapshot_through_sequence INTEGER NOT NULL DEFAULT 0
        CHECK (pending_snapshot_through_sequence >= 0),
    retired_at_ms INTEGER CHECK (retired_at_ms IS NULL OR retired_at_ms >= 0),
    PRIMARY KEY (interaction_session_id, runtime_generation, provider_epoch)
);
CREATE TABLE IF NOT EXISTS agent_timeline_rows (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    timeline_epoch TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    item_id TEXT NOT NULL,
    turn_id TEXT,
    client_message_id TEXT,
    provider_message_id TEXT,
    body_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    PRIMARY KEY (interaction_session_id, timeline_epoch, sequence),
    UNIQUE (interaction_session_id, item_id)
);
CREATE TABLE IF NOT EXISTS agent_timeline_live_text (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    stream_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('assistant', 'reasoning', 'tool_input')),
    text_value TEXT NOT NULL,
    turn_id TEXT,
    client_message_id TEXT,
    provider_message_id TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    PRIMARY KEY (interaction_session_id, stream_id),
    UNIQUE (interaction_session_id, item_id)
);
CREATE TABLE IF NOT EXISTS agent_timeline_source_receipts (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    provider_sequence INTEGER NOT NULL CHECK (provider_sequence > 0),
    event_fingerprint TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0),
    PRIMARY KEY (
        interaction_session_id,
        runtime_generation,
        provider_epoch,
        provider_sequence
    )
);
CREATE TABLE IF NOT EXISTS agent_provider_gaps (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    requested_after_sequence INTEGER NOT NULL CHECK (requested_after_sequence >= 0),
    dropped_through_sequence INTEGER NOT NULL
        CHECK (dropped_through_sequence > requested_after_sequence),
    receipt_json TEXT NOT NULL,
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms >= 0),
    PRIMARY KEY (
        interaction_session_id,
        runtime_generation,
        provider_epoch,
        requested_after_sequence,
        dropped_through_sequence
    )
);
CREATE TABLE IF NOT EXISTS agent_pending_requests (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('permission', 'question')),
    turn_id TEXT,
    client_message_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    origin_provider_sequence INTEGER NOT NULL CHECK (origin_provider_sequence >= 0),
    state TEXT NOT NULL CHECK (state IN ('pending', 'resolved', 'canceled', 'stale')),
    outcome_json TEXT,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    PRIMARY KEY (interaction_session_id, request_id)
);
CREATE INDEX IF NOT EXISTS agent_pending_requests_current_idx
ON agent_pending_requests (
    interaction_session_id,
    runtime_generation,
    provider_epoch,
    state,
    created_at_ms,
    request_id
);
CREATE TABLE IF NOT EXISTS agent_turn_effects (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    intent_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('prepared', 'accepted', 'failed', 'uncertain')),
    provider_receipt_json TEXT,
    timeline_sequence INTEGER NOT NULL CHECK (timeline_sequence > 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    PRIMARY KEY (interaction_session_id, client_message_id)
);
CREATE TABLE IF NOT EXISTS agent_pending_answer_effects (
    idempotency_key TEXT PRIMARY KEY,
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    intent_json TEXT NOT NULL,
    request_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('prepared', 'succeeded', 'failed')),
    provider_receipt_json TEXT,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);

-- step 23 -> 24 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS provider_credential_profiles (
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    profile_directory_name TEXT NOT NULL,
    credential_generation TEXT NOT NULL,
    profile_device TEXT NOT NULL,
    profile_inode TEXT NOT NULL,
    PRIMARY KEY (provider_id, reference_id),
    UNIQUE (provider_id, profile_directory_name)
);

-- step 24 -> 25 (oldest reader 1, oldest writer 1)
UPDATE agents
SET provider_id = substr(provider_id, length('provider.') + 1)
WHERE provider_id GLOB 'provider.?*';

-- step 25 -> 26 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_runtime_selections (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    provider_id TEXT NOT NULL,
    interaction_profile TEXT NOT NULL
        CHECK (interaction_profile IN ('native_cli', 'structured_protocol')),
    revision INTEGER NOT NULL CHECK (revision > 0),
    selected_by_operation_id TEXT UNIQUE,
    selection_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    CHECK (
        (revision = 1 AND selected_by_operation_id IS NULL)
        OR (revision > 1 AND selected_by_operation_id IS NOT NULL)
    )
);
CREATE TABLE IF NOT EXISTS agent_runtime_transitions (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (
        state IN (
            'admitted',
            'source_retained',
            'source_stopped',
            'repair_required',
            'target_started',
            'committed',
            'superseded'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    record_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    CHECK ((state = 'admitted' AND journal_revision = 1) OR state != 'admitted')
);
CREATE UNIQUE INDEX IF NOT EXISTS agent_runtime_transitions_active_idx
ON agent_runtime_transitions (agent_id)
WHERE state NOT IN ('committed', 'source_retained', 'superseded');

-- step 26 -> 27 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_runtime_closes (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('admitted', 'source_retained', 'stopped')),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    record_json TEXT NOT NULL,
    removal_json TEXT,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    CHECK (
        (state = 'admitted' AND journal_revision = 1)
        OR (state IN ('source_retained', 'stopped') AND journal_revision = 2)
    )
);
CREATE UNIQUE INDEX IF NOT EXISTS agent_runtime_closes_active_idx
ON agent_runtime_closes (
    agent_id,
    CAST(json_extract(record_json, '$.intent.source.revision') AS INTEGER)
)
WHERE state != 'source_retained';

-- step 27 -> 28 (oldest reader 1, oldest writer 1)
ALTER TABLE agent_pending_answer_effects RENAME TO agent_pending_answer_effects_v27;
CREATE TABLE IF NOT EXISTS agent_pending_answer_effects (
    idempotency_key TEXT PRIMARY KEY,
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    runtime_generation TEXT NOT NULL,
    provider_epoch TEXT NOT NULL,
    intent_json TEXT NOT NULL,
    request_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('prepared', 'succeeded', 'failed', 'uncertain')),
    provider_receipt_json TEXT,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);
INSERT INTO agent_pending_answer_effects (
    idempotency_key,
    interaction_session_id,
    request_id,
    runtime_generation,
    provider_epoch,
    intent_json,
    request_json,
    state,
    provider_receipt_json,
    updated_at_ms
)
SELECT
    idempotency_key,
    interaction_session_id,
    request_id,
    runtime_generation,
    provider_epoch,
    intent_json,
    request_json,
    state,
    provider_receipt_json,
    updated_at_ms
FROM agent_pending_answer_effects_v27;
DROP TABLE agent_pending_answer_effects_v27;

-- step 28 -> 29 (oldest reader 1, oldest writer 1)
DROP INDEX IF EXISTS agent_runtime_transitions_active_idx;
DROP INDEX IF EXISTS agent_runtime_closes_active_idx;
ALTER TABLE agent_runtime_transitions RENAME TO agent_runtime_transitions_v28;
ALTER TABLE agent_runtime_closes RENAME TO agent_runtime_closes_v28;
CREATE TABLE IF NOT EXISTS agent_runtime_transitions (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (
        state IN (
            'admitted',
            'source_retained',
            'source_stopped',
            'repair_required',
            'target_started',
            'committed',
            'superseded'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    record_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    CHECK ((state = 'admitted' AND journal_revision = 1) OR state != 'admitted')
);
CREATE TABLE IF NOT EXISTS agent_runtime_closes (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('admitted', 'source_retained', 'stopped')),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    record_json TEXT NOT NULL,
    removal_json TEXT,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    CHECK (
        (state = 'admitted' AND journal_revision = 1)
        OR (state IN ('source_retained', 'stopped') AND journal_revision = 2)
    )
);
INSERT INTO agent_runtime_transitions (
    operation_id,
    idempotency_key,
    agent_id,
    state,
    journal_revision,
    record_json,
    created_at_ms,
    updated_at_ms
)
SELECT
    operation_id,
    idempotency_key,
    agent_id,
    state,
    journal_revision,
    record_json,
    created_at_ms,
    updated_at_ms
FROM agent_runtime_transitions_v28;
INSERT INTO agent_runtime_closes (
    operation_id,
    idempotency_key,
    agent_id,
    state,
    journal_revision,
    record_json,
    created_at_ms,
    updated_at_ms
)
SELECT
    operation_id,
    idempotency_key,
    agent_id,
    state,
    journal_revision,
    record_json,
    created_at_ms,
    updated_at_ms
FROM agent_runtime_closes_v28;
DROP TABLE agent_runtime_transitions_v28;
DROP TABLE agent_runtime_closes_v28;
CREATE UNIQUE INDEX IF NOT EXISTS agent_runtime_transitions_active_idx
ON agent_runtime_transitions (agent_id)
WHERE state NOT IN ('committed', 'source_retained', 'superseded');
CREATE UNIQUE INDEX IF NOT EXISTS agent_runtime_closes_active_idx
ON agent_runtime_closes (
    agent_id,
    CAST(json_extract(record_json, '$.intent.source.revision') AS INTEGER)
)
WHERE state != 'source_retained';

-- step 29 -> 30 (oldest reader 1, oldest writer 1)
DROP INDEX IF EXISTS agent_runtime_transitions_active_idx;
ALTER TABLE agent_runtime_transitions RENAME TO agent_runtime_transitions_v29;
CREATE TABLE IF NOT EXISTS agent_runtime_transitions (
    operation_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (
        state IN (
            'admitted',
            'source_retained',
            'source_stopped',
            'repair_required',
            'target_started',
            'committed',
            'superseded'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    record_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    CHECK ((state = 'admitted' AND journal_revision = 1) OR state != 'admitted')
);
INSERT INTO agent_runtime_transitions (
    operation_id,
    idempotency_key,
    agent_id,
    state,
    journal_revision,
    record_json,
    created_at_ms,
    updated_at_ms
)
SELECT
    operation_id,
    idempotency_key,
    agent_id,
    state,
    journal_revision,
    record_json,
    created_at_ms,
    updated_at_ms
FROM agent_runtime_transitions_v29;
DROP TABLE agent_runtime_transitions_v29;
CREATE UNIQUE INDEX IF NOT EXISTS agent_runtime_transitions_active_idx
ON agent_runtime_transitions (agent_id)
WHERE state NOT IN ('committed', 'source_retained', 'superseded');

-- step 30 -> 31 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_runtime_native_rehost_receipts (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    operation_id TEXT NOT NULL UNIQUE,
    selection_revision INTEGER NOT NULL CHECK (selection_revision > 1),
    source_session_id TEXT NOT NULL,
    source_workspace_id TEXT NOT NULL,
    source_runner_principal TEXT NOT NULL,
    source_runner_instance TEXT NOT NULL,
    source_channel_epoch TEXT NOT NULL,
    source_host_instance_id TEXT NOT NULL,
    source_terminal_epoch TEXT NOT NULL,
    session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    launch_idempotency_key TEXT NOT NULL,
    provider_launch_reference TEXT,
    committed_at_ms INTEGER NOT NULL CHECK (committed_at_ms >= 0)
);

-- step 31 -> 32 (oldest reader 1, oldest writer 1)
ALTER TABLE agent_spawn_events RENAME TO agent_spawn_events_v31;
CREATE TABLE IF NOT EXISTS agent_spawn_events (
    event_id TEXT PRIMARY KEY,
    operation_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    plan_token TEXT NOT NULL,
    idempotency_key TEXT UNIQUE,
    agent_id TEXT UNIQUE,
    body_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL CHECK (recorded_at_ms >= 0),
    UNIQUE (operation_id, sequence),
    CHECK (
        (
            sequence = 1
            AND idempotency_key IS NOT NULL
            AND agent_id IS NOT NULL
        )
        OR
        (
            sequence > 1
            AND idempotency_key IS NULL
            AND agent_id IS NULL
        )
    )
);
INSERT INTO agent_spawn_events (
    event_id,
    operation_id,
    sequence,
    plan_token,
    idempotency_key,
    agent_id,
    body_json,
    recorded_at_ms
)
SELECT
    event_id,
    operation_id,
    sequence,
    plan_token,
    idempotency_key,
    CASE
        WHEN sequence = 1 THEN json_extract(body_json, '$.plan.agentId')
        ELSE NULL
    END,
    body_json,
    recorded_at_ms
FROM agent_spawn_events_v31;
DROP TABLE agent_spawn_events_v31;

-- step 32 -> 33 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_dispatch_stops (
    operation_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE RESTRICT,
    spawn_operation_id TEXT NOT NULL,
    plan_token TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (
        state IN (
            'planned',
            'authorized',
            'succeeded',
            'source_retained',
            'workspace_replaced'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    runtime_selection_json TEXT NOT NULL,
    runtime_authority_json TEXT NOT NULL,
    owned_checkout_json TEXT NOT NULL,
    runtime_close_operation_id TEXT UNIQUE
        REFERENCES agent_runtime_closes(operation_id) ON DELETE RESTRICT,
    terminal_workspace_receipt_json TEXT,
    planned_at_ms INTEGER NOT NULL CHECK (planned_at_ms >= 0),
    authorized_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= planned_at_ms),
    CHECK (
        (
            state = 'planned'
            AND journal_revision = 1
            AND runtime_close_operation_id IS NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NULL
        )
        OR (
            state = 'authorized'
            AND journal_revision = 2
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'succeeded'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NOT NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state IN ('source_retained', 'workspace_replaced')
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
    ),
    CHECK (authorized_at_ms IS NULL OR (
        authorized_at_ms >= planned_at_ms AND updated_at_ms >= authorized_at_ms
    ))
);
CREATE UNIQUE INDEX IF NOT EXISTS agent_dispatch_stops_active_agent_idx
ON agent_dispatch_stops (agent_id)
WHERE state IN ('planned', 'authorized');
CREATE UNIQUE INDEX IF NOT EXISTS agent_dispatch_stops_active_spawn_idx
ON agent_dispatch_stops (spawn_operation_id)
WHERE state IN ('planned', 'authorized');
CREATE INDEX IF NOT EXISTS agent_dispatch_stops_spawn_history_idx
ON agent_dispatch_stops (spawn_operation_id, planned_at_ms DESC, operation_id DESC);
CREATE INDEX IF NOT EXISTS agent_dispatch_stops_recovery_idx
ON agent_dispatch_stops (state, updated_at_ms, operation_id);
ALTER TABLE workflow_dispatch_launches ADD COLUMN effective_launch_idempotency_key TEXT;
UPDATE workflow_dispatch_launches
SET effective_launch_idempotency_key = launch_idempotency_key
WHERE state = 'active'
  AND delivery_mode = 'pty_prompt'
  AND session_id = 'workflow-' || substr(dispatch_id, 10, 32);

-- step 33 -> 34 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_dispatch_stops (
    operation_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE RESTRICT,
    spawn_operation_id TEXT NOT NULL,
    plan_token TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (
        state IN (
            'planned',
            'authorized',
            'succeeded',
            'source_retained',
            'workspace_replaced'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    runtime_selection_json TEXT NOT NULL,
    runtime_authority_json TEXT NOT NULL,
    owned_checkout_json TEXT NOT NULL,
    runtime_close_operation_id TEXT UNIQUE
        REFERENCES agent_runtime_closes(operation_id) ON DELETE RESTRICT,
    terminal_workspace_receipt_json TEXT,
    planned_at_ms INTEGER NOT NULL CHECK (planned_at_ms >= 0),
    authorized_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= planned_at_ms),
    CHECK (
        (
            state = 'planned'
            AND journal_revision = 1
            AND runtime_close_operation_id IS NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NULL
        )
        OR (
            state = 'authorized'
            AND journal_revision = 2
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'succeeded'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NOT NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state IN ('source_retained', 'workspace_replaced')
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
    ),
    CHECK (authorized_at_ms IS NULL OR (
        authorized_at_ms >= planned_at_ms AND updated_at_ms >= authorized_at_ms
    ))
);
DROP INDEX IF EXISTS agent_dispatch_stops_active_agent_idx;
DROP INDEX IF EXISTS agent_dispatch_stops_active_spawn_idx;
DROP INDEX IF EXISTS agent_dispatch_stops_spawn_history_idx;
DROP INDEX IF EXISTS agent_dispatch_stops_recovery_idx;
ALTER TABLE agent_dispatch_stops RENAME TO agent_dispatch_stops_v33;
CREATE TABLE IF NOT EXISTS agent_dispatch_stops (
    operation_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE RESTRICT,
    spawn_operation_id TEXT NOT NULL,
    plan_token TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (
        state IN (
            'planned',
            'superseded',
            'authorized',
            'succeeded',
            'source_retained',
            'workspace_replaced'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    runtime_selection_json TEXT NOT NULL,
    runtime_authority_json TEXT NOT NULL,
    owned_checkout_json TEXT NOT NULL,
    runtime_close_operation_id TEXT UNIQUE
        REFERENCES agent_runtime_closes(operation_id) ON DELETE RESTRICT,
    terminal_workspace_receipt_json TEXT,
    planned_at_ms INTEGER NOT NULL CHECK (planned_at_ms >= 0),
    authorized_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= planned_at_ms),
    CHECK (
        (
            state = 'planned'
            AND journal_revision = 1
            AND runtime_close_operation_id IS NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NULL
        )
        OR (
            state = 'superseded'
            AND journal_revision = 2
            AND runtime_close_operation_id IS NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NULL
        )
        OR (
            state = 'authorized'
            AND journal_revision = 2
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'succeeded'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NOT NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state IN ('source_retained', 'workspace_replaced')
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
    ),
    CHECK (authorized_at_ms IS NULL OR (
        authorized_at_ms >= planned_at_ms AND updated_at_ms >= authorized_at_ms
    ))
);
INSERT INTO agent_dispatch_stops (
    operation_id, agent_id, spawn_operation_id, plan_token, state,
    journal_revision, runtime_selection_json, runtime_authority_json,
    owned_checkout_json, runtime_close_operation_id,
    terminal_workspace_receipt_json, planned_at_ms, authorized_at_ms,
    updated_at_ms
)
SELECT
    operation_id, agent_id, spawn_operation_id, plan_token, state,
    journal_revision, runtime_selection_json, runtime_authority_json,
    owned_checkout_json, runtime_close_operation_id,
    terminal_workspace_receipt_json, planned_at_ms, authorized_at_ms,
    updated_at_ms
FROM agent_dispatch_stops_v33;
DROP TABLE agent_dispatch_stops_v33;
CREATE UNIQUE INDEX IF NOT EXISTS agent_dispatch_stops_active_agent_idx
ON agent_dispatch_stops (agent_id)
WHERE state IN ('planned', 'authorized');
CREATE UNIQUE INDEX IF NOT EXISTS agent_dispatch_stops_active_spawn_idx
ON agent_dispatch_stops (spawn_operation_id)
WHERE state IN ('planned', 'authorized');
CREATE INDEX IF NOT EXISTS agent_dispatch_stops_spawn_history_idx
ON agent_dispatch_stops (spawn_operation_id, planned_at_ms DESC, operation_id DESC);
CREATE INDEX IF NOT EXISTS agent_dispatch_stops_recovery_idx
ON agent_dispatch_stops (state, updated_at_ms, operation_id);

-- step 34 -> 35 (oldest reader 1, oldest writer 1)
DROP INDEX IF EXISTS agent_dispatch_stops_active_agent_idx;
DROP INDEX IF EXISTS agent_dispatch_stops_active_spawn_idx;
DROP INDEX IF EXISTS agent_dispatch_stops_spawn_history_idx;
DROP INDEX IF EXISTS agent_dispatch_stops_recovery_idx;
ALTER TABLE agent_dispatch_stops RENAME TO agent_dispatch_stops_v34;
CREATE TABLE IF NOT EXISTS agent_dispatch_stops (
    operation_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE RESTRICT,
    spawn_operation_id TEXT NOT NULL,
    plan_token TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (
        state IN (
            'planned',
            'superseded',
            'authorized',
            'succeeded',
            'source_retained',
            'workspace_preserved',
            'workspace_replaced'
        )
    ),
    journal_revision INTEGER NOT NULL CHECK (journal_revision > 0),
    runtime_selection_json TEXT NOT NULL,
    runtime_authority_json TEXT NOT NULL,
    workspace_action_json TEXT NOT NULL,
    runtime_close_operation_id TEXT UNIQUE
        REFERENCES agent_runtime_closes(operation_id) ON DELETE RESTRICT,
    terminal_workspace_receipt_json TEXT,
    planned_at_ms INTEGER NOT NULL CHECK (planned_at_ms >= 0),
    authorized_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= planned_at_ms),
    CHECK (
        CASE
            WHEN json_valid(workspace_action_json) = 0 THEN 0
            WHEN json_extract(
                workspace_action_json,
                '$.workspaceDisposition'
            ) = 'preserve' THEN
                json_type(workspace_action_json, '$.ownedCheckout') IS NULL
            WHEN json_extract(
                workspace_action_json,
                '$.workspaceDisposition'
            ) = 'remove_owned' THEN
                COALESCE(
                    json_type(workspace_action_json, '$.ownedCheckout') = 'object',
                    0
                )
            ELSE 0
        END
    ),
    CHECK (
        (
            state = 'planned'
            AND journal_revision = 1
            AND runtime_close_operation_id IS NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NULL
        )
        OR (
            state = 'superseded'
            AND journal_revision = 2
            AND runtime_close_operation_id IS NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NULL
        )
        OR (
            state = 'authorized'
            AND journal_revision = 2
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'succeeded'
            AND json_extract(
                workspace_action_json,
                '$.workspaceDisposition'
            ) = 'remove_owned'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NOT NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'source_retained'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'workspace_preserved'
            AND json_extract(
                workspace_action_json,
                '$.workspaceDisposition'
            ) = 'preserve'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
        OR (
            state = 'workspace_replaced'
            AND json_extract(
                workspace_action_json,
                '$.workspaceDisposition'
            ) = 'remove_owned'
            AND journal_revision = 3
            AND runtime_close_operation_id IS NOT NULL
            AND terminal_workspace_receipt_json IS NULL
            AND authorized_at_ms IS NOT NULL
        )
    ),
    CHECK (authorized_at_ms IS NULL OR (
        authorized_at_ms >= planned_at_ms AND updated_at_ms >= authorized_at_ms
    ))
);
INSERT INTO agent_dispatch_stops (
    operation_id, agent_id, spawn_operation_id, plan_token, state,
    journal_revision, runtime_selection_json, runtime_authority_json,
    workspace_action_json, runtime_close_operation_id,
    terminal_workspace_receipt_json, planned_at_ms, authorized_at_ms,
    updated_at_ms
)
SELECT
    operation_id, agent_id, spawn_operation_id, plan_token, state,
    journal_revision, runtime_selection_json, runtime_authority_json,
    '{"workspaceDisposition":"remove_owned","ownedCheckout":'
        || owned_checkout_json || '}',
    runtime_close_operation_id,
    terminal_workspace_receipt_json, planned_at_ms, authorized_at_ms,
    updated_at_ms
FROM agent_dispatch_stops_v34;
DROP TABLE agent_dispatch_stops_v34;
CREATE UNIQUE INDEX IF NOT EXISTS agent_dispatch_stops_active_agent_idx
ON agent_dispatch_stops (agent_id)
WHERE state IN ('planned', 'authorized');
CREATE UNIQUE INDEX IF NOT EXISTS agent_dispatch_stops_active_spawn_idx
ON agent_dispatch_stops (spawn_operation_id)
WHERE state IN ('planned', 'authorized');
CREATE INDEX IF NOT EXISTS agent_dispatch_stops_spawn_history_idx
ON agent_dispatch_stops (spawn_operation_id, planned_at_ms DESC, operation_id DESC);
CREATE INDEX IF NOT EXISTS agent_dispatch_stops_recovery_idx
ON agent_dispatch_stops (state, updated_at_ms, operation_id);

-- step 35 -> 36 (oldest reader 1, oldest writer 1)
UPDATE workflow_dispatch_launches
SET effective_launch_idempotency_key = launch_idempotency_key
WHERE state = 'active'
  AND delivery_mode = 'pty_prompt'
  AND session_id = 'workflow-' || substr(dispatch_id, 10, 32);

-- step 36 -> 37 (oldest reader 1, oldest writer 1)
CREATE INDEX IF NOT EXISTS workflow_dispatch_launches_active_session_idx
ON workflow_dispatch_launches (
    session_id,
    workspace_id,
    provider_id,
    runner_principal,
    runner_instance,
    channel_epoch,
    host_instance_id,
    terminal_epoch
)
WHERE state = 'active';

-- step 37 -> 38 (oldest reader 1, oldest writer 1)
DROP INDEX IF EXISTS agent_runtime_closes_active_idx;
CREATE UNIQUE INDEX IF NOT EXISTS agent_runtime_closes_active_idx
ON agent_runtime_closes (
    agent_id,
    CAST(json_extract(record_json, '$.intent.source.revision') AS INTEGER)
)
WHERE state != 'source_retained';

-- step 38 -> 39 (oldest reader 1, oldest writer 1)
DROP INDEX IF EXISTS schedule_occurrences_pending_idx;
ALTER TABLE schedule_occurrences RENAME TO schedule_occurrences_v38;
CREATE TABLE IF NOT EXISTS schedule_occurrences (
    idempotency_key TEXT PRIMARY KEY,
    schedule_id TEXT NOT NULL REFERENCES schedules(schedule_id) ON DELETE RESTRICT,
    scheduled_for_ms INTEGER CHECK (scheduled_for_ms >= 0 AND scheduled_for_ms % 60000 = 0),
    schema_version INTEGER NOT NULL CHECK (schema_version IN (1, 2)),
    schedule_revision INTEGER NOT NULL CHECK (schedule_revision > 0),
    run_template_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'started', 'failed')),
    operation_id TEXT UNIQUE,
    dispatch_id TEXT UNIQUE REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    error_code TEXT,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    UNIQUE (schedule_id, scheduled_for_ms),
    CHECK (
        (state = 'pending' AND error_code IS NULL)
        OR (state = 'started' AND operation_id IS NOT NULL AND error_code IS NULL)
        OR (state = 'failed' AND error_code IS NOT NULL)
    )
);
INSERT INTO schedule_occurrences (
        idempotency_key, schedule_id, scheduled_for_ms, schema_version, schedule_revision,
        run_template_json, state, operation_id, error_code, created_at_ms, updated_at_ms
    ) SELECT idempotency_key, schedule_id, scheduled_for_ms, 1, schedule_revision,
        run_template_json, CASE state WHEN 'running' THEN 'pending'
            WHEN 'succeeded' THEN 'started' ELSE 'failed' END,
        operation_id, error_code, created_at_ms, updated_at_ms
    FROM schedule_occurrences_v38;
DROP TABLE schedule_occurrences_v38;
CREATE INDEX IF NOT EXISTS schedule_occurrences_pending_idx
ON schedule_occurrences (created_at_ms, idempotency_key) WHERE state = 'pending';

-- step 39 -> 40 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_runtime_transition_requests (
    idempotency_key TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    outcome_json TEXT NOT NULL
);
INSERT INTO agent_runtime_transition_requests
        (idempotency_key, agent_id, fingerprint, outcome_json)
    SELECT request.key, transition.agent_id, request.value,
           json_object('kind', 'transition', 'operationId', transition.operation_id)
    FROM agent_runtime_transitions AS transition,
         json_each(transition.record_json, '$.resumeRequests') AS request;
UPDATE agent_runtime_transitions
    SET record_json = json_remove(record_json, '$.resumeRequests')
    WHERE json_type(record_json, '$.resumeRequests') IS NOT NULL;

-- step 40 -> 41 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS workflow_runs_next (
        run_id TEXT PRIMARY KEY,
        contribution_id TEXT NOT NULL,
        coordinator_agent_id TEXT,
        coordinator_session_id TEXT,
        coordinator_binding_generation INTEGER CHECK (coordinator_binding_generation > 0),
        created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
        coordinator_kind TEXT NOT NULL DEFAULT 'agent' CHECK (coordinator_kind IN ('agent', 'service')),
        coordinator_ref TEXT,
        CHECK ((coordinator_kind = 'agent' AND coordinator_agent_id IS NOT NULL
            AND coordinator_session_id IS NOT NULL AND coordinator_binding_generation IS NOT NULL AND coordinator_ref IS NULL)
            OR (coordinator_kind = 'service' AND coordinator_agent_id IS NULL
            AND coordinator_session_id IS NULL AND coordinator_binding_generation IS NULL AND coordinator_ref IS NOT NULL))
    );
INSERT INTO workflow_runs_next (run_id, contribution_id, coordinator_agent_id, coordinator_session_id, coordinator_binding_generation, created_at_ms) SELECT run_id, contribution_id, coordinator_agent_id, coordinator_session_id, coordinator_binding_generation, created_at_ms FROM workflow_runs;
DROP TABLE workflow_runs;
ALTER TABLE workflow_runs_next RENAME TO workflow_runs;
CREATE TABLE IF NOT EXISTS workflow_dispatches_next (
        dispatch_id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES workflow_tasks(task_id) ON DELETE RESTRICT,
        provider_id TEXT,
        runtime_kind_id TEXT NOT NULL,
        target_reference TEXT NOT NULL,
        generation INTEGER NOT NULL CHECK (generation > 0),
        state TEXT NOT NULL CHECK (state IN ('starting', 'completed')),
        completion_result TEXT,
        created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
        updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
        UNIQUE (task_id, generation),
        CHECK (provider_id IS NOT NULL OR runtime_kind_id = 'runtime.action')
    );
INSERT INTO workflow_dispatches_next (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, completion_result, created_at_ms, updated_at_ms) SELECT dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, completion_result, created_at_ms, updated_at_ms FROM workflow_dispatches;
DROP TABLE workflow_dispatches;
ALTER TABLE workflow_dispatches_next RENAME TO workflow_dispatches;
CREATE TABLE IF NOT EXISTS workflow_definitions (
    workflow_id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL CHECK (revision > 0),
    record_json TEXT NOT NULL CHECK (json_valid(record_json))
);
CREATE TABLE IF NOT EXISTS workflow_versions (
    workflow_id TEXT NOT NULL REFERENCES workflow_definitions(workflow_id) ON DELETE RESTRICT,
    version INTEGER NOT NULL CHECK (version > 0),
    record_json TEXT NOT NULL CHECK (json_valid(record_json)),
    PRIMARY KEY (workflow_id, version)
);
CREATE TABLE IF NOT EXISTS workflow_definition_receipts (
    idempotency_key TEXT PRIMARY KEY,
    request_digest TEXT NOT NULL,
    result_json TEXT NOT NULL CHECK (json_valid(result_json))
);
CREATE TABLE IF NOT EXISTS workflow_run_sources (
    run_id TEXT PRIMARY KEY REFERENCES workflow_runs(run_id) ON DELETE RESTRICT,
    workflow_id TEXT NOT NULL,
    workflow_version INTEGER NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    revision INTEGER NOT NULL CHECK (revision > 0),
    settled INTEGER NOT NULL CHECK (settled IN (0, 1)),
    summary_json TEXT NOT NULL CHECK (json_valid(summary_json)),
    record_json TEXT NOT NULL CHECK (json_valid(record_json)),
    FOREIGN KEY (workflow_id, workflow_version) REFERENCES workflow_versions(workflow_id, version) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS workflow_action_effects (
    dispatch_id TEXT PRIMARY KEY REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    operation_id TEXT NOT NULL UNIQUE,
    plan_sequence INTEGER NOT NULL DEFAULT 1 CHECK (plan_sequence = 1),
    report_dispatch_id TEXT UNIQUE REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    FOREIGN KEY (operation_id, plan_sequence) REFERENCES agent_spawn_events(operation_id, sequence) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS workflow_run_events (
    run_id TEXT NOT NULL REFERENCES workflow_runs(run_id) ON DELETE RESTRICT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    kind TEXT NOT NULL,
    dispatch_id TEXT REFERENCES workflow_dispatches(dispatch_id) ON DELETE RESTRICT,
    observed_at_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, revision)
);
CREATE INDEX IF NOT EXISTS workflow_run_sources_active ON workflow_run_sources(settled, run_id);

-- step 41 -> 42 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS session_checkout_bindings (
    owner_id TEXT PRIMARY KEY NOT NULL,
    registration_id TEXT UNIQUE,
    binding_json TEXT,
    close_payload_json TEXT,
    admission TEXT NOT NULL CHECK (admission IN ('open', 'closing', 'closed')),
    CHECK (
        (registration_id IS NOT NULL AND binding_json IS NOT NULL)
        OR (registration_id IS NULL AND binding_json IS NULL AND admission != 'open')
    )
);

-- step 42 -> 43 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS browser_profiles (
    profile_id TEXT PRIMARY KEY NOT NULL,
    spec_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('active', 'retiring', 'deleted')),
    CHECK (profile_id <> 'default' OR state = 'active')
);
INSERT OR IGNORE INTO browser_profiles(profile_id, spec_json, state)
VALUES ('default', '{"profileId":"default","label":"Default","scope":"default","userAgentMode":"clean"}', 'active');

-- step 43 -> 44 (oldest reader 1, oldest writer 1)
ALTER TABLE workflow_dispatch_launches ADD COLUMN prepared_launch_json TEXT;

-- step 44 -> 45 (oldest reader 1, oldest writer 1)
ALTER TABLE agent_runtime_selections ADD COLUMN checkout_owner_id TEXT REFERENCES session_checkout_bindings(owner_id);

-- step 45 -> 46 (oldest reader 1, oldest writer 1)
ALTER TABLE agents ADD COLUMN checkout_owner_id TEXT REFERENCES session_checkout_bindings(owner_id);
UPDATE agents SET checkout_owner_id = (SELECT checkout_owner_id FROM agent_runtime_selections WHERE agent_runtime_selections.agent_id = agents.agent_id) WHERE agent_id IN (SELECT agent_id FROM agent_runtime_selections WHERE checkout_owner_id IS NOT NULL);
ALTER TABLE agent_runtime_selections DROP COLUMN checkout_owner_id;

-- step 46 -> 47 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_checkout_roots (origin_id TEXT PRIMARY KEY NOT NULL, origin_json TEXT NOT NULL, registration_id TEXT NOT NULL REFERENCES session_checkout_bindings(registration_id));
CREATE INDEX IF NOT EXISTS agent_checkout_roots_by_registration ON agent_checkout_roots(registration_id);

-- step 47 -> 48 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_goals (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    record_json TEXT NOT NULL,
    status TEXT GENERATED ALWAYS AS (json_extract(record_json, '$.status')) VIRTUAL
);
CREATE INDEX IF NOT EXISTS agent_goals_active ON agent_goals(status, agent_id);
CREATE TABLE IF NOT EXISTS agent_goal_mutations (
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (agent_id, idempotency_key)
);

-- step 48 -> 49 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS agent_queued_turns (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    queued_sequence INTEGER NOT NULL CHECK (queued_sequence > 0),
    record_json TEXT NOT NULL,
    state TEXT GENERATED ALWAYS AS (json_extract(record_json, '$.state')) VIRTUAL,
    PRIMARY KEY (interaction_session_id, client_message_id)
);
CREATE INDEX IF NOT EXISTS agent_queued_turns_pending ON agent_queued_turns(interaction_session_id, state, queued_sequence);

-- step 49 -> 50 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS provider_recovery_policies (
    provider_id TEXT PRIMARY KEY,
    record_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS provider_recovery_mutations (
    provider_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (provider_id, idempotency_key)
);
CREATE TABLE IF NOT EXISTS provider_recovery_usage (
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    credential_generation TEXT NOT NULL,
    used_percent REAL,
    observed_at_ms INTEGER,
    reported_at_ms INTEGER,
    signed_out_at_ms INTEGER,
    PRIMARY KEY (provider_id, reference_id, credential_generation)
);
CREATE TABLE IF NOT EXISTS agent_recoveries (
    attempt_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    record_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_recoveries_agent ON agent_recoveries(agent_id);

-- step 50 -> 51 (oldest reader 1, oldest writer 1)
CREATE TABLE IF NOT EXISTS provider_credential_profile_aliases (
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    canonical_reference_id TEXT NOT NULL,
    PRIMARY KEY (provider_id, reference_id),
    FOREIGN KEY (provider_id, canonical_reference_id)
        REFERENCES provider_credential_profiles(provider_id, reference_id) ON DELETE RESTRICT,
    CHECK (reference_id <> canonical_reference_id)
);

-- step 51 -> 52 (oldest reader 1, oldest writer 1)

-- step 52 -> 53 (oldest reader 53, oldest writer 53)

-- step 53 -> 54 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS work_claims (
    repository TEXT NOT NULL,
    holder TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (repository, holder)
);

-- step 54 -> 55 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS child_result_policies (
    operation_id TEXT PRIMARY KEY,
    record_json TEXT NOT NULL
);

-- step 55 -> 56 (oldest reader 53, oldest writer 53)

-- step 56 -> 57 (oldest reader 53, oldest writer 53)

-- step 57 -> 58 (oldest reader 53, oldest writer 53)

-- step 58 -> 59 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_runtime_session_history (
    session_id TEXT NOT NULL,
    runtime_workspace_id TEXT NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    first_bound_at_ms INTEGER NOT NULL CHECK (first_bound_at_ms >= 0),
    PRIMARY KEY (session_id, runtime_workspace_id, agent_id)
);
INSERT OR IGNORE INTO agent_runtime_session_history (
    session_id, runtime_workspace_id, agent_id, first_bound_at_ms
)
SELECT session_id, workspace_id, agent_id, MIN(at_ms)
FROM (
    SELECT authority.session_id, authority.runtime_workspace_id AS workspace_id,
           authority.agent_id, binding.bound_at_ms AS at_ms
    FROM agent_checkpoint_binding_authorities AS authority
    JOIN session_bindings AS binding ON binding.agent_id = authority.agent_id
    UNION ALL
    SELECT source_session_id, source_workspace_id, agent_id, committed_at_ms
    FROM agent_runtime_native_rehost_receipts
    UNION ALL
    SELECT session_id, workspace_id, agent_id, committed_at_ms
    FROM agent_runtime_native_rehost_receipts
    UNION ALL
    SELECT json_extract(record_json, '$.intent.sourceAuthority.authority.binding.sessionId'),
           json_extract(record_json, '$.intent.sourceAuthority.authority.runtimeWorkspaceId'),
           agent_id, created_at_ms
    FROM agent_runtime_transitions
    UNION ALL
    SELECT json_extract(record_json, '$.targetAuthority.authority.binding.sessionId'),
           json_extract(record_json, '$.targetAuthority.authority.runtimeWorkspaceId'),
           agent_id, updated_at_ms
    FROM agent_runtime_transitions
    WHERE state = 'committed'
    UNION ALL
    SELECT json_extract(receipt_json, '$.plan.launch.sessionId'),
           json_extract(receipt_json, '$.plan.workspaceId'),
           json_extract(receipt_json, '$.plan.agentId'), created_at_ms
    FROM agent_spawn_receipts
)
WHERE session_id IS NOT NULL
  AND workspace_id IS NOT NULL
  AND agent_id IN (SELECT agent_id FROM agents)
GROUP BY session_id, workspace_id, agent_id;

-- step 59 -> 60 (oldest reader 53, oldest writer 53)

-- step 60 -> 61 (oldest reader 53, oldest writer 53)

-- step 61 -> 62 (oldest reader 53, oldest writer 53)
ALTER TABLE workflow_interaction_deliveries ADD COLUMN participant TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(delivery_json)
        THEN json_extract(delivery_json, '$.receipt.participant')
    END
) VIRTUAL;
ALTER TABLE workflow_interaction_deliveries ADD COLUMN delivery_state TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(delivery_json)
        THEN json_extract(delivery_json, '$.receipt.state')
    END
) VIRTUAL;
CREATE INDEX IF NOT EXISTS workflow_interaction_deliveries_unacknowledged
ON workflow_interaction_deliveries (authority_key, participant)
WHERE delivery_state <> 'acknowledged';

-- step 62 -> 63 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_manager_choices (
    agent_id TEXT PRIMARY KEY,
    record_json TEXT NOT NULL
);

-- step 63 -> 64 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_recovery_pins (
    agent_id TEXT PRIMARY KEY,
    pinned_at_ms INTEGER NOT NULL
);

-- step 64 -> 65 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS pull_request_events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    run_operation_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    occurred_at_ms INTEGER NOT NULL CHECK (occurred_at_ms >= 0),
    event_json TEXT NOT NULL CHECK (json_valid(event_json))
);
CREATE INDEX IF NOT EXISTS pull_request_events_run_idx ON pull_request_events(run_operation_id, sequence);
CREATE INDEX IF NOT EXISTS agent_spawn_receipts_updated_idx ON agent_spawn_receipts(updated_at_ms);

-- step 65 -> 66 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS app_selected_accounts (
    app_channel TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    PRIMARY KEY (app_channel, provider_id)
);

-- step 66 -> 67 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS app_selected_accounts (
    app_channel TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    PRIMARY KEY (app_channel, provider_id)
);
ALTER TABLE agent_recovery_pins ADD COLUMN pinned INTEGER NOT NULL DEFAULT 1;

-- step 67 -> 68 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS client_outbox_entries (
    entry_id TEXT PRIMARY KEY NOT NULL,
    sequence INTEGER NOT NULL UNIQUE,
    client_id TEXT NOT NULL,
    recipient_key TEXT NOT NULL,
    sender_agent_id TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    settled_at_ms INTEGER,
    record_json TEXT
);
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_client
    ON client_outbox_entries (client_id, state, sequence);
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_recipient
    ON client_outbox_entries (client_id, recipient_key, state);
CREATE INDEX IF NOT EXISTS client_outbox_entries_by_sender
    ON client_outbox_entries (sender_agent_id, state);
CREATE TABLE IF NOT EXISTS client_outbox_clients (
    client_id TEXT PRIMARY KEY NOT NULL,
    label TEXT NOT NULL,
    last_seen_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS client_outbox_clients_by_last_seen
    ON client_outbox_clients (last_seen_at_ms);
CREATE TABLE IF NOT EXISTS client_outbox_meta (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    epoch TEXT NOT NULL,
    next_sequence INTEGER NOT NULL
);

-- step 68 -> 69 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS client_link_consents (
    profile_id TEXT PRIMARY KEY NOT NULL,
    record_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS client_link_prompt_pause (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    in_a_row INTEGER NOT NULL,
    paused_until_ms INTEGER NOT NULL
);

-- step 69 -> 70 (oldest reader 53, oldest writer 53)
ALTER TABLE provider_launch_defaults ADD COLUMN launch_features_json TEXT;
ALTER TABLE agent_spawn_events ADD COLUMN launch_features_json TEXT;

-- step 70 -> 71 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS client_link_client (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    client_id TEXT NOT NULL,
    label TEXT NOT NULL
);

-- step 71 -> 72 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS client_link_introductions (
    profile_id TEXT NOT NULL,
    backend_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    introduced_at_ms INTEGER NOT NULL,
    PRIMARY KEY (profile_id, backend_id, agent_id)
);
CREATE TABLE IF NOT EXISTS client_link_deliveries (
    digest TEXT PRIMARY KEY NOT NULL,
    profile_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('delivered', 'not_delivered')),
    decided_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS client_link_deliveries_decided
    ON client_link_deliveries (decided_at_ms);
CREATE INDEX IF NOT EXISTS workflow_interactions_interaction_id
    ON workflow_interactions (interaction_id);
CREATE INDEX IF NOT EXISTS agent_queued_turns_client_message_id
    ON agent_queued_turns (client_message_id);

-- step 72 -> 73 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS client_link_runs (
    profile_id TEXT NOT NULL,
    backend_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    parent_agent_id TEXT NOT NULL,
    child_agent_id TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY (profile_id, backend_id, operation_id)
);
CREATE TABLE IF NOT EXISTS client_outbox_child_runs (
    operation_id TEXT PRIMARY KEY NOT NULL,
    entry_id TEXT NOT NULL,
    left_at_ms INTEGER NOT NULL
);

-- step 73 -> 74 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS child_result_notices (
    operation_id TEXT PRIMARY KEY,
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    record_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS child_result_notices_conversation ON child_result_notices(interaction_session_id);

-- step 74 -> 75 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS client_link_relay_consents (
    from_profile_id TEXT NOT NULL,
    to_profile_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (from_profile_id, to_profile_id)
);

-- step 75 -> 76 (oldest reader 53, oldest writer 53)

-- step 76 -> 77 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_goal_pausers (
    agent_id TEXT PRIMARY KEY REFERENCES agent_goals(agent_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision > 0),
    paused_by TEXT NOT NULL CHECK (paused_by IN ('person', 'agent'))
);

-- step 77 -> 78 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_person_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
);

-- step 78 -> 79 (oldest reader 53, oldest writer 53)

-- step 79 -> 80 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS remote_message_notices (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
);

-- step 80 -> 81 (oldest reader 53, oldest writer 53)
ALTER TABLE review_targets ADD COLUMN ssh_host_id TEXT;

-- step 81 -> 82 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_read_marks (
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    terminal_epoch TEXT NOT NULL,
    read_through INTEGER NOT NULL CHECK (read_through >= 0),
    first_read_at_ms INTEGER NOT NULL CHECK (first_read_at_ms >= 0),
    PRIMARY KEY (agent_id, terminal_epoch)
);

-- step 82 -> 83 (oldest reader 53, oldest writer 53)

-- step 83 -> 84 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_mutes (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    muted INTEGER NOT NULL CHECK (muted IN (0, 1))
);

-- step 84 -> 85 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS provider_credential_profile_names (
    provider_id TEXT NOT NULL,
    profile_directory_name TEXT NOT NULL,
    name TEXT NOT NULL CHECK (length(name) > 0),
    name_key TEXT NOT NULL CHECK (length(name_key) > 0),
    PRIMARY KEY (provider_id, profile_directory_name),
    UNIQUE (provider_id, name_key),
    FOREIGN KEY (provider_id, profile_directory_name)
        REFERENCES provider_credential_profiles(provider_id, profile_directory_name)
        ON DELETE CASCADE
);

-- step 85 -> 86 (oldest reader 53, oldest writer 53)

-- step 86 -> 87 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_runtime_closes ADD COLUMN resting_turn_json TEXT;

-- step 87 -> 88 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS remote_servers (
    profile_id TEXT PRIMARY KEY NOT NULL,
    server_id TEXT NOT NULL,
    destination_json TEXT NOT NULL,
    host_key_pin TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS remote_manager_choices (
    server_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    manager_agent_id TEXT NOT NULL,
    chosen_at_ms INTEGER NOT NULL,
    PRIMARY KEY (server_id, agent_id)
);

-- step 88 -> 89 (oldest reader 53, oldest writer 53)
ALTER TABLE agents ADD COLUMN given_name TEXT;
ALTER TABLE agents ADD COLUMN named_by TEXT CHECK (named_by IN ('person', 'agent'));

-- step 89 -> 90 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_timeline_rows ADD COLUMN body_type TEXT
GENERATED ALWAYS AS (CASE WHEN json_valid(body_json)
    THEN json_extract(body_json, '$.type') END) VIRTUAL;
ALTER TABLE agent_timeline_rows ADD COLUMN lifecycle_state TEXT
GENERATED ALWAYS AS (CASE WHEN json_valid(body_json)
    THEN json_extract(body_json, '$.state') END) VIRTUAL;
CREATE INDEX IF NOT EXISTS agent_timeline_rows_lifecycle
ON agent_timeline_rows (interaction_session_id, timeline_epoch, lifecycle_state,
    sequence, turn_id, client_message_id)
WHERE body_type = 'lifecycle';
CREATE INDEX IF NOT EXISTS agent_timeline_rows_lifecycle_sequence
ON agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, lifecycle_state)
WHERE body_type = 'lifecycle';

-- step 90 -> 91 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS held_agent_starts (
    operation_id TEXT PRIMARY KEY NOT NULL,
    folder TEXT NOT NULL,
    prompt TEXT,
    held_at_ms INTEGER NOT NULL CHECK (held_at_ms >= 0)
);

-- step 91 -> 92 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_lifecycles (
    agent_id TEXT PRIMARY KEY,
    mode TEXT NOT NULL CHECK (mode IN ('persistent', 'ephemeral')),
    auto_remove_after_merge_ms INTEGER CHECK (auto_remove_after_merge_ms IS NULL OR auto_remove_after_merge_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);

-- step 92 -> 93 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_start_names (
    agent_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    named_by TEXT NOT NULL CHECK (named_by IN ('person', 'agent'))
);

-- step 93 -> 94 (oldest reader 53, oldest writer 53)

-- step 94 -> 95 (oldest reader 53, oldest writer 53)

-- step 95 -> 96 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_last_starts (
    agent_id TEXT PRIMARY KEY NOT NULL,
    runtime_ref TEXT NOT NULL,
    cause TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL CHECK (started_at_ms >= 0)
);

-- step 96 -> 97 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_runtime_at_rest_changes (
    agent_id TEXT PRIMARY KEY NOT NULL,
    change_id TEXT NOT NULL,
    asked_revision INTEGER NOT NULL CHECK (asked_revision >= 1),
    changes_account INTEGER NOT NULL CHECK (changes_account IN (0, 1)),
    account_id TEXT,
    changes_model INTEGER NOT NULL CHECK (changes_model IN (0, 1)),
    model TEXT,
    changes_effort INTEGER NOT NULL CHECK (changes_effort IN (0, 1)),
    effort TEXT,
    shares_conversations INTEGER NOT NULL CHECK (shares_conversations IN (0, 1)),
    asked_at_ms INTEGER NOT NULL CHECK (asked_at_ms >= 0),
    deadline_ms INTEGER NOT NULL CHECK (deadline_ms > asked_at_ms),
    cause TEXT,
    tries INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0)
);

-- step 97 -> 98 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agents_kept_awake (
    agent_id TEXT PRIMARY KEY NOT NULL
);

-- step 98 -> 99 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_runtime_at_rest_changes ADD COLUMN interaction_profile TEXT;

-- step 99 -> 100 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_spawn_receipts ADD COLUMN planned_agent_id TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(receipt_json)
        THEN json_extract(receipt_json, '$.plan.agentId')
    END
) VIRTUAL;
ALTER TABLE agent_spawn_receipts ADD COLUMN planned_agent_name TEXT
GENERATED ALWAYS AS (
    CASE WHEN json_valid(receipt_json)
        THEN json_extract(receipt_json, '$.plan.request.agentName')
    END
) VIRTUAL;
CREATE INDEX IF NOT EXISTS agent_spawn_receipts_planned_agent_id ON agent_spawn_receipts(planned_agent_id);
CREATE INDEX IF NOT EXISTS agent_spawn_receipts_planned_agent_name ON agent_spawn_receipts(planned_agent_name);

-- step 100 -> 101 (oldest reader 53, oldest writer 53)
CREATE INDEX IF NOT EXISTS agent_spawn_receipts_by_parent_session ON agent_spawn_receipts (CASE WHEN json_valid(receipt_json) THEN json_extract(receipt_json, '$.plan.request.parent.sessionId') END, CASE WHEN json_valid(receipt_json) THEN json_extract(receipt_json, '$.plan.request.parent.workspaceId') END, operation_id);
CREATE INDEX IF NOT EXISTS agent_spawn_receipts_by_parent_agent ON agent_spawn_receipts (CASE WHEN json_valid(receipt_json) THEN json_extract(receipt_json, '$.plan.request.parentAgent.agentId') END, operation_id);
CREATE INDEX IF NOT EXISTS agent_runtime_session_history_by_agent ON agent_runtime_session_history (agent_id, session_id, runtime_workspace_id);
CREATE INDEX IF NOT EXISTS agent_timeline_rows_user_messages
ON agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, turn_id, client_message_id)
WHERE body_type = 'message' AND json_extract(body_json, '$.role') = 'user';

-- step 101 -> 102 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_sent_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
);

-- step 102 -> 103 (oldest reader 53, oldest writer 53)

-- step 103 -> 104 (oldest reader 53, oldest writer 53)

-- step 104 -> 105 (oldest reader 53, oldest writer 53)
CREATE INDEX IF NOT EXISTS pull_request_events_url_idx ON pull_request_events(json_extract(event_json, '$.pullRequest.url'));
CREATE INDEX IF NOT EXISTS pull_request_events_agent_idx ON pull_request_events(json_extract(event_json, '$.subject.agentId'));

-- step 105 -> 106 (oldest reader 53, oldest writer 53)
ALTER TABLE schedule_occurrences ADD COLUMN progress_json TEXT;
ALTER TABLE schedules ADD COLUMN auto_pause_json TEXT;
ALTER TABLE schedules ADD COLUMN progress_since_revision INTEGER;

-- step 106 -> 107 (oldest reader 53, oldest writer 53)
CREATE INDEX IF NOT EXISTS pull_request_events_run_history_idx ON pull_request_events(run_operation_id) WHERE kind <> 'pr.checks';
CREATE INDEX IF NOT EXISTS pull_request_events_agent_history_idx ON pull_request_events(json_extract(event_json, '$.subject.agentId')) WHERE kind <> 'pr.checks';
CREATE INDEX IF NOT EXISTS pull_request_events_url_kind_idx ON pull_request_events(json_extract(event_json, '$.pullRequest.url'), kind, sequence);

-- step 107 -> 108 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agents_following_checks (
    agent_id TEXT PRIMARY KEY NOT NULL
);
CREATE TABLE IF NOT EXISTS pull_request_deliveries (
    url TEXT NOT NULL,
    head_commit TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    state TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    input_id TEXT,
    PRIMARY KEY (url, head_commit)
);
CREATE INDEX IF NOT EXISTS pull_request_deliveries_agent_idx ON pull_request_deliveries(agent_id);
CREATE INDEX IF NOT EXISTS pull_request_deliveries_queued_idx ON pull_request_deliveries(state) WHERE state IN ('queued','withdrawing');

-- step 108 -> 109 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_runtime_at_rest_changes ADD COLUMN goes_on_from TEXT;

-- step 109 -> 110 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_runtime_closes ADD COLUMN stopped_by_json TEXT;

-- step 110 -> 111 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_context_actions (
    agent_id TEXT PRIMARY KEY NOT NULL,
    chat TEXT UNIQUE,
    terminal TEXT UNIQUE,
    input_id TEXT NOT NULL,
    asked_at_ms INTEGER NOT NULL,
    active INTEGER NOT NULL,
    record_json TEXT NOT NULL
);

-- step 111 -> 112 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS child_result_terminal_deliveries (
    outcome_id TEXT PRIMARY KEY NOT NULL,
    message_id TEXT NOT NULL
);

-- step 112 -> 113 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS pull_request_review_starts (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents_following_checks(agent_id) ON DELETE CASCADE,
    since_ms INTEGER NOT NULL
);

-- step 113 -> 114 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_hand_offs (
    agent_id TEXT NOT NULL,
    request_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    conversation_key TEXT NOT NULL,
    episode_start_ms INTEGER,
    reserved_at_ms INTEGER NOT NULL,
    reuse_id TEXT,
    recipient TEXT,
    summary TEXT,
    completed_at_ms INTEGER,
    reporters_pending TEXT,
    PRIMARY KEY(agent_id, request_key)
);

-- step 114 -> 115 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_spawn_events ADD COLUMN started_by_agent INTEGER;

-- step 115 -> 116 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_runtime_transition_requests ADD COLUMN restart_outcomes_json TEXT;
CREATE INDEX IF NOT EXISTS agent_restart_outcomes ON agent_runtime_transition_requests(agent_id) WHERE restart_outcomes_json <> '{}';

-- step 116 -> 117 (oldest reader 53, oldest writer 53)
CREATE INDEX IF NOT EXISTS agent_runtime_closes_completed_removal_idx ON agent_runtime_closes (agent_id) WHERE CASE WHEN json_valid(removal_json) THEN json_extract(removal_json, '$.completedAtMs') END IS NOT NULL;
CREATE INDEX IF NOT EXISTS agents_given_name_idx ON agents (agent_id, given_name) WHERE given_name IS NOT NULL;
CREATE INDEX IF NOT EXISTS agent_spawn_receipts_state_agent_name_idx ON agent_spawn_receipts (state, planned_agent_id, planned_agent_name);
CREATE INDEX IF NOT EXISTS workflow_interaction_events_opened_interaction_idx ON workflow_interaction_events (authority_key, CASE WHEN json_valid(event_json) AND json_extract(event_json, '$.kind.kind') = 'interaction_opened' THEN json_extract(event_json, '$.kind.interactionId') END);
CREATE INDEX IF NOT EXISTS workflow_interaction_deliveries_event_cursor_idx ON workflow_interaction_deliveries (authority_key, event_cursor);

-- step 117 -> 118 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS pull_request_questions (
    slot INTEGER PRIMARY KEY,
    opening TEXT NOT NULL REFERENCES pull_request_events(event_id) ON DELETE CASCADE,
    head TEXT NOT NULL,
    request_id INTEGER UNIQUE,
    revision INTEGER,
    reader TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('waiting','yes','not-yet')),
    review_json TEXT NOT NULL CHECK (json_valid(review_json)),
    UNIQUE (opening, head)
);
CREATE TABLE IF NOT EXISTS pull_request_review_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slot INTEGER NOT NULL REFERENCES pull_request_questions(slot) ON DELETE CASCADE,
    state TEXT NOT NULL,
    speaker TEXT NOT NULL,
    reason TEXT,
    delivery TEXT NOT NULL DEFAULT 'waiting',
    attempts INTEGER NOT NULL DEFAULT 0,
    due_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS pull_request_questions_pending ON pull_request_review_messages(due_ms, id) WHERE delivery IN ('waiting','retry');

-- step 118 -> 119 (oldest reader 53, oldest writer 53)
ALTER TABLE work_claims ADD COLUMN proven_agent_id TEXT;
ALTER TABLE work_claims ADD COLUMN proof_updated_at_ms INTEGER;

-- step 119 -> 120 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS project_readers (
    project_id TEXT PRIMARY KEY NOT NULL,
    reader TEXT NOT NULL,
    name TEXT NOT NULL,
    backend TEXT
);

-- step 120 -> 121 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_spawn_events ADD COLUMN start_folder TEXT;
ALTER TABLE agent_runtime_transitions ADD COLUMN start_folder TEXT;

-- step 121 -> 122 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_start_queue (
    queue_id TEXT PRIMARY KEY NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    position INTEGER NOT NULL CHECK (position >= 0),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    request_json TEXT NOT NULL,
    wait_reason_json TEXT
);
CREATE INDEX IF NOT EXISTS agent_start_queue_order_idx
ON agent_start_queue (position, created_at_ms, queue_id);
CREATE TABLE IF NOT EXISTS agent_start_queue_settings (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    max_working INTEGER CHECK (max_working IS NULL OR (max_working >= 1 AND max_working <= 32)),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);

-- step 122 -> 123 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_unfinished_dismissals (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    episode TEXT NOT NULL CHECK (length(episode) > 0),
    dismissed_at_ms INTEGER NOT NULL CHECK (dismissed_at_ms >= 0)
);

-- step 123 -> 124 (oldest reader 53, oldest writer 53)
ALTER TABLE pull_request_review_messages ADD COLUMN answered_by TEXT;

-- step 124 -> 125 (oldest reader 53, oldest writer 53)
ALTER TABLE work_claims ADD COLUMN other_issues_json TEXT;

-- step 125 -> 126 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_wake_policies (
    agent_id TEXT PRIMARY KEY,
    batch_ms INTEGER NOT NULL CHECK(batch_ms BETWEEN 30000 AND 7200000)
);

-- step 126 -> 127 (oldest reader 53, oldest writer 53)
ALTER TABLE schedules ADD COLUMN removal_pause_revision INTEGER;

-- step 127 -> 128 (oldest reader 53, oldest writer 53)
ALTER TABLE agent_runtime_at_rest_changes ADD COLUMN move_to_json TEXT;

-- step 128 -> 129 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_notice_parents (
    agent_id TEXT NOT NULL,
    parent_id TEXT NOT NULL CHECK (parent_id <> agent_id),
    active INTEGER NOT NULL DEFAULT 1,
    last_question TEXT,
    PRIMARY KEY (agent_id, parent_id)
);
CREATE INDEX IF NOT EXISTS agent_notice_parents_by_parent ON agent_notice_parents(parent_id, agent_id);
CREATE UNIQUE INDEX IF NOT EXISTS agent_notice_parents_current ON agent_notice_parents(agent_id) WHERE active = 1;
ALTER TABLE agent_hand_offs ADD COLUMN workers_json TEXT;
ALTER TABLE child_result_terminal_deliveries ADD COLUMN operation_id TEXT;
ALTER TABLE child_result_terminal_deliveries ADD COLUMN part_json TEXT;
ALTER TABLE child_result_terminal_deliveries ADD COLUMN generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE child_result_terminal_deliveries ADD COLUMN waiting INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS child_result_terminal_runs ON child_result_terminal_deliveries(operation_id);
CREATE INDEX IF NOT EXISTS child_result_terminal_messages ON child_result_terminal_deliveries(message_id);
CREATE INDEX IF NOT EXISTS child_result_terminal_waiting ON child_result_terminal_deliveries(operation_id) WHERE waiting = 1;

-- step 129 -> 130 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS work_levels (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    document_json TEXT NOT NULL
);

-- step 130 -> 131 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_spawn_work_levels (
    operation_id TEXT PRIMARY KEY NOT NULL,
    plan_sequence INTEGER NOT NULL CHECK (plan_sequence = 1),
    selection_json TEXT NOT NULL,
    FOREIGN KEY (operation_id, plan_sequence) REFERENCES agent_spawn_events(operation_id, sequence) ON DELETE CASCADE
);

-- step 131 -> 132 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_history_index (
    interaction_session_id TEXT NOT NULL,
    timeline_epoch TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    is_boundary INTEGER NOT NULL CHECK (is_boundary IN (0, 1)),
    turn_at_ms INTEGER,
    PRIMARY KEY (interaction_session_id, timeline_epoch, sequence),
    FOREIGN KEY (interaction_session_id, timeline_epoch, sequence)
        REFERENCES agent_timeline_rows(interaction_session_id, timeline_epoch, sequence) ON DELETE CASCADE
) WITHOUT ROWID;

-- step 132 -> 133 (oldest reader 53, oldest writer 53)
ALTER TABLE client_outbox_clients ADD COLUMN accepts_json TEXT;

-- step 133 -> 134 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS resource_reservations (
    reservation_id TEXT PRIMARY KEY NOT NULL,
    resource TEXT NOT NULL,
    holder TEXT NOT NULL,
    agent_id TEXT,
    starts_at_ms INTEGER NOT NULL,
    ends_at_ms INTEGER NOT NULL,
    note TEXT,
    session_id TEXT,
    owner_created INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_resource_reservations_resource_window
    ON resource_reservations (resource, ends_at_ms, starts_at_ms);
CREATE TABLE IF NOT EXISTS resource_blackouts (
    blackout_id TEXT PRIMARY KEY NOT NULL,
    resource TEXT NOT NULL,
    days_mask INTEGER NOT NULL,
    start_minute_utc INTEGER NOT NULL,
    end_minute_utc INTEGER NOT NULL,
    override_min_precedence INTEGER,
    label TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_resource_blackouts_resource
    ON resource_blackouts (resource);
CREATE TABLE IF NOT EXISTS resource_precedence (
    resource TEXT NOT NULL,
    holder TEXT NOT NULL,
    precedence INTEGER NOT NULL,
    note TEXT,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (resource, holder)
);

-- step 134 -> 135 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_scope_revisions (
    agent_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    record_json TEXT NOT NULL,
    PRIMARY KEY (agent_id, revision)
);
CREATE TABLE IF NOT EXISTS agent_scope_mutations (
    agent_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    PRIMARY KEY (agent_id, idempotency_key),
    FOREIGN KEY (agent_id, revision)
        REFERENCES agent_scope_revisions(agent_id, revision) ON DELETE CASCADE
);

-- step 135 -> 136 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS commitments (
    commitment_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    owner_agent_id TEXT,
    counterpart TEXT NOT NULL,
    counterpart_kind TEXT NOT NULL CHECK (counterpart_kind IN ('person', 'agent')),
    counterpart_agent_id TEXT,
    text TEXT NOT NULL,
    due_at_ms INTEGER NOT NULL CHECK (due_at_ms >= 0),
    status TEXT NOT NULL CHECK (status IN ('open', 'done', 'cancelled')),
    note TEXT,
    idempotency_key TEXT UNIQUE,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    closed_at_ms INTEGER CHECK (closed_at_ms IS NULL OR closed_at_ms >= created_at_ms),
    woken_for_due_at_ms INTEGER CHECK (woken_for_due_at_ms IS NULL OR woken_for_due_at_ms >= 0),
    woken_at_ms INTEGER CHECK (woken_at_ms IS NULL OR woken_at_ms >= 0),
    wake_outcome TEXT CHECK (wake_outcome IS NULL OR wake_outcome IN ('sent', 'agent_gone')),
    last_compaction_stop_ms INTEGER CHECK (last_compaction_stop_ms IS NULL OR last_compaction_stop_ms >= 0)
);
CREATE INDEX IF NOT EXISTS commitments_open_due_idx
ON commitments (due_at_ms, created_at_ms, commitment_id)
WHERE status = 'open';
CREATE INDEX IF NOT EXISTS commitments_owner_agent_open_idx
ON commitments (owner_agent_id, due_at_ms, commitment_id)
WHERE status = 'open' AND owner_agent_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS commitments_counterpart_agent_open_idx
ON commitments (counterpart_agent_id, due_at_ms, commitment_id)
WHERE status = 'open' AND counterpart_agent_id IS NOT NULL;

-- step 136 -> 137 (oldest reader 53, oldest writer 53)
CREATE TABLE IF NOT EXISTS agent_cloud_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    base_commit TEXT,
    checked_digest BLOB,
    omitted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (interaction_session_id, client_message_id)
);
