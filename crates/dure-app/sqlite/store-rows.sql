-- Sample rows for the steps in store-steps.sql (#2774), written right after
-- each step: a row in every table and, in some row, a value other than its
-- default in every column, at some version. The store's tests build the store
-- each older version held from the steps and these rows, open it with this
-- build and read every row back as it was. Under a step,
-- `-- sets table.column = value` is what the step writes into rows from
-- before it, or with `where table.column = value` into those that held that
-- value before it; a `where` on another table holds when a row of that table
-- held the value. `-- drops table` or `-- drops table.column` is what it
-- takes away. A section that is on main never changes: `pnpm store:check`
-- refuses an edit. A new step adds its own section.

-- version 1
INSERT INTO operation_events (event_id, operation_id, sequence, body_json, created_at_ms)
VALUES ('operation_events.event_id', 'operation_events.operation_id', 1, '{"type":"started","idempotency_key":"operation_events.idempotency_key","operation_kind":"operation_events.operation_kind"}', 1699999980000);
INSERT INTO operation_events (event_id, operation_id, sequence, body_json, created_at_ms)
VALUES ('operation_events.event_id.2', 'operation_events.operation_id', 2, '{"type":"progressed","stage":"operation_receipts.current_stage"}', 1699999980000);
INSERT INTO operation_events (event_id, operation_id, sequence, body_json, created_at_ms)
VALUES ('operation_events.event_id.3', 'operation_events.operation_id', 3, '{"type":"succeeded","result_code":"operation_receipts.terminal_code"}', 1700000040000);
INSERT INTO projects (project_id, root_path, display_name, created_at_ms, updated_at_ms)
VALUES ('projects.project_id', 'projects.root_path', 'projects.display_name', 1699999980000, 1699999980000);
INSERT INTO workspaces (workspace_id, project_id, root_path, created_at_ms, updated_at_ms, base_commit_sha)
VALUES ('workspaces.workspace_id', 'projects.project_id', 'workspaces.root_path', 1699999980000, 1699999980000, 'workspaces.base_commit_sha');
INSERT INTO agents (agent_id, workspace_id, provider_id, display_name, created_at_ms, updated_at_ms)
VALUES ('agents.agent_id', 'workspaces.workspace_id', 'agents.provider_id', 'agents.display_name', 1699999980000, 1699999980000);
INSERT INTO session_bindings (agent_id, runtime_kind_id, session_id, binding_generation, bound_at_ms, provider_conversation_id, credential_reference_id)
VALUES ('agents.agent_id', 'session_bindings.runtime_kind_id', 'session_bindings.session_id', 1, 1699999980000, 'session_bindings.provider_conversation_id', 'session_bindings.credential_reference_id');

-- step 1 -> 2
INSERT INTO operation_receipts (operation_id, idempotency_key, operation_kind, state, last_sequence, created_at_ms, updated_at_ms, current_stage, terminal_code)
VALUES ('operation_events.operation_id', 'operation_events.idempotency_key', 'operation_events.operation_kind', 'succeeded', 3, 1699999980000, 1700000040000, 'operation_receipts.current_stage', 'operation_receipts.terminal_code');

-- step 2 -> 3
INSERT INTO review_targets (review_id, worktree_path, worktree_git_dir, base_ref, base_commit_sha, head_commit_sha, created_at_ms, source_session_id, feedback_agent_id)
VALUES ('review_targets.review_id', 'review_targets.worktree_path', 'review_targets.worktree_git_dir', 'review_targets.base_ref', 'review_targets.base_commit_sha', 'review_targets.head_commit_sha', 1699999980000, 'review_targets.source_session_id', 'review_targets.feedback_agent_id');

-- step 4 -> 5
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-1', 'plugin-operation-1', 1, '{"kind":"started","idempotency_key":"plugin-request-1","plugin_id":"dure.beads","plugin_version":"1.0.0","compensation_for":null,"target_bindings":[{"key":"codex.profile.default","role":"profile_root","canonical_path_identity":"sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd","filesystem_object_identity":"sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","authority_generation_identity":"sha256:0000000000000000000000000000000000000000000000000000000000000000","authority_identity":"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff","binding_identity":"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"}],"operation_kind":"install","steps":[{"integration_id":"dure.beads.codex","adapter":"codex","executable":"codex","cli_version":"0.146.0","selector":{"plugin":"dure-beads","marketplace":"dure-bundled"},"registration_target":{"kind":"managed_profile","profile_root_key":"codex.profile.default"},"command":{"kind":"install_plugin","selector":{"plugin":"dure-beads","marketplace":"dure-bundled"},"scope":"managed","output":"json"}}]}', 1001);
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-2', 'plugin-operation-1', 2, '{"kind":"step_prepared","step_index":0,"attempt":1,"before":{"state":{"marketplace":{"kind":"registered","source_fingerprint":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","matches_expected_source":true,"scope":"managed"},"installation":{"kind":"absent"}},"digest":"sha256:645aa80fd2c5addccd4f55cbcc16e01bcf101b7be85563a411e35223f5d0f0c0"}}', 1002);
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-3', 'plugin-operation-1', 3, '{"kind":"step_reconciled","step_index":0,"attempt":1,"observed":{"state":{"marketplace":{"kind":"registered","source_fingerprint":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","matches_expected_source":true,"scope":"managed"},"installation":{"kind":"absent"}},"digest":"sha256:645aa80fd2c5addccd4f55cbcc16e01bcf101b7be85563a411e35223f5d0f0c0"},"resolution":{"kind":"not_applied"}}', 1003);
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-4', 'plugin-operation-1', 4, '{"kind":"step_prepared","step_index":0,"attempt":2,"before":{"state":{"marketplace":{"kind":"registered","source_fingerprint":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","matches_expected_source":true,"scope":"managed"},"installation":{"kind":"absent"}},"digest":"sha256:645aa80fd2c5addccd4f55cbcc16e01bcf101b7be85563a411e35223f5d0f0c0"}}', 1004);
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-5', 'plugin-operation-1', 5, '{"kind":"step_observed","step_index":0,"attempt":2,"outcome":{"kind":"succeeded"},"after":{"state":{"marketplace":{"kind":"registered","source_fingerprint":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","matches_expected_source":true,"scope":"managed"},"installation":{"kind":"installed","version":"1.0.0","enabled":true,"scope":"managed"}},"digest":"sha256:e2bff621bf3cb3088c60b5be162e5d5c07165377fad4aeb38697cefb5764280b"}}', 1005);
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-6', 'plugin-operation-1', 6, '{"kind":"effect_recorded","step_index":0,"attempt":2,"disposition":"created_dure_owned"}', 1006);
INSERT INTO plugin_apply_events (event_id, operation_id, sequence, body_json, recorded_at_ms)
VALUES ('plugin-operation-1-event-7', 'plugin-operation-1', 7, '{"kind":"succeeded"}', 1007);
INSERT INTO plugin_apply_receipts (operation_id, idempotency_key, plugin_id, plugin_version, operation_kind, state, last_sequence, receipt_json, created_at_ms, updated_at_ms)
VALUES ('plugin-operation-1', 'plugin-request-1', 'dure.beads', '1.0.0', 'install', 'succeeded', 7, '{"operation_id":"plugin-operation-1","idempotency_key":"plugin-request-1","plugin_id":"dure.beads","plugin_version":"1.0.0","compensation_for":null,"target_bindings":[{"key":"codex.profile.default","role":"profile_root","canonical_path_identity":"sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd","filesystem_object_identity":"sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","authority_generation_identity":"sha256:0000000000000000000000000000000000000000000000000000000000000000","authority_identity":"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff","binding_identity":"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"}],"operation_kind":"install","steps":[{"integration_id":"dure.beads.codex","adapter":"codex","executable":"codex","cli_version":"0.146.0","selector":{"plugin":"dure-beads","marketplace":"dure-bundled"},"registration_target":{"kind":"managed_profile","profile_root_key":"codex.profile.default"},"command":{"kind":"install_plugin","selector":{"plugin":"dure-beads","marketplace":"dure-bundled"},"scope":"managed","output":"json"}}],"state":"succeeded","last_sequence":7,"next_step_index":1,"recovery":{"kind":"none"},"effects":[{"step_index":0,"attempt":2,"step":{"integration_id":"dure.beads.codex","adapter":"codex","executable":"codex","cli_version":"0.146.0","selector":{"plugin":"dure-beads","marketplace":"dure-bundled"},"registration_target":{"kind":"managed_profile","profile_root_key":"codex.profile.default"},"command":{"kind":"install_plugin","selector":{"plugin":"dure-beads","marketplace":"dure-bundled"},"scope":"managed","output":"json"}},"before":{"state":{"marketplace":{"kind":"registered","source_fingerprint":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","matches_expected_source":true,"scope":"managed"},"installation":{"kind":"absent"}},"digest":"sha256:645aa80fd2c5addccd4f55cbcc16e01bcf101b7be85563a411e35223f5d0f0c0"},"after":{"state":{"marketplace":{"kind":"registered","source_fingerprint":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","matches_expected_source":true,"scope":"managed"},"installation":{"kind":"installed","version":"1.0.0","enabled":true,"scope":"managed"}},"digest":"sha256:e2bff621bf3cb3088c60b5be162e5d5c07165377fad4aeb38697cefb5764280b"},"disposition":"created_dure_owned"}],"compensation":null,"last_failure":null,"created_at_ms":1001,"updated_at_ms":1007}', 1001, 1007);

-- step 5 -> 6
INSERT INTO plugin_native_ownership_events (revision, journal_event_id, operation_id, step_index, attempt, ownership_key, action, body_json, recorded_at_ms)
VALUES (1, 'plugin-operation-1-event-6', 'plugin-operation-1', 0, 2, 'sha256:09e1a5d592fe6b278dafb76a4135f0e00ecffef1d0a3e16c6c42c6c7ba33a8fe', 'claimed', '{"kind":"claimed","ownership":{"target":{"key":"sha256:09e1a5d592fe6b278dafb76a4135f0e00ecffef1d0a3e16c6c42c6c7ba33a8fe","component":"plugin"},"owner_plugin_id":"dure.beads","owner_plugin_version":"1.0.0","owner_integration_id":"dure.beads.codex","owner_operation_id":"plugin-operation-1","owner_event_id":"plugin-operation-1-event-6","owner_step_index":0,"owner_attempt":2,"after_digest":"sha256:e2bff621bf3cb3088c60b5be162e5d5c07165377fad4aeb38697cefb5764280b","claimed_at_ms":1006}}', 1006);
INSERT INTO plugin_native_ownership (ownership_key, ledger_revision, receipt_json, updated_at_ms)
VALUES ('sha256:09e1a5d592fe6b278dafb76a4135f0e00ecffef1d0a3e16c6c42c6c7ba33a8fe', 1, '{"target":{"key":"sha256:09e1a5d592fe6b278dafb76a4135f0e00ecffef1d0a3e16c6c42c6c7ba33a8fe","component":"plugin"},"owner_plugin_id":"dure.beads","owner_plugin_version":"1.0.0","owner_integration_id":"dure.beads.codex","owner_operation_id":"plugin-operation-1","owner_event_id":"plugin-operation-1-event-6","owner_step_index":0,"owner_attempt":2,"after_digest":"sha256:e2bff621bf3cb3088c60b5be162e5d5c07165377fad4aeb38697cefb5764280b","claimed_at_ms":1006}', 1006);

-- step 7 -> 8
INSERT INTO agent_checkpoint_receipts (idempotency_key, schema_version, agent_id, session_id, binding_generation, expected_revision, checkpoint_text, result_revision, result_updated_at_ms)
VALUES ('agent_checkpoint_receipts.idempotency_key', 1, 'agents.agent_id', 'agent_checkpoint_receipts.session_id', 1, 1, 'agent_checkpoint_receipts.checkpoint_text', 1, 1699999980000);
INSERT INTO agent_checkpoints (agent_id, schema_version, checkpoint_text, revision, updated_by_session_id, updated_by_binding_generation, updated_at_ms)
VALUES ('agents.agent_id', 1, 'agent_checkpoints.checkpoint_text', 1, 'agent_checkpoints.updated_by_session_id', 1, 1699999980000);

-- step 8 -> 9
INSERT INTO plugin_native_target_bindings (physical_target_key, role, canonical_path_identity, filesystem_object_identity, authority_generation_identity, authority_identity, binding_identity, bound_by_operation_id, bound_by_event_id, bound_at_ms)
VALUES ('codex.profile.default', 'profile_root', 'sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd', 'sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', 'sha256:0000000000000000000000000000000000000000000000000000000000000000', 'sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff', 'sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff', 'plugin-operation-1', 'plugin-operation-1-event-1', 1001);

-- step 9 -> 10
INSERT INTO agent_checkpoint_binding_authorities (agent_id, schema_version, session_id, runtime_workspace_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch, binding_generation, updated_at_ms)
VALUES ('agents.agent_id', 1, 'agent_checkpoint_binding_authorities.session_id', 'agent_checkpoint_binding_authorities.runtime_workspace_id', 'agent_checkpoint_binding_authorities.runner_principal', 'agent_checkpoint_binding_authorities.runner_instance', 'agent_checkpoint_binding_authorities.channel_epoch', 'agent_checkpoint_binding_authorities.host_instance_id', 'agent_checkpoint_binding_authorities.terminal_epoch', 1, 1699999980000);

-- step 10 -> 11
INSERT INTO client_view_authorities (tenant_id, user_id, client_id, schema_version, client_generation, client_instance_id, updated_at_ms)
VALUES ('client_view_authorities.tenant_id', 'client_view_authorities.user_id', 'client_view_authorities.client_id', 1, 1, 'client_view_authorities.client_instance_id', 1699999980000);
INSERT INTO client_view_generation_receipts (idempotency_key, schema_version, tenant_id, user_id, client_id, expected_generation, next_instance_id, result_generation, result_updated_at_ms, expected_instance_id)
VALUES ('client_view_generation_receipts.idempotency_key', 1, 'client_view_generation_receipts.tenant_id', 'client_view_generation_receipts.user_id', 'client_view_generation_receipts.client_id', 1, 'client_view_generation_receipts.next_instance_id', 1, 1699999980000, 'client_view_generation_receipts.expected_instance_id');
INSERT INTO client_view_write_receipts (idempotency_key, schema_version, tenant_id, user_id, client_id, client_generation, client_instance_id, view_id, expected_revision, presentation_json, result_revision, result_updated_at_ms)
VALUES ('client_view_write_receipts.idempotency_key', 1, 'client_view_write_receipts.tenant_id', 'client_view_write_receipts.user_id', 'client_view_write_receipts.client_id', 1, 'client_view_write_receipts.client_instance_id', 'client_view_write_receipts.view_id', 1, '{}', 1, 1699999980000);
INSERT INTO client_views (tenant_id, user_id, client_id, view_id, schema_version, client_generation, client_instance_id, revision, presentation_json, updated_at_ms)
VALUES ('client_view_authorities.tenant_id', 'client_view_authorities.user_id', 'client_view_authorities.client_id', 'client_views.view_id', 1, 1, 'client_views.client_instance_id', 1, '{}', 1699999980000);

-- step 11 -> 12
INSERT INTO agent_spawn_events (event_id, operation_id, sequence, plan_token, idempotency_key, body_json, recorded_at_ms)
VALUES ('event-spawn-1-1', 'spawn-1', 1, 'sha256:22a39482e6a716d5cb1f549f62cf365c6f6964e83832f26532bf1950db822dbf', 'spawn-request-1', '{"kind":"planned","plan":{"schemaVersion":1,"operationId":"spawn-1","authority":{"backendId":"dure-backend-a","backendGeneration":"generation-1","projectId":"project-1","rootId":"root_0123456789abcdef0123456789abcdef","repositoryId":"repo_fedcba9876543210fedcba9876543210"},"request":{"schemaVersion":1,"idempotencyKey":"spawn-request-1","projectId":"project-1","providerId":"provider.codex","executionProfile":{"kind":"provider_default"},"agentName":"codex-agent","worktree":{"kind":"project_root"},"providerConversationRef":null,"permissionMode":"default","promptDigest":"sha256:b126309a7cb0373d46376478572008cd97cd59895071f0538acbaf2624029ac9"},"agentId":"agent-spawn-1","workspaceId":"workspace-spawn-1","launch":{"interactionProfile":"native_cli","sessionId":"session-spawn-1","runtime":{"runtimeKindId":"runtime.hmux","requiredCapabilities":["session.create"]}},"planToken":"sha256:22a39482e6a716d5cb1f549f62cf365c6f6964e83832f26532bf1950db822dbf"}}', 101);
INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, last_sequence, receipt_json, created_at_ms, updated_at_ms)
VALUES ('spawn-1', 'spawn-request-1', 'sha256:22a39482e6a716d5cb1f549f62cf365c6f6964e83832f26532bf1950db822dbf', 'applying', 1, '{"schemaVersion":1,"operationId":"spawn-1","plan":{"schemaVersion":1,"operationId":"spawn-1","authority":{"backendId":"dure-backend-a","backendGeneration":"generation-1","projectId":"project-1","rootId":"root_0123456789abcdef0123456789abcdef","repositoryId":"repo_fedcba9876543210fedcba9876543210"},"request":{"schemaVersion":1,"idempotencyKey":"spawn-request-1","projectId":"project-1","providerId":"provider.codex","executionProfile":{"kind":"provider_default"},"agentName":"codex-agent","worktree":{"kind":"project_root"},"providerConversationRef":null,"permissionMode":"default","promptDigest":"sha256:b126309a7cb0373d46376478572008cd97cd59895071f0538acbaf2624029ac9"},"agentId":"agent-spawn-1","workspaceId":"workspace-spawn-1","launch":{"interactionProfile":"native_cli","sessionId":"session-spawn-1","runtime":{"runtimeKindId":"runtime.hmux","requiredCapabilities":["session.create"]}},"planToken":"sha256:22a39482e6a716d5cb1f549f62cf365c6f6964e83832f26532bf1950db822dbf"},"state":"applying","lastSequence":1,"completed":[],"recovery":{"kind":"continue","stage":"worktree","next_attempt":1},"terminalCode":null,"createdAtMs":101,"updatedAtMs":101}', 101, 101);

-- step 12 -> 13
INSERT INTO workflow_runs (run_id, contribution_id, coordinator_agent_id, coordinator_session_id, coordinator_binding_generation, created_at_ms)
VALUES ('workflow_runs.run_id', 'workflow_runs.contribution_id', 'workflow_runs.coordinator_agent_id', 'workflow_runs.coordinator_session_id', 1, 1699999980000);
INSERT INTO workflow_tasks (task_id, run_id, schema_version, summary, instructions, state, created_at_ms, updated_at_ms)
VALUES ('workflow_tasks.task_id', 'workflow_runs.run_id', 1, 'workflow_tasks.summary', 'workflow_tasks.instructions', 'dispatched', 1699999980000, 1699999980000);
INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id', 'workflow_tasks.task_id', 'workflow_dispatches.provider_id', 'workflow_dispatches.runtime_kind_id', 'workflow_dispatches.target_reference', 1, 'starting', 1699999980000, 1699999980000);
INSERT INTO workflow_delegate_once_receipts (idempotency_key, request_digest, run_id, task_id, dispatch_id)
VALUES ('workflow_delegate_once_receipts.idempotency_key', 'workflow_delegate_once_receipts.request_digest', 'workflow_runs.run_id', 'workflow_tasks.task_id', 'workflow_dispatches.dispatch_id');
INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.2', 'workflow_tasks.task_id', 'workflow_dispatches.provider_id', 'workflow_dispatches.runtime_kind_id', 'workflow_dispatches.target_reference', 2, 'completed', 1699999980000, 1699999980000);
INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.3', 'workflow_tasks.task_id', 'workflow_dispatches.provider_id', 'workflow_dispatches.runtime_kind_id', 'workflow_dispatches.target_reference', 3, 'starting', 1699999980000, 1699999980000);

-- step 13 -> 14
UPDATE workflow_dispatch_launches
SET state = 'active', session_id = 'workflow_dispatch_launches.session_id', workspace_id = 'workspaces.workspace_id', provider_id = 'workflow_dispatch_launches.provider_id', runner_principal = 'workflow_dispatch_launches.runner_principal', runner_instance = 'workflow_dispatch_launches.runner_instance', channel_epoch = 'workflow_dispatch_launches.channel_epoch', host_instance_id = 'workflow_dispatch_launches.host_instance_id', terminal_epoch = 'workflow_dispatch_launches.terminal_epoch'
WHERE dispatch_id = 'workflow_dispatches.dispatch_id.3';

-- step 14 -> 15
-- sets workflow_dispatch_launches.prompt_delivery_idempotency_key = 'prompt:workflow:workflow_dispatches.dispatch_id.3' where workflow_dispatch_launches.state = 'active'
-- sets workflow_dispatch_launches.prompt_delivery_state = 'uncertain' where workflow_dispatch_launches.state = 'active'
UPDATE workflow_dispatch_launches
SET prompt_delivery_state = 'written_to_pty', prompt_delivery_evidence_json = '{"sample":"workflow_dispatch_launches.prompt_delivery_evidence_json"}'
WHERE dispatch_id = 'workflow_dispatches.dispatch_id.3';
INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.4', 'workflow_tasks.task_id', 'workflow_dispatches.provider_id', 'workflow_dispatches.runtime_kind_id', 'workflow_dispatches.target_reference', 4, 'starting', 1699999980000, 1699999980000);
INSERT INTO workflow_dispatch_launches (dispatch_id, launch_idempotency_key, state, session_id, workspace_id, provider_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch, prompt_delivery_idempotency_key, prompt_delivery_state, prompt_delivery_error_code, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.4', 'workflow:workflow_dispatches.dispatch_id.4', 'active', 'workflow_dispatch_launches.session_id', 'workspaces.workspace_id', 'workflow_dispatch_launches.provider_id', 'workflow_dispatch_launches.runner_principal', 'workflow_dispatch_launches.runner_instance', 'workflow_dispatch_launches.channel_epoch', 'workflow_dispatch_launches.host_instance_id', 'workflow_dispatch_launches.terminal_epoch', 'prompt:workflow:workflow_dispatches.dispatch_id.4', 'failed', 'workflow_dispatch_launches.prompt_delivery_error_code', 1699999980000);

-- step 16 -> 17
UPDATE workflow_dispatches SET completion_result = 'workflow_dispatches.completion_result';

-- step 17 -> 18
INSERT INTO workflow_interaction_acknowledgements (authority_key, operation_key, fingerprint)
VALUES ('workflow_interaction_acknowledgements.authority_key', 'workflow_interaction_acknowledgements.operation_key', 'workflow_interaction_acknowledgements.fingerprint');
INSERT INTO workflow_interaction_authorities (dispatch_id, authority_key, workspace_id, revision, interaction_capability, completion_capability, worker_endpoint_json, worker_session_json, coordinator_grant_json, coordinator_reply_capability, negotiation_idempotency_key, negotiation_digest, created_at_ms, updated_at_ms, tenant_ref, blocked_by, deadline_json)
VALUES ('workflow_dispatches.dispatch_id', 'workflow_interaction_authorities.authority_key', 'workspaces.workspace_id', 1, 'workflow_interaction_authorities.interaction_capability', 'workflow_interaction_authorities.completion_capability', '{}', '{}', '{}', 'workflow_interaction_authorities.coordinator_reply_capability', 'workflow_interaction_authorities.negotiation_idempotency_key', 'workflow_interaction_authorities.negotiation_digest', 1699999980000, 1699999980000, 'workflow_interaction_authorities.tenant_ref', 'workflow_interaction_authorities.blocked_by', '{"sample":"workflow_interaction_authorities.deadline_json"}');
INSERT INTO workflow_interaction_cursors (authority_key, next_cursor)
VALUES ('workflow_interaction_cursors.authority_key', 1);
INSERT INTO workflow_interaction_events (authority_key, cursor, event_json)
VALUES ('workflow_interaction_events.authority_key', 1, '{}');
INSERT INTO workflow_interaction_idempotency (authority_key, operation_key, entry_json)
VALUES ('workflow_interaction_idempotency.authority_key', 'workflow_interaction_idempotency.operation_key', '{}');
INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json)
VALUES ('workflow_interaction_authorities.authority_key', 'workflow_interactions.interaction_id', 'workflow_dispatches.dispatch_id', '{}');
INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json, wake_held_at_ms)
VALUES ('workflow_interaction_events.authority_key', 'workflow_interaction_deliveries.receipt_id', 1, '{}', 1700000040000);

-- step 18 -> 19
INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.5', 'workflow_tasks.task_id', 'workflow_dispatches.provider_id', 'workflow_dispatches.runtime_kind_id', 'workflow_dispatches.target_reference', 5, 'starting', 1699999980000, 1699999980000);
INSERT INTO workflow_dispatch_launches (dispatch_id, launch_idempotency_key, delivery_mode, state, session_id, workspace_id, provider_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.5', 'workflow:workflow_dispatches.dispatch_id.5', 'durable_inbox', 'active', 'workflow_dispatch_launches.session_id', 'workspaces.workspace_id', 'workflow_dispatch_launches.provider_id', 'workflow_dispatch_launches.runner_principal', 'workflow_dispatch_launches.runner_instance', 'workflow_dispatch_launches.channel_epoch', 'workflow_dispatch_launches.host_instance_id', 'workflow_dispatch_launches.terminal_epoch', 1699999980000);

-- step 19 -> 20
INSERT INTO schedule_mutation_receipts (idempotency_key, request_digest, mutation_kind, schedule_id, result_json, recorded_at_ms)
VALUES ('schedule_mutation_receipts.idempotency_key', 'schedule_mutation_receipts.request_digest', 'put', 'schedule_mutation_receipts.schedule_id', '{}', 1699999980000);
INSERT INTO schedules (schedule_id, schema_version, revision, name, enabled, expression, timezone, run_template_json, created_at_ms, updated_at_ms, deleted_at_ms)
VALUES ('schedules.schedule_id', 1, 1, 'schedules.name', 0, 'schedules.expression', 'schedules.timezone', '{}', 1699999980000, 1699999980000, 1700000040000);
INSERT INTO schedule_occurrences (schedule_id, scheduled_for_ms, schema_version, schedule_revision, idempotency_key, run_template_json, state, created_at_ms, updated_at_ms)
VALUES ('schedules.schedule_id', 1699999980000, 1, 1, 'schedule_occurrences.idempotency_key', '{}', 'running', 1699999980000, 1699999980000);
INSERT INTO schedule_occurrences (schedule_id, scheduled_for_ms, schema_version, schedule_revision, idempotency_key, run_template_json, state, operation_id, error_code, created_at_ms, updated_at_ms)
VALUES ('schedules.schedule_id', 1700000040000, 1, 1, 'schedule_occurrences.idempotency_key.succeeded', '{}', 'succeeded', 'schedule_occurrences.operation_id', NULL, 1699999980000, 1699999980000);
INSERT INTO schedule_occurrences (schedule_id, scheduled_for_ms, schema_version, schedule_revision, idempotency_key, run_template_json, state, operation_id, error_code, created_at_ms, updated_at_ms)
VALUES ('schedules.schedule_id', 1700000100000, 1, 1, 'schedule_occurrences.idempotency_key.failed', '{}', 'failed', NULL, 'schedule_occurrences.error_code', 1699999980000, 1699999980000);

-- step 20 -> 21
-- sets schedules.admitted_through_ms = 1700000100000

-- step 21 -> 22
INSERT INTO provider_launch_defaults (singleton, schema_version, revision, defaults_json, fingerprint, updated_at_ms)
VALUES (1, 1, 1, '{}', 'provider_launch_defaults.fingerprint', 1699999980000);
INSERT INTO provider_launch_defaults_put_receipts (idempotency_key, request_json, receipt_json)
VALUES ('provider_launch_defaults_put_receipts.idempotency_key', '{}', '{}');

-- step 22 -> 23
INSERT INTO agent_interaction_sessions (interaction_session_id, schema_version, agent_id, provider_id, execution_profile_json, runtime_generation, provider_epoch, timeline_epoch, binding_revision, history_complete, created_at_ms, updated_at_ms, provider_conversation_ref)
VALUES ('agent_interaction_sessions.interaction_session_id', 1, 'agents.agent_id', 'agent_interaction_sessions.provider_id', '{}', 'agent_interaction_sessions.runtime_generation', 'agent_interaction_sessions.provider_epoch', 'agent_interaction_sessions.timeline_epoch', 1, 0, 1699999980000, 1699999980000, 'agent_interaction_sessions.provider_conversation_ref');
INSERT INTO agent_pending_answer_effects (idempotency_key, interaction_session_id, request_id, runtime_generation, provider_epoch, intent_json, request_json, state, updated_at_ms, provider_receipt_json)
VALUES ('agent_pending_answer_effects.idempotency_key', 'agent_interaction_sessions.interaction_session_id', 'agent_pending_answer_effects.request_id', 'agent_pending_answer_effects.runtime_generation', 'agent_pending_answer_effects.provider_epoch', '{}', '{}', 'prepared', 1699999980000, '{"sample":"agent_pending_answer_effects.provider_receipt_json"}');
INSERT INTO agent_pending_requests (interaction_session_id, request_id, runtime_generation, provider_epoch, kind, client_message_id, payload_json, origin_provider_sequence, state, created_at_ms, updated_at_ms, turn_id, outcome_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_pending_requests.request_id', 'agent_pending_requests.runtime_generation', 'agent_pending_requests.provider_epoch', 'permission', 'agent_pending_requests.client_message_id', '{}', 1, 'pending', 1699999980000, 1699999980000, 'agent_pending_requests.turn_id', '{"sample":"agent_pending_requests.outcome_json"}');
INSERT INTO agent_provider_gaps (interaction_session_id, runtime_generation, provider_epoch, requested_after_sequence, dropped_through_sequence, receipt_json, observed_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_provider_gaps.runtime_generation', 'agent_provider_gaps.provider_epoch', 1, 2, '{}', 1699999980000);
INSERT INTO agent_provider_streams (interaction_session_id, runtime_generation, provider_epoch, committed_through_sequence, pending_snapshot_through_sequence, retired_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_provider_streams.runtime_generation', 'agent_provider_streams.provider_epoch', 1, 1, 1700000040000);
INSERT INTO agent_timeline_live_text (interaction_session_id, stream_id, item_id, kind, text_value, provider_message_id, updated_at_ms, turn_id, client_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_live_text.stream_id', 'agent_timeline_live_text.item_id', 'assistant', 'agent_timeline_live_text.text_value', 'agent_timeline_live_text.provider_message_id', 1699999980000, 'agent_timeline_live_text.turn_id', 'agent_timeline_live_text.client_message_id');
INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms, turn_id, client_message_id, provider_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_rows.timeline_epoch', 1, 'agent_timeline_rows.item_id', '{}', 1699999980000, 'agent_timeline_rows.turn_id', 'agent_timeline_rows.client_message_id', 'agent_timeline_rows.provider_message_id');
INSERT INTO agent_timeline_source_receipts (interaction_session_id, runtime_generation, provider_epoch, provider_sequence, event_fingerprint, receipt_json, recorded_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_source_receipts.runtime_generation', 'agent_timeline_source_receipts.provider_epoch', 1, 'agent_timeline_source_receipts.event_fingerprint', '{}', 1699999980000);
INSERT INTO agent_turn_effects (interaction_session_id, client_message_id, runtime_generation, provider_epoch, turn_id, intent_json, state, timeline_sequence, updated_at_ms, provider_receipt_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_turn_effects.client_message_id', 'agent_turn_effects.runtime_generation', 'agent_turn_effects.provider_epoch', 'agent_turn_effects.turn_id', '{}', 'prepared', 1, 1699999980000, '{"sample":"agent_turn_effects.provider_receipt_json"}');

-- step 23 -> 24
INSERT INTO provider_credential_profiles (schema_version, provider_id, reference_id, profile_directory_name, credential_generation, profile_device, profile_inode)
VALUES (1, 'provider_credential_profiles.provider_id', 'provider_credential_profiles.reference_id', 'provider_credential_profiles.profile_directory_name', 'provider_credential_profiles.credential_generation', 'provider_credential_profiles.profile_device', 'provider_credential_profiles.profile_inode');

-- step 25 -> 26
INSERT INTO agent_runtime_selections (agent_id, schema_version, provider_id, interaction_profile, revision, selected_by_operation_id, selection_json, updated_at_ms)
VALUES ('agents.agent_id', 1, 'agent_runtime_selections.provider_id', 'native_cli', 2, 'agent_runtime_selections.selected_by_operation_id', '{}', 1699999980000);
INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, created_at_ms, updated_at_ms)
VALUES ('agent_runtime_transitions.operation_id', 'agent_runtime_transitions.idempotency_key', 'agents.agent_id', 'admitted', 1, '{}', 1699999980000, 1699999980000);

-- step 26 -> 27
INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, removal_json, created_at_ms, updated_at_ms)
VALUES ('agent_runtime_closes.operation_id', 'agent_runtime_closes.idempotency_key', 'agents.agent_id', 'admitted', 1, '{}', '{"sample":"agent_runtime_closes.removal_json"}', 1699999980000, 1699999980000);

-- step 28 -> 29
-- sets agent_runtime_closes.removal_json = NULL
UPDATE agent_runtime_closes SET removal_json = '{"sample":"agent_runtime_closes.removal_json"}';

-- step 30 -> 31
INSERT INTO agent_runtime_native_rehost_receipts (agent_id, schema_version, operation_id, selection_revision, source_session_id, source_workspace_id, source_runner_principal, source_runner_instance, source_channel_epoch, source_host_instance_id, source_terminal_epoch, session_id, workspace_id, launch_idempotency_key, committed_at_ms, provider_launch_reference)
VALUES ('agents.agent_id', 1, 'agent_runtime_native_rehost_receipts.operation_id', 2, 'agent_runtime_native_rehost_receipts.source_session_id', 'agent_runtime_native_rehost_receipts.source_workspace_id', 'agent_runtime_native_rehost_receipts.source_runner_principal', 'agent_runtime_native_rehost_receipts.source_runner_instance', 'agent_runtime_native_rehost_receipts.source_channel_epoch', 'agent_runtime_native_rehost_receipts.source_host_instance_id', 'agent_runtime_native_rehost_receipts.source_terminal_epoch', 'agent_runtime_native_rehost_receipts.session_id', 'agent_runtime_native_rehost_receipts.workspace_id', 'agent_runtime_native_rehost_receipts.launch_idempotency_key', 1699999980000, 'agent_runtime_native_rehost_receipts.provider_launch_reference');

-- step 31 -> 32
-- sets agent_spawn_events.agent_id = 'agent-spawn-1'

-- step 32 -> 33
INSERT INTO agent_dispatch_stops (operation_id, agent_id, spawn_operation_id, plan_token, state, journal_revision, runtime_selection_json, runtime_authority_json, owned_checkout_json, planned_at_ms, updated_at_ms)
VALUES ('agent_dispatch_stops.operation_id', 'agents.agent_id', 'agent_dispatch_stops.spawn_operation_id', 'agent_dispatch_stops.plan_token', 'planned', 1, '{}', '{}', '{}', 1699999980000, 1699999980000);
UPDATE workflow_dispatch_launches SET effective_launch_idempotency_key = 'workflow_dispatch_launches.effective_launch_idempotency_key'
WHERE dispatch_id = 'workflow_dispatches.dispatch_id';
INSERT INTO agent_dispatch_stops (operation_id, agent_id, spawn_operation_id, plan_token, state, journal_revision, runtime_selection_json, runtime_authority_json, owned_checkout_json, runtime_close_operation_id, terminal_workspace_receipt_json, planned_at_ms, authorized_at_ms, updated_at_ms)
VALUES ('agent_dispatch_stops.operation_id.succeeded', 'agents.agent_id', 'agent_dispatch_stops.spawn_operation_id', 'agent_dispatch_stops.plan_token.succeeded', 'succeeded', 3, '{}', '{}', '{}', 'agent_runtime_closes.operation_id', '{"sample":"agent_dispatch_stops.terminal_workspace_receipt_json"}', 1699999980000, 1700000040000, 1700000040000);

-- step 34 -> 35
-- drops agent_dispatch_stops.owned_checkout_json
-- sets agent_dispatch_stops.workspace_action_json = '{"workspaceDisposition":"remove_owned","ownedCheckout":{}}'

-- step 38 -> 39
-- sets schedule_occurrences.state = 'pending' where schedule_occurrences.state = 'running'
-- sets schedule_occurrences.state = 'started' where schedule_occurrences.state = 'succeeded'
UPDATE schedule_occurrences SET dispatch_id = 'workflow_dispatches.dispatch_id'
WHERE idempotency_key = 'schedule_occurrences.idempotency_key';

-- step 39 -> 40
INSERT INTO agent_runtime_transition_requests (idempotency_key, agent_id, fingerprint, outcome_json)
VALUES ('agent_runtime_transition_requests.idempotency_key', 'agents.agent_id', 'agent_runtime_transition_requests.fingerprint', '{}');

-- step 40 -> 41
INSERT INTO workflow_action_effects (dispatch_id, operation_id, plan_sequence, report_dispatch_id)
VALUES ('workflow_dispatches.dispatch_id', 'spawn-1', 1, 'workflow_dispatches.dispatch_id');
INSERT INTO workflow_definition_receipts (idempotency_key, request_digest, result_json)
VALUES ('workflow_definition_receipts.idempotency_key', 'workflow_definition_receipts.request_digest', '{}');
INSERT INTO workflow_definitions (workflow_id, revision, record_json)
VALUES ('workflow_definitions.workflow_id', 1, '{}');
INSERT INTO workflow_run_events (run_id, revision, kind, observed_at_ms, dispatch_id)
VALUES ('workflow_runs.run_id', 1, 'workflow_run_events.kind', 1699999980000, 'workflow_dispatches.dispatch_id');
INSERT INTO workflow_versions (workflow_id, version, record_json)
VALUES ('workflow_definitions.workflow_id', 1, '{}');
INSERT INTO workflow_run_sources (run_id, workflow_id, workflow_version, idempotency_key, revision, settled, summary_json, record_json)
VALUES ('workflow_runs.run_id', 'workflow_definitions.workflow_id', 1, 'workflow_run_sources.idempotency_key', 1, 0, '{}', '{}');
INSERT INTO workflow_runs (run_id, contribution_id, created_at_ms, coordinator_kind, coordinator_ref)
VALUES ('workflow_runs.run_id.service', 'workflow_runs.contribution_id', 1699999980000, 'service', 'workflow_runs.coordinator_ref');

-- step 41 -> 42
INSERT INTO session_checkout_bindings (owner_id, registration_id, binding_json, admission, close_payload_json)
VALUES ('session_checkout_bindings.owner_id', 'registration-1', '{}', 'open', '{"sample":"session_checkout_bindings.close_payload_json"}');

-- step 43 -> 44
UPDATE workflow_dispatch_launches SET prepared_launch_json = '{"sample":"workflow_dispatch_launches.prepared_launch_json"}';

-- step 44 -> 45
UPDATE agent_runtime_selections SET checkout_owner_id = 'session_checkout_bindings.owner_id';

-- step 45 -> 46
-- drops agent_runtime_selections.checkout_owner_id
-- sets agents.checkout_owner_id = 'session_checkout_bindings.owner_id' where agent_runtime_selections.checkout_owner_id = 'session_checkout_bindings.owner_id'

-- step 46 -> 47
INSERT INTO agent_checkout_roots (origin_id, origin_json, registration_id)
VALUES ('agent_checkout_roots.origin_id', '{}', 'registration-1');

-- step 47 -> 48
INSERT INTO agent_goal_mutations (agent_id, idempotency_key, request_json, record_json)
VALUES ('agents.agent_id', 'agent_goal_mutations.idempotency_key', '{}', '{}');
INSERT INTO agent_goals (agent_id, record_json)
VALUES ('agents.agent_id', '{}');

-- step 48 -> 49
INSERT INTO agent_queued_turns (interaction_session_id, client_message_id, queued_sequence, record_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_queued_turns.client_message_id', 1, '{}');

-- step 49 -> 50
INSERT INTO agent_recoveries (attempt_id, agent_id, record_json)
VALUES ('agent_recoveries.attempt_id', 'agents.agent_id', '{}');
INSERT INTO provider_recovery_mutations (provider_id, idempotency_key, request_json, record_json)
VALUES ('provider_recovery_mutations.provider_id', 'provider_recovery_mutations.idempotency_key', '{}', '{}');
INSERT INTO provider_recovery_policies (provider_id, record_json)
VALUES ('provider_recovery_policies.provider_id', '{}');
INSERT INTO provider_recovery_usage (provider_id, reference_id, credential_generation, used_percent, observed_at_ms, reported_at_ms, signed_out_at_ms)
VALUES ('provider_recovery_usage.provider_id', 'provider_recovery_usage.reference_id', 'provider_recovery_usage.credential_generation', 'provider_recovery_usage.used_percent', 1700000040000, 1700000040000, 1700000040000);

-- step 50 -> 51
INSERT INTO provider_credential_profile_aliases (provider_id, reference_id, canonical_reference_id)
VALUES ('provider_credential_profiles.provider_id', 'provider_credential_profile_aliases.reference_id', 'provider_credential_profiles.reference_id');

-- step 53 -> 54
INSERT INTO work_claims (repository, holder, record_json)
VALUES ('work_claims.repository', 'work_claims.holder', '{}');

-- step 54 -> 55
INSERT INTO child_result_policies (operation_id, record_json)
VALUES ('child_result_policies.operation_id', '{}');

-- step 62 -> 63
INSERT INTO agent_manager_choices (agent_id, record_json)
VALUES ('agent_manager_choices.agent_id', '{}');

-- step 63 -> 64
INSERT INTO agent_recovery_pins (agent_id, pinned_at_ms)
VALUES ('agent_recovery_pins.agent_id', 1699999980000);

-- step 64 -> 65
INSERT INTO pull_request_events (sequence, event_id, run_operation_id, kind, occurred_at_ms, event_json)
VALUES (1, 'pull_request_events.event_id', 'pull_request_events.run_operation_id', 'pull_request_events.kind', 1699999980000, '{}');

-- step 65 -> 66
INSERT INTO app_selected_accounts (app_channel, provider_id, reference_id)
VALUES ('app_selected_accounts.app_channel', 'app_selected_accounts.provider_id', 'app_selected_accounts.reference_id');

-- step 66 -> 67
UPDATE agent_recovery_pins SET pinned = 2;

-- step 67 -> 68
INSERT INTO client_outbox_clients (client_id, label, last_seen_at_ms)
VALUES ('client_outbox_clients.client_id', 'client_outbox_clients.label', 1699999980000);
INSERT INTO client_outbox_entries (entry_id, sequence, client_id, recipient_key, sender_agent_id, state, created_at_ms, expires_at_ms, settled_at_ms, record_json)
VALUES ('client_outbox_entries.entry_id', 1, 'client_outbox_entries.client_id', 'client_outbox_entries.recipient_key', 'client_outbox_entries.sender_agent_id', 'client_outbox_entries.state', 1699999980000, 1699999980000, 1700000040000, '{"sample":"client_outbox_entries.record_json"}');
INSERT INTO client_outbox_meta (singleton, epoch, next_sequence)
VALUES (1, 'client_outbox_meta.epoch', 1);

-- step 68 -> 69
INSERT INTO client_link_consents (profile_id, record_json)
VALUES ('client_link_consents.profile_id', '{}');
INSERT INTO client_link_prompt_pause (id, in_a_row, paused_until_ms)
VALUES (1, 1, 1699999980000);

-- step 69 -> 70
UPDATE agent_spawn_events SET launch_features_json = '{"sample":"agent_spawn_events.launch_features_json"}';
UPDATE provider_launch_defaults SET launch_features_json = '{"sample":"provider_launch_defaults.launch_features_json"}';

-- step 70 -> 71
INSERT INTO client_link_client (id, client_id, label)
VALUES (1, 'client_link_client.client_id', 'client_link_client.label');

-- step 71 -> 72
INSERT INTO client_link_deliveries (digest, profile_id, outcome, decided_at_ms)
VALUES ('client_link_deliveries.digest', 'client_link_deliveries.profile_id', 'delivered', 1699999980000);
INSERT INTO client_link_introductions (profile_id, backend_id, agent_id, introduced_at_ms)
VALUES ('client_link_introductions.profile_id', 'client_link_introductions.backend_id', 'client_link_introductions.agent_id', 1699999980000);

-- step 72 -> 73
INSERT INTO client_link_runs (profile_id, backend_id, operation_id, parent_agent_id, child_agent_id, recorded_at_ms)
VALUES ('client_link_runs.profile_id', 'client_link_runs.backend_id', 'client_link_runs.operation_id', 'client_link_runs.parent_agent_id', 'client_link_runs.child_agent_id', 1699999980000);
INSERT INTO client_outbox_child_runs (operation_id, entry_id, left_at_ms)
VALUES ('client_outbox_child_runs.operation_id', 'client_outbox_child_runs.entry_id', 1699999980000);

-- step 73 -> 74
INSERT INTO child_result_notices (operation_id, interaction_session_id, record_json)
VALUES ('child_result_notices.operation_id', 'agent_interaction_sessions.interaction_session_id', '{}');

-- step 74 -> 75
INSERT INTO client_link_relay_consents (from_profile_id, to_profile_id, record_json)
VALUES ('client_link_relay_consents.from_profile_id', 'client_link_relay_consents.to_profile_id', '{}');

-- step 76 -> 77
INSERT INTO agent_goal_pausers (agent_id, revision, paused_by)
VALUES ('agents.agent_id', 1, 'person');

-- step 77 -> 78
INSERT INTO agent_person_inputs (interaction_session_id, client_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_person_inputs.client_message_id');

-- step 79 -> 80
INSERT INTO remote_message_notices (interaction_session_id, client_message_id, record_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'remote_message_notices.client_message_id', '{}');

-- step 80 -> 81
UPDATE review_targets SET ssh_host_id = 'review_targets.ssh_host_id';

-- step 81 -> 82
INSERT INTO agent_read_marks (agent_id, terminal_epoch, read_through, first_read_at_ms)
VALUES ('agents.agent_id', 'agent_read_marks.terminal_epoch', 1, 1699999980000);

-- step 83 -> 84
INSERT INTO agent_mutes (agent_id, muted)
VALUES ('agents.agent_id', 0);

-- step 84 -> 85
INSERT INTO provider_credential_profile_names (provider_id, profile_directory_name, name, name_key)
VALUES ('provider_credential_profiles.provider_id', 'provider_credential_profiles.profile_directory_name', 'provider_credential_profile_names.name', 'provider_credential_profile_names.name_key');
