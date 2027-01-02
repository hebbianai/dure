-- Sample rows for the steps in store-steps.sql (#2774), written right after
-- each step. The store's tests build the store each older version held from
-- the steps and these rows, open it with this build and read every row back.
-- Under a step, `-- sets` and `-- drops` lines say what it does to rows from
-- before it; CONTRIBUTING.md (Store changes) has their form and the rules.
-- A section that is on main never changes: `pnpm store:check` refuses an
-- edit. A new step adds its own section.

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
VALUES ('client_view_write_receipts.idempotency_key', 1, 'client_view_write_receipts.tenant_id', 'client_view_write_receipts.user_id', 'client_view_write_receipts.client_id', 1, 'client_view_write_receipts.client_instance_id', 'client_view_write_receipts.view_id', 1, '{"selectedSessionId":"session-b","selectedSpaceId":"space-session-b","selectedPaneId":"pane-b","layout":[],"viewports":[{"paneId":"pane-b","anchorSequence":42,"scrollOffsetRows":1}],"filters":[{"filterId":"filter-session-b","enabled":true}],"subscriptions":[{"topic":"session_output","resourceId":"session-b"}]}', 1, 1699999980000);
INSERT INTO client_views (tenant_id, user_id, client_id, view_id, schema_version, client_generation, client_instance_id, revision, presentation_json, updated_at_ms)
VALUES ('client_view_authorities.tenant_id', 'client_view_authorities.user_id', 'client_view_authorities.client_id', 'client_views.view_id', 1, 1, 'client_views.client_instance_id', 1, '{"selectedSessionId":"session-b","selectedSpaceId":"space-session-b","selectedPaneId":"pane-b","layout":[],"viewports":[{"paneId":"pane-b","anchorSequence":42,"scrollOffsetRows":1}],"filters":[{"filterId":"filter-session-b","enabled":true}],"subscriptions":[{"topic":"session_output","resourceId":"session-b"}]}', 1699999980000);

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
SET prompt_delivery_state = 'written_to_pty', prompt_delivery_evidence_json = '{"providerReadyRevision":"4","providerReadyOutputSeq":"8","bodyRequestId":"body-1","submitRequestId":"submit-1","controllerGeneration":"3","activity":{"state":"observed","observedOutputSeq":"9"}}'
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
VALUES ('workflow_dispatches.dispatch_id', 'workflow_interaction_authorities.authority_key', 'workspaces.workspace_id', 1, 'workflow_interaction_authorities.interaction_capability', 'workflow_interaction_authorities.completion_capability', '{"endpointRef":"endpoint-worker-first","participant":"participant-worker-first","sessionIdentity":"session-adafb667be30c81a4dfb43a4b0016e8ea626bd2ba0b1a80eb0c6fe9d1c1e5502","generation":1,"deliveryCapability":"capability-worker-delivery-first","acknowledgementCapability":"capability-worker-ack-first","wakeCapability":"capability-worker-wake-first","integrationReceipt":{"installRootRef":"install-root-fixture","version":"fixture-v1","digest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","channel":"test","capabilities":["event_cursor_v1","idempotent_delivery_receipt_v1"]}}', '{"sessionId":"workflow-session-1","workspaceId":"workspace-1","providerId":"codex","runnerPrincipal":"runner-1","runnerInstance":"instance-1","channelEpoch":"channel-1","hostInstanceId":"host-1","terminalEpoch":"terminal-1"}', '{"membershipRef":"membership-coordinator-first","participant":"participant-coordinator","roles":["role.coordinator"],"capabilities":["capability-coordinator-delivery-first","capability-coordinator-reply-first"],"deliveryCapability":"capability-coordinator-delivery-first"}', 'workflow_interaction_authorities.coordinator_reply_capability', 'workflow_interaction_authorities.negotiation_idempotency_key', 'workflow_interaction_authorities.negotiation_digest', 1699999980000, 1699999980000, 'workflow_interaction_authorities.tenant_ref', 'workflow_interaction_authorities.blocked_by', '{"dueAtMs":3000,"overdueEventCursor":2}');
INSERT INTO workflow_interaction_cursors (authority_key, next_cursor)
VALUES ('workflow_interaction_cursors.authority_key', 1);
INSERT INTO workflow_interaction_events (authority_key, cursor, event_json)
VALUES ('workflow_interaction_events.authority_key', 1, '{"cursor":15,"target":{"authority":{"workspaceId":"workspace-1"},"runId":"run.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","taskId":"task.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","dispatchId":"dispatch.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","generation":1},"actor":"participant-coordinator","kind":{"kind":"decision_answered","decisionId":"decision.scope"},"recordedAtMs":3010}');
INSERT INTO workflow_interaction_idempotency (authority_key, operation_key, entry_json)
VALUES ('workflow_interaction_idempotency.authority_key', 'workflow_interaction_idempotency.operation_key', '{"fingerprint":"3e33cbaef7f72502390317a5d845e32c595717765a42ab9f8509283fa66015e4","receipt":{"operation":"answer","receipt":{"interaction":{"kind":"decision","common":{"id":"decision.scope","target":{"authority":{"workspaceId":"workspace-1"},"runId":"run.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","taskId":"task.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","dispatchId":"dispatch.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","generation":1},"author":"participant-worker-read-scope","audience":{"grants":[{"membershipRef":"membership-coordinator-read-scope","participant":"participant-coordinator","roles":["role.coordinator"],"capabilities":["capability-coordinator-delivery-read-scope","capability-coordinator-reply-read-scope"],"deliveryCapability":"capability-coordinator-delivery-read-scope"}]},"title":"Which scope?","descriptionMarkdown":"Pick one.","revision":2,"createdAtMs":3000},"response":{"kind":"text","minBytes":1,"maxBytes":64},"replyCapability":"capability-coordinator-reply-read-scope","state":{"state":"answered","receipt":{"answeredBy":"participant-coordinator","answer":{"kind":"text","value":"Local only."},"answeredAtMs":3010,"idempotencyKey":"answer-decision","sender":{"agent":"agent-lead"}}}},"dispatchState":"active","events":[{"cursor":15,"target":{"authority":{"workspaceId":"workspace-1"},"runId":"run.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","taskId":"task.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","dispatchId":"dispatch.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","generation":1},"actor":"participant-coordinator","kind":{"kind":"decision_answered","decisionId":"decision.scope"},"recordedAtMs":3010},{"cursor":16,"target":{"authority":{"workspaceId":"workspace-1"},"runId":"run.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","taskId":"task.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","dispatchId":"dispatch.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","generation":1},"actor":"participant-coordinator","kind":{"kind":"dispatch_unblocked","decisionId":"decision.scope"},"recordedAtMs":3010}],"deliveries":[{"receiptId":"delivery-73235d6d1e45d3c2f1d39e186347c5f4b9f9bd794566803e786ab78615e31331","eventCursor":15,"participant":"participant-coordinator","state":"queued"},{"receiptId":"delivery-42a77a4372a3afd4adda76a2322f40f68844073e1ff9d9863a3f4d18a80bf073","eventCursor":15,"participant":"participant-worker-read-scope","endpoint":{"endpointRef":"endpoint-worker-read-scope","sessionIdentity":"session-adafb667be30c81a4dfb43a4b0016e8ea626bd2ba0b1a80eb0c6fe9d1c1e5502","generation":1},"state":"queued"}],"idempotent":false}}}');
INSERT INTO workflow_interactions (authority_key, interaction_id, dispatch_id, record_json)
VALUES ('workflow_interaction_authorities.authority_key', 'workflow_interactions.interaction_id', 'workflow_dispatches.dispatch_id', '{"kind":"decision","common":{"id":"decision.scope","target":{"authority":{"workspaceId":"workspace-1"},"runId":"run.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","taskId":"task.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","dispatchId":"dispatch.065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","generation":1},"author":"participant-worker-read-scope","audience":{"grants":[{"membershipRef":"membership-coordinator-read-scope","participant":"participant-coordinator","roles":["role.coordinator"],"capabilities":["capability-coordinator-delivery-read-scope","capability-coordinator-reply-read-scope"],"deliveryCapability":"capability-coordinator-delivery-read-scope"}]},"title":"Which scope?","descriptionMarkdown":"Pick one.","revision":2,"createdAtMs":3000},"response":{"kind":"text","minBytes":1,"maxBytes":64},"replyCapability":"capability-coordinator-reply-read-scope","state":{"state":"answered","receipt":{"answeredBy":"participant-coordinator","answer":{"kind":"text","value":"Local only."},"answeredAtMs":3010,"idempotencyKey":"answer-decision","sender":{"agent":"agent-lead"}}}}');
INSERT INTO workflow_interaction_deliveries (authority_key, receipt_id, event_cursor, delivery_json, wake_held_at_ms)
VALUES ('workflow_interaction_events.authority_key', 'workflow_interaction_deliveries.receipt_id', 1, '{"observed_at_ms":1797750558649,"acknowledged_at_ms":1797750558670,"receipt":{"receiptId":"delivery-609c584ea01bc668c375abbe9db4cf1a8388ba4a27f4f5756246e81579eb1ffe","eventCursor":7,"participant":"participant-worker-read-rows","endpoint":{"endpointRef":"endpoint-worker-read-rows","sessionIdentity":"session-adafb667be30c81a4dfb43a4b0016e8ea626bd2ba0b1a80eb0c6fe9d1c1e5502","generation":1},"state":"acknowledged","wake":{"state":"triggered","effectRef":"wake-effect-settled-6","updatedAtMs":2062}},"delivery_capability":"capability-worker-delivery-read-rows","wake_capability":"capability-worker-wake-read-rows"}', 1700000040000);

-- step 18 -> 19
INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, created_at_ms, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.5', 'workflow_tasks.task_id', 'workflow_dispatches.provider_id', 'workflow_dispatches.runtime_kind_id', 'workflow_dispatches.target_reference', 5, 'starting', 1699999980000, 1699999980000);
INSERT INTO workflow_dispatch_launches (dispatch_id, launch_idempotency_key, delivery_mode, state, session_id, workspace_id, provider_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch, updated_at_ms)
VALUES ('workflow_dispatches.dispatch_id.5', 'workflow:workflow_dispatches.dispatch_id.5', 'durable_inbox', 'active', 'workflow_dispatch_launches.session_id', 'workspaces.workspace_id', 'workflow_dispatch_launches.provider_id', 'workflow_dispatch_launches.runner_principal', 'workflow_dispatch_launches.runner_instance', 'workflow_dispatch_launches.channel_epoch', 'workflow_dispatch_launches.host_instance_id', 'workflow_dispatch_launches.terminal_epoch', 1699999980000);

-- step 19 -> 20
INSERT INTO schedule_mutation_receipts (idempotency_key, request_digest, mutation_kind, schedule_id, result_json, recorded_at_ms)
VALUES ('schedule_mutation_receipts.idempotency_key', 'schedule_mutation_receipts.request_digest', 'put', 'schedule_mutation_receipts.schedule_id', '{"schemaVersion":1,"scheduleId":"morning-triage","revision":1,"name":"Morning triage","enabled":true,"expression":"0 9 * * 1-5","timezone":"Asia/Seoul","runTemplate":{"projectId":"dure","providerId":"codex","prompt":"triage ready work","model":"gpt-6-astra","effort":"xhigh","permissionMode":"default"},"createdAtMs":60000,"updatedAtMs":60000}', 1699999980000);
INSERT INTO schedules (schedule_id, schema_version, revision, name, enabled, expression, timezone, run_template_json, created_at_ms, updated_at_ms, deleted_at_ms)
VALUES ('schedules.schedule_id', 1, 1, 'schedules.name', 0, 'schedules.expression', 'schedules.timezone', '{"projectId":"dure","providerId":"codex","prompt":"triage ready work","permissionMode":"default"}', 1699999980000, 1699999980000, 1700000040000);
INSERT INTO schedule_occurrences (schedule_id, scheduled_for_ms, schema_version, schedule_revision, idempotency_key, run_template_json, state, created_at_ms, updated_at_ms)
VALUES ('schedules.schedule_id', 1699999980000, 1, 1, 'schedule_occurrences.idempotency_key', '{"projectId":"dure","providerId":"codex","prompt":"triage ready work","model":"gpt-6-astra","effort":"xhigh","permissionMode":"default"}', 'running', 1699999980000, 1699999980000);
INSERT INTO schedule_occurrences (schedule_id, scheduled_for_ms, schema_version, schedule_revision, idempotency_key, run_template_json, state, operation_id, error_code, created_at_ms, updated_at_ms)
VALUES ('schedules.schedule_id', 1700000040000, 1, 1, 'schedule_occurrences.idempotency_key.succeeded', '{"projectId":"dure","providerId":"codex","prompt":"triage ready work","model":"gpt-6-astra","effort":"xhigh","permissionMode":"default"}', 'succeeded', 'schedule_occurrences.operation_id', NULL, 1699999980000, 1699999980000);
INSERT INTO schedule_occurrences (schedule_id, scheduled_for_ms, schema_version, schedule_revision, idempotency_key, run_template_json, state, operation_id, error_code, created_at_ms, updated_at_ms)
VALUES ('schedules.schedule_id', 1700000100000, 1, 1, 'schedule_occurrences.idempotency_key.failed', '{"projectId":"dure","providerId":"codex","prompt":"triage ready work","model":"gpt-6-astra","effort":"xhigh","permissionMode":"default"}', 'failed', NULL, 'schedule_occurrences.error_code', 1699999980000, 1699999980000);

-- step 20 -> 21
-- sets schedules.admitted_through_ms = 1700000100000

-- step 21 -> 22
INSERT INTO provider_launch_defaults (singleton, schema_version, revision, defaults_json, fingerprint, updated_at_ms)
VALUES (1, 1, 1, '{"codex":{"permissionMode":"bypass_approvals"}}', 'provider_launch_defaults.fingerprint', 1699999980000);
INSERT INTO provider_launch_defaults_put_receipts (idempotency_key, request_json, receipt_json)
VALUES ('provider_launch_defaults_put_receipts.idempotency_key', '{"schemaVersion":2,"idempotencyKey":"turn-on","expectedRevision":0,"defaults":{"codex":{"permissionMode":"require_approvals","features":["experimental_code_mode"]}}}', '{"schemaVersion":2,"idempotencyKey":"turn-on","expectedRevision":0,"disposition":"created","document":{"schemaVersion":2,"revision":1,"defaults":{"codex":{"permissionMode":"require_approvals","features":["experimental_code_mode"]}},"fingerprint":"sha256:9f8c9cf046cab4e75ec7a82052d0ae0348b3ea3eaae63485fe668174629c2dd0"},"updatedAtMs":10}');

-- step 22 -> 23
INSERT INTO agent_interaction_sessions (interaction_session_id, schema_version, agent_id, provider_id, execution_profile_json, runtime_generation, provider_epoch, timeline_epoch, binding_revision, history_complete, created_at_ms, updated_at_ms, provider_conversation_ref)
VALUES ('agent_interaction_sessions.interaction_session_id', 1, 'agents.agent_id', 'agent_interaction_sessions.provider_id', '{"kind":"credential_reference","reference_id":"account-work","credential_generation":"credential-v1"}', 'agent_interaction_sessions.runtime_generation', 'agent_interaction_sessions.provider_epoch', 'agent_interaction_sessions.timeline_epoch', 1, 0, 1699999980000, 1699999980000, 'agent_interaction_sessions.provider_conversation_ref');
INSERT INTO agent_pending_answer_effects (idempotency_key, interaction_session_id, request_id, runtime_generation, provider_epoch, intent_json, request_json, state, updated_at_ms, provider_receipt_json)
VALUES ('agent_pending_answer_effects.idempotency_key', 'agent_interaction_sessions.interaction_session_id', 'agent_pending_answer_effects.request_id', 'agent_pending_answer_effects.runtime_generation', 'agent_pending_answer_effects.provider_epoch', '{"schemaVersion":1,"interactionSessionId":"interaction-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"requestId":"permission-1","clientMessageId":"input-person","idempotencyKey":"person-answer","answer":{"decision":"deny"},"requestedAtMs":130}', '{"interactionSessionId":"interaction-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"request":{"requestId":"permission-1","kind":"permission","turnId":"person","clientMessageId":"input-person","payload":{"input":{"command":"touch qa-file"},"toolName":"Bash"},"createdAtMs":125}}', 'prepared', 1699999980000, '{"clientMessageId":"client-message-1","kind":"permission","outcome":"allow","requestId":"permission-1"}');
INSERT INTO agent_pending_requests (interaction_session_id, request_id, runtime_generation, provider_epoch, kind, client_message_id, payload_json, origin_provider_sequence, state, created_at_ms, updated_at_ms, turn_id, outcome_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_pending_requests.request_id', 'agent_pending_requests.runtime_generation', 'agent_pending_requests.provider_epoch', 'permission', 'agent_pending_requests.client_message_id', '{"input":{"command":"touch qa-file"},"toolName":"Bash"}', 1, 'pending', 1699999980000, 1699999980000, 'agent_pending_requests.turn_id', '{"clientMessageId":"client-message-1","kind":"permission","outcome":"allow","requestId":"permission-1"}');
INSERT INTO agent_provider_gaps (interaction_session_id, runtime_generation, provider_epoch, requested_after_sequence, dropped_through_sequence, receipt_json, observed_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_provider_gaps.runtime_generation', 'agent_provider_gaps.provider_epoch', 1, 2, '{"providerCursor":{"runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"committedThroughSequence":3},"timelineCursor":{"epoch":"timeline-epoch-1","sequence":1},"duplicate":false,"timelineChanged":true,"pendingChanged":false,"liveTextChanged":false}', 1699999980000);
INSERT INTO agent_provider_streams (interaction_session_id, runtime_generation, provider_epoch, committed_through_sequence, pending_snapshot_through_sequence, retired_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_provider_streams.runtime_generation', 'agent_provider_streams.provider_epoch', 1, 1, 1700000040000);
INSERT INTO agent_timeline_live_text (interaction_session_id, stream_id, item_id, kind, text_value, provider_message_id, updated_at_ms, turn_id, client_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_live_text.stream_id', 'agent_timeline_live_text.item_id', 'assistant', 'agent_timeline_live_text.text_value', 'agent_timeline_live_text.provider_message_id', 1699999980000, 'agent_timeline_live_text.turn_id', 'agent_timeline_live_text.client_message_id');
INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms, turn_id, client_message_id, provider_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_rows.timeline_epoch', 1, 'agent_timeline_rows.item_id', '{"type":"pending_answer","idempotency_key":"person-answer","request":{"interactionSessionId":"interaction-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"request":{"requestId":"permission-1","kind":"question","turnId":"segment","clientMessageId":"input-segment","payload":{"input":{"command":"touch qa-file"},"toolName":"Bash"},"createdAtMs":125}},"answer":{"decision":"deny"}}', 1699999980000, 'agent_timeline_rows.turn_id', 'agent_timeline_rows.client_message_id', 'agent_timeline_rows.provider_message_id');
INSERT INTO agent_timeline_source_receipts (interaction_session_id, runtime_generation, provider_epoch, provider_sequence, event_fingerprint, receipt_json, recorded_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_source_receipts.runtime_generation', 'agent_timeline_source_receipts.provider_epoch', 1, 'agent_timeline_source_receipts.event_fingerprint', '{"providerCursor":{"runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"committedThroughSequence":2},"timelineCursor":{"epoch":"timeline-epoch-1","sequence":3},"duplicate":false,"timelineChanged":true,"pendingChanged":false,"liveTextChanged":true}', 1699999980000);
INSERT INTO agent_turn_effects (interaction_session_id, client_message_id, runtime_generation, provider_epoch, turn_id, intent_json, state, timeline_sequence, updated_at_ms, provider_receipt_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_turn_effects.client_message_id', 'agent_turn_effects.runtime_generation', 'agent_turn_effects.provider_epoch', 'agent_turn_effects.turn_id', '{"schemaVersion":1,"interactionSessionId":"interaction-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"turnId":"busy","clientMessageId":"input-busy","input":"Message busy","requestedAtMs":110}', 'prepared', 1, 1699999980000, '{"turn":"busy"}');

-- step 23 -> 24
INSERT INTO provider_credential_profiles (schema_version, provider_id, reference_id, profile_directory_name, credential_generation, profile_device, profile_inode)
VALUES (1, 'provider_credential_profiles.provider_id', 'provider_credential_profiles.reference_id', 'provider_credential_profiles.profile_directory_name', 'provider_credential_profiles.credential_generation', 'provider_credential_profiles.profile_device', 'provider_credential_profiles.profile_inode');

-- step 25 -> 26
INSERT INTO agent_runtime_selections (agent_id, schema_version, provider_id, interaction_profile, revision, selected_by_operation_id, selection_json, updated_at_ms)
VALUES ('agents.agent_id', 1, 'agent_runtime_selections.provider_id', 'native_cli', 2, 'agent_runtime_selections.selected_by_operation_id', '{"schemaVersion":1,"agentId":"agent-1","providerId":"claude","interactionProfile":"native_cli","executionProfile":{"kind":"credential_reference","reference_id":"credential.account-a","credential_generation":null},"permissionMode":"default","model":null,"revision":1,"selectedByOperationId":null,"updatedAtMs":100}', 1699999980000);
INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, created_at_ms, updated_at_ms)
VALUES ('agent_runtime_transitions.operation_id', 'agent_runtime_transitions.idempotency_key', 'agents.agent_id', 'admitted', 1, '{"schemaVersion":1,"intent":{"schemaVersion":1,"operationId":"move-project","idempotencyKey":"move-project-key","source":{"schemaVersion":1,"agentId":"agent-1","providerId":"claude","interactionProfile":"native_cli","executionProfile":{"kind":"credential_reference","reference_id":"account-work","credential_generation":"credential-v1"},"permissionMode":"default","model":null,"revision":1,"selectedByOperationId":null,"updatedAtMs":100},"sourceAuthority":{"interactionProfile":"native_cli","authority":{"schemaVersion":1,"binding":{"agentId":"agent-1","runtimeKindId":"runtime.hmux","sessionId":"session-1","providerConversationId":"conversation-1","credentialReferenceId":"account-work","bindingGeneration":1,"boundAtMs":90},"runtimeWorkspaceId":"workspace-1","runnerPrincipal":"runner-principal-1","runnerInstance":"runner-instance-1","channelEpoch":"1","hostInstanceId":"host-instance-1","terminalEpoch":"terminal-epoch-1","updatedAtMs":100}},"providerConversationRef":"conversation-1","targetInteractionProfile":"native_cli","targetExecutionProfile":{"kind":"credential_reference","reference_id":"account-work","credential_generation":"credential-v1"},"workspaceMove":{"sourceAgent":{"agentId":"agent-1","workspaceId":"workspace-1","providerId":"claude","displayName":"Claude","createdAtMs":30,"updatedAtMs":30},"sourceWorkspace":{"workspaceId":"workspace-1","projectId":"project-1","rootPath":"/workspace/project","baseCommitSha":null,"createdAtMs":20,"updatedAtMs":20},"sourceCheckout":{"claimId":"session-checkout-4ebee4697b611708633ddddeada62119f98c6a6ffc3024e0979a9a011e40ce55","identity":{"runtimeNamespace":"/runtime/one","owner":{"kind":"agent","agentId":"agent-1","registrationId":"session-checkout-4ebee4697b611708633ddddeada62119f98c6a6ffc3024e0979a9a011e40ce55"}},"workingDirectory":"/workspace/project","registration":null},"targetProject":{"projectId":"project-2","rootPath":"/workspace/other","displayName":"Other","createdAtMs":110,"updatedAtMs":110},"targetWorkspace":{"workspaceId":"workspace-2","projectId":"project-2","rootPath":"/workspace/other","baseCommitSha":null,"createdAtMs":110,"updatedAtMs":110},"registeredRootId":"root-2","observedRootId":"observed-root-2","registeredRepositoryId":"repository-2"},"requestedAtMs":110},"state":"committed","targetAuthority":{"interactionProfile":"native_cli","authority":{"schemaVersion":1,"binding":{"agentId":"agent-1","runtimeKindId":"runtime.hmux","sessionId":"runtime-native-44539c7199de40737e59c95b40cf5ef1","providerConversationId":"conversation-1","credentialReferenceId":"account-work","bindingGeneration":2,"boundAtMs":130},"runtimeWorkspaceId":"workspace-2","runnerPrincipal":"runner-principal-1","runnerInstance":"runner-instance-1","channelEpoch":"1","hostInstanceId":"host-2","terminalEpoch":"terminal-2","updatedAtMs":130}},"targetLaunchIdempotencyKey":"runtime-native-launch-44539c7199de40737e59c95b40cf5ef123673238844626d0a694ee9590fa148d","journalRevision":4,"createdAtMs":110,"updatedAtMs":140}', 1699999980000, 1699999980000);

-- step 26 -> 27
INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, removal_json, created_at_ms, updated_at_ms)
VALUES ('agent_runtime_closes.operation_id', 'agent_runtime_closes.idempotency_key', 'agents.agent_id', 'admitted', 1, '{"schemaVersion":1,"intent":{"schemaVersion":1,"operationId":"remove-failed-legacy","idempotencyKey":"remove-failed-legacy","source":{"schemaVersion":1,"agentId":"agent-1","providerId":"codex","interactionProfile":"structured_protocol","executionProfile":{"kind":"provider_default"},"permissionMode":"default","model":null,"revision":1,"selectedByOperationId":null,"updatedAtMs":100},"sourceAuthority":{"interactionProfile":"structured_protocol","binding":{"schemaVersion":1,"interactionSessionId":"interaction-1","agentId":"agent-1","providerId":"codex","executionProfile":{"kind":"provider_default"},"providerConversationRef":"thread-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"provider-1"},"timelineEpoch":"timeline-1","bindingRevision":1,"historyComplete":true,"createdAtMs":100,"updatedAtMs":100}},"stoppedTransition":{"operationId":"runtime-transition-1","journalRevision":3},"requestedAtMs":140},"state":"admitted","journalRevision":1,"createdAtMs":140,"updatedAtMs":140}', '{"schemaVersion":1,"plan":{"checkout":{"claimId":"session-checkout-a142bc016f6fc8ea082a7aeba9e47d1d01d139b1d228e89748696383f2905263","identity":{"runtimeNamespace":"/runtime/one","owner":{"kind":"agent","agentId":"agent-1","registrationId":"session-checkout-a142bc016f6fc8ea082a7aeba9e47d1d01d139b1d228e89748696383f2905263"}},"workingDirectory":"/workspace/project","registration":null},"managedRoots":[{"runtimeNamespace":"/runtime/one","owner":{"kind":"managed","workspaceId":"workspace-1","sessionId":"session-1","idempotencyKey":"create-worker"}}]},"completedAtMs":null}', 1699999980000, 1699999980000);

-- step 28 -> 29
-- sets agent_runtime_closes.removal_json = NULL
UPDATE agent_runtime_closes SET removal_json = '{"schemaVersion":1,"plan":{"checkout":{"claimId":"session-checkout-a142bc016f6fc8ea082a7aeba9e47d1d01d139b1d228e89748696383f2905263","identity":{"runtimeNamespace":"/runtime/one","owner":{"kind":"agent","agentId":"agent-1","registrationId":"session-checkout-a142bc016f6fc8ea082a7aeba9e47d1d01d139b1d228e89748696383f2905263"}},"workingDirectory":"/workspace/project","registration":null},"managedRoots":[{"runtimeNamespace":"/runtime/one","owner":{"kind":"managed","workspaceId":"workspace-1","sessionId":"session-1","idempotencyKey":"create-worker"}}]},"completedAtMs":null}';

-- step 30 -> 31
INSERT INTO agent_runtime_native_rehost_receipts (agent_id, schema_version, operation_id, selection_revision, source_session_id, source_workspace_id, source_runner_principal, source_runner_instance, source_channel_epoch, source_host_instance_id, source_terminal_epoch, session_id, workspace_id, launch_idempotency_key, committed_at_ms, provider_launch_reference)
VALUES ('agents.agent_id', 1, 'agent_runtime_native_rehost_receipts.operation_id', 2, 'agent_runtime_native_rehost_receipts.source_session_id', 'agent_runtime_native_rehost_receipts.source_workspace_id', 'agent_runtime_native_rehost_receipts.source_runner_principal', 'agent_runtime_native_rehost_receipts.source_runner_instance', 'agent_runtime_native_rehost_receipts.source_channel_epoch', 'agent_runtime_native_rehost_receipts.source_host_instance_id', 'agent_runtime_native_rehost_receipts.source_terminal_epoch', 'agent_runtime_native_rehost_receipts.session_id', 'agent_runtime_native_rehost_receipts.workspace_id', 'agent_runtime_native_rehost_receipts.launch_idempotency_key', 1699999980000, 'agent_runtime_native_rehost_receipts.provider_launch_reference');

-- step 31 -> 32
-- sets agent_spawn_events.agent_id = 'agent-spawn-1'

-- step 32 -> 33
INSERT INTO agent_dispatch_stops (operation_id, agent_id, spawn_operation_id, plan_token, state, journal_revision, runtime_selection_json, runtime_authority_json, owned_checkout_json, planned_at_ms, updated_at_ms)
VALUES ('agent_dispatch_stops.operation_id', 'agents.agent_id', 'agent_dispatch_stops.spawn_operation_id', 'agent_dispatch_stops.plan_token', 'planned', 1, '{"schemaVersion":1,"agentId":"agent-1","providerId":"codex","interactionProfile":"structured_protocol","executionProfile":{"kind":"provider_default"},"permissionMode":"default","model":null,"revision":1,"selectedByOperationId":null,"updatedAtMs":90}', '{"interactionProfile":"native_cli","authority":{"schemaVersion":1,"binding":{"agentId":"agent-1","runtimeKindId":"runtime.hmux","sessionId":"native-session-1","providerConversationId":"thread-1","credentialReferenceId":null,"bindingGeneration":1,"boundAtMs":105},"runtimeWorkspaceId":"native-workspace-1","runnerPrincipal":"runner-1","runnerInstance":"instance-1","channelEpoch":"1","hostInstanceId":"host-1","terminalEpoch":"terminal-1","updatedAtMs":105}}', '{"repositoryPath":"/repo","instance":{"schemaVersion":1,"canonicalPath":"/repo/.worktrees/agent-1","gitCommonDir":"/repo/.git","gitDir":"/repo/.git/worktrees/agent-1","instanceToken":"dwt1_0123456789abcdef0123456789abcdef"},"policy":"require_clean"}', 1699999980000, 1699999980000);
UPDATE workflow_dispatch_launches SET effective_launch_idempotency_key = 'workflow_dispatch_launches.effective_launch_idempotency_key'
WHERE dispatch_id = 'workflow_dispatches.dispatch_id';
INSERT INTO agent_dispatch_stops (operation_id, agent_id, spawn_operation_id, plan_token, state, journal_revision, runtime_selection_json, runtime_authority_json, owned_checkout_json, runtime_close_operation_id, terminal_workspace_receipt_json, planned_at_ms, authorized_at_ms, updated_at_ms)
VALUES ('agent_dispatch_stops.operation_id.succeeded', 'agents.agent_id', 'agent_dispatch_stops.spawn_operation_id', 'agent_dispatch_stops.plan_token.succeeded', 'succeeded', 3, '{"schemaVersion":1,"agentId":"agent-1","providerId":"codex","interactionProfile":"structured_protocol","executionProfile":{"kind":"provider_default"},"permissionMode":"default","model":null,"revision":1,"selectedByOperationId":null,"updatedAtMs":90}', '{"interactionProfile":"native_cli","authority":{"schemaVersion":1,"binding":{"agentId":"agent-1","runtimeKindId":"runtime.hmux","sessionId":"native-session-1","providerConversationId":"thread-1","credentialReferenceId":null,"bindingGeneration":1,"boundAtMs":105},"runtimeWorkspaceId":"native-workspace-1","runnerPrincipal":"runner-1","runnerInstance":"instance-1","channelEpoch":"1","hostInstanceId":"host-1","terminalEpoch":"terminal-1","updatedAtMs":105}}', '{"repositoryPath":"/repo","instance":{"schemaVersion":1,"canonicalPath":"/repo/.worktrees/agent-1","gitCommonDir":"/repo/.git","gitDir":"/repo/.git/worktrees/agent-1","instanceToken":"dwt1_0123456789abcdef0123456789abcdef"},"policy":"require_clean"}', 'agent_runtime_closes.operation_id', '{"schemaVersion":1,"outcome":"removed","instance":{"schemaVersion":1,"canonicalPath":"/repo/.worktrees/agent-1","gitCommonDir":"/repo/.git","gitDir":"/repo/.git/worktrees/agent-1","instanceToken":"dwt1_0123456789abcdef0123456789abcdef"}}', 1699999980000, 1700000040000, 1700000040000);

-- step 34 -> 35
-- drops agent_dispatch_stops.owned_checkout_json
-- sets agent_dispatch_stops.workspace_action_json = '{"workspaceDisposition":"remove_owned","ownedCheckout":{"repositoryPath":"/repo","instance":{"schemaVersion":1,"canonicalPath":"/repo/.worktrees/agent-1","gitCommonDir":"/repo/.git","gitDir":"/repo/.git/worktrees/agent-1","instanceToken":"dwt1_0123456789abcdef0123456789abcdef"},"policy":"require_clean"}}'

-- step 38 -> 39
-- sets schedule_occurrences.state = 'pending' where schedule_occurrences.state = 'running'
-- sets schedule_occurrences.state = 'started' where schedule_occurrences.state = 'succeeded'
UPDATE schedule_occurrences SET dispatch_id = 'workflow_dispatches.dispatch_id'
WHERE idempotency_key = 'schedule_occurrences.idempotency_key';

-- step 39 -> 40
INSERT INTO agent_runtime_transition_requests (idempotency_key, agent_id, fingerprint, outcome_json)
VALUES ('agent_runtime_transition_requests.idempotency_key', 'agents.agent_id', 'agent_runtime_transition_requests.fingerprint', '{"kind":"unchanged","selection":{"schemaVersion":1,"agentId":"agent-1","providerId":"claude","interactionProfile":"native_cli","executionProfile":{"kind":"credential_reference","reference_id":"account-work","credential_generation":"credential-v1"},"permissionMode":"default","model":null,"revision":1,"selectedByOperationId":null,"updatedAtMs":100},"authority":{"interactionProfile":"native_cli","authority":{"schemaVersion":1,"binding":{"agentId":"agent-1","runtimeKindId":"runtime.hmux","sessionId":"session-1","providerConversationId":"conversation-1","credentialReferenceId":"account-work","bindingGeneration":1,"boundAtMs":90},"runtimeWorkspaceId":"workspace-1","runnerPrincipal":"runner-principal-1","runnerInstance":"runner-instance-1","channelEpoch":"1","hostInstanceId":"host-instance-1","terminalEpoch":"terminal-epoch-1","updatedAtMs":100}}}');

-- step 40 -> 41
INSERT INTO workflow_action_effects (dispatch_id, operation_id, plan_sequence, report_dispatch_id)
VALUES ('workflow_dispatches.dispatch_id', 'spawn-1', 1, 'workflow_dispatches.dispatch_id');
INSERT INTO workflow_definition_receipts (idempotency_key, request_digest, result_json)
VALUES ('workflow_definition_receipts.idempotency_key', 'workflow_definition_receipts.request_digest', '{"schemaVersion":1,"workflowId":"daily-review","revision":2,"name":"Daily review","definition":{"schemaVersion":1,"nodes":[{"nodeId":"collect","name":"Collect changes","action":{"actionId":"command","version":1},"inputs":{"script":{"kind":"literal","value":"git diff"}}}],"edges":[]},"trigger":{"kind":"schedule","expression":"0 9 * * *","timezone":"Asia/Seoul"},"enabled":true,"activeVersion":1,"createdAtMs":100,"updatedAtMs":200}');
INSERT INTO workflow_definitions (workflow_id, revision, record_json)
VALUES ('workflow_definitions.workflow_id', 1, '{"schemaVersion":1,"workflowId":"daily-review","revision":2,"name":"Daily review","definition":{"schemaVersion":1,"nodes":[{"nodeId":"collect","name":"Collect changes","action":{"actionId":"command","version":1},"inputs":{"script":{"kind":"literal","value":"git diff"}}}],"edges":[]},"trigger":{"kind":"schedule","expression":"0 9 * * *","timezone":"Asia/Seoul"},"enabled":true,"activeVersion":1,"createdAtMs":100,"updatedAtMs":200}');
INSERT INTO workflow_run_events (run_id, revision, kind, observed_at_ms, dispatch_id)
VALUES ('workflow_runs.run_id', 1, 'workflow_run_events.kind', 1699999980000, 'workflow_dispatches.dispatch_id');
INSERT INTO workflow_versions (workflow_id, version, record_json)
VALUES ('workflow_definitions.workflow_id', 1, '{"schemaVersion":1,"workflowId":"daily-review","version":1,"sourceRevision":1,"name":"Daily review","definition":{"schemaVersion":1,"nodes":[{"nodeId":"collect","name":"Collect changes","action":{"actionId":"command","version":1},"inputs":{"script":{"kind":"literal","value":"git diff"}}}],"edges":[]},"trigger":{"kind":"schedule","expression":"0 9 * * *","timezone":"Asia/Seoul"},"digest":"408918e2869ab2c547598dc6bf40ef4a9f4902218b4150b5d83edd557c98870b","createdAtMs":200}');
INSERT INTO workflow_run_sources (run_id, workflow_id, workflow_version, idempotency_key, revision, settled, summary_json, record_json)
VALUES ('workflow_runs.run_id', 'workflow_definitions.workflow_id', 1, 'workflow_run_sources.idempotency_key', 1, 0, '{"schemaVersion":1,"runId":"run.468a96f31f89f462f871e722b170b385ecc4acba47b826bf4f9f64e3e5323c07","workflowId":"daily-review","workflowVersion":1,"sourceDigest":"bdf88d52c6e01b9a5cc337bc0944f8395a0747cb9a2b88b352e36ddfe17d0183","status":"completed","trigger":{"kind":"schedule","scheduledForMs":120000},"createdAtMs":120000,"updatedAtMs":1797750932904}', '{"schemaVersion":1,"runId":"run.a86dd6deb8d8c176eb77048289aebe93e67d262c0c47b0e30a07889563f7a062","workflowId":"daily-review","workflowVersion":1,"sourceDigest":"b1489899e2dd19510a4d2db2dc65a73a4e505abc59fcc2ec736560020cac90d3","revision":6,"trigger":{"kind":"manual"},"tasks":[{"taskId":"task.abc2546c6dde2278b7003fea3cce3b45c8164a571129eab3ba5e5709a10f98ef","nodeId":"collect","dispatchId":"dispatch.abc2546c6dde2278b7003fea3cce3b45c8164a571129eab3ba5e5709a10f98ef","action":{"actionId":"agent","version":1},"state":{"kind":"completed","inputs":{"projectId":"project-1","prompt":"Review the project and report the result.","providerId":"codex"},"outputs":{"resultMarkdown":"Actual agent report."},"completedAtMs":1797750934045,"effectRef":"spawn-1b752befb32607cd7d4ac2fa753319ad"}},{"taskId":"task.8f1918de270c207adf764181420413e87dce560c70d42e73deca52ea3aa9f5ae","nodeId":"report","dispatchId":"dispatch.8f1918de270c207adf764181420413e87dce560c70d42e73deca52ea3aa9f5ae","action":{"actionId":"command","version":1},"state":{"kind":"completed","inputs":{"directory":"/tmp/.tmputgKDb","script":"cat","stdin":"Actual agent report."},"outputs":{"directory":"/tmp/.tmputgKDb","exitCode":0,"stderr":"","stdout":"Actual agent report."},"completedAtMs":1797750934051}}],"createdAtMs":1797750932934,"updatedAtMs":1797750934051}');
INSERT INTO workflow_runs (run_id, contribution_id, created_at_ms, coordinator_kind, coordinator_ref)
VALUES ('workflow_runs.run_id.service', 'workflow_runs.contribution_id', 1699999980000, 'service', 'workflow_runs.coordinator_ref');

-- step 41 -> 42
INSERT INTO session_checkout_bindings (owner_id, registration_id, binding_json, admission, close_payload_json)
VALUES ('session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488', 'session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488', '{"claimId":"session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488","identity":{"runtimeNamespace":"/runtime/one","owner":{"kind":"managed","workspaceId":"workspace","sessionId":"excluded-7","idempotencyKey":"excluded-7"}},"workingDirectory":"/working/directory","registration":{"repositoryPath":"/project","instance":{"schemaVersion":1,"canonicalPath":"/working/directory","gitCommonDir":"/project/.git","gitDir":"/project/.git/worktrees/checkout","instanceToken":"other"}}}', 'open', '{"owner":{"idempotencyKey":"old-create","kind":"managed","sessionId":"old-session","workspaceId":"workspace-1"},"runtimeNamespace":"/runtime/one"}');

-- step 43 -> 44
UPDATE workflow_dispatch_launches SET prepared_launch_json = '{"runtimeKindId":"runtime.hmux","launchIdempotencyKey":"workflow:065fd187f2437028f88b04bb8b679f737ab0256b200f7b883e16de0b7742a955","sessionId":"workflow-065fd187f2437028f88b04bb8b679f73","workspaceId":"workspace-1","providerId":"codex","providerConversationRef":"conversation-1","permissionMode":"default","providerExecutable":"/fixture/provider","providerArguments":["--different-model"],"providerResume":{"arguments":["resume","{conversation}"],"launchReference":"credential-owner-reference"},"initialPrompt":"Initial task","workingDirectory":"/fixture/new-checkout","prelaunchCommand":"true"}';

-- step 44 -> 45
UPDATE agent_runtime_selections SET checkout_owner_id = 'session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488';
INSERT INTO agents (agent_id, workspace_id, provider_id, display_name, created_at_ms, updated_at_ms)
VALUES ('agents.agent_id.45', 'workspaces.workspace_id', 'agents.provider_id', 'agents.display_name', 1699999980000, 1699999980000);

-- step 45 -> 46
-- drops agent_runtime_selections.checkout_owner_id
-- sets agents.checkout_owner_id = 'session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488' where agent_runtime_selections.checkout_owner_id = 'session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488' and agent_runtime_selections.agent_id = agents.agent_id

-- step 46 -> 47
INSERT INTO agent_checkout_roots (origin_id, origin_json, registration_id)
VALUES ('agent_checkout_roots.origin_id', '{"runtimeNamespace":"/runtime/one","owner":{"kind":"managed","workspaceId":"workspace-1","sessionId":"session-1","idempotencyKey":"create-worker"}}', 'session-checkout-e9b681dc12495aac18e409bd88629f2065fd6c98019d463b992d2023cb24c488');

-- step 47 -> 48
INSERT INTO agent_goal_mutations (agent_id, idempotency_key, request_json, record_json)
VALUES ('agents.agent_id', 'agent_goal_mutations.idempotency_key', '{"schemaVersion":1,"agentId":"agent-1","expectedRevision":0,"idempotencyKey":"goal","objective":"Finish the team''s brief","status":"active","detail":null}', '{"schemaVersion":1,"agentId":"agent-1","revision":2,"objective":"Finish the team''s brief","status":"paused","detail":null,"activationCursor":{"epoch":"timeline-epoch-1","sequence":5},"createdAtMs":210,"updatedAtMs":229}');
INSERT INTO agent_goals (agent_id, record_json)
VALUES ('agents.agent_id', '{"schemaVersion":1,"agentId":"agent-1","revision":2,"objective":"Finish the team''s brief","status":"paused","detail":null,"activationCursor":{"epoch":"timeline-epoch-1","sequence":5},"createdAtMs":210,"updatedAtMs":229}');

-- step 48 -> 49
INSERT INTO agent_queued_turns (interaction_session_id, client_message_id, queued_sequence, record_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_queued_turns.client_message_id', 1, '{"intent":{"schemaVersion":1,"interactionSessionId":"interaction-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"turnId":"queued","clientMessageId":"input-queued","input":"Message queued","requestedAtMs":110},"state":"queued","timelineCursor":{"epoch":"timeline-epoch-1","sequence":3}}');

-- step 49 -> 50
INSERT INTO agent_recoveries (attempt_id, agent_id, record_json)
VALUES ('agent_recoveries.attempt_id', 'agents.agent_id', '{"schemaVersion":1,"attemptId":"recovery-04fee50b9388497a52adfcf6b52cae83f2a4c096f358662ef0d52eb2773ce687","source":{"schemaVersion":1,"interactionSessionId":"interaction-1","agentId":"agent-1","providerId":"provider.fake","executionProfile":{"kind":"credential_reference","reference_id":"credential.account-a","credential_generation":"credential-generation-7"},"providerConversationRef":"conversation-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"timelineEpoch":"timeline-epoch-1","bindingRevision":1,"historyComplete":true,"createdAtMs":100,"updatedAtMs":100},"sourceSelectionRevision":1,"failure":{"itemId":"failure-2","createdAtMs":202,"reason":"usage_limit","userInput":"Hello durable world"},"input":"Hello durable world","isGoalContinuation":false,"goalRevision":null,"policyRevision":1,"target":null,"unusableTargets":[{"schemaVersion":1,"providerId":"provider.fake","referenceId":"credential.account-b","credentialGeneration":"credential-generation-8"},{"schemaVersion":1,"providerId":"provider.fake","referenceId":"credential.account-c","credentialGeneration":"credential-generation-9"}],"resumeAtMs":152050,"continuation":{"intent":{"schemaVersion":1,"interactionSessionId":"interaction-1","runtime":{"runtimeGeneration":"runtime-1","providerEpoch":"query-1"},"turnId":"recovery-04fee50b9388497a52adfcf6b52cae83f2a4c096f358662ef0d52eb2773ce687","clientMessageId":"recovery-04fee50b9388497a52adfcf6b52cae83f2a4c096f358662ef0d52eb2773ce687","input":"Hello durable world","requestedAtMs":152050},"expectedCursor":{"epoch":"timeline-epoch-1","sequence":4}},"stopped":null,"createdAtMs":300}');
INSERT INTO provider_recovery_mutations (provider_id, idempotency_key, request_json, record_json)
VALUES ('provider_recovery_mutations.provider_id', 'provider_recovery_mutations.idempotency_key', '{"schemaVersion":1,"providerId":"provider.fake","expectedRevision":0,"idempotencyKey":"enable-recovery","enabled":true,"accounts":[{"profile":{"schemaVersion":1,"providerId":"provider.fake","referenceId":"credential.account-a","credentialGeneration":"credential-generation-7"},"name":"credential.account-a"}],"continueAfterReset":true}', '{"schemaVersion":1,"providerId":"provider.fake","revision":1,"enabled":true,"accounts":[{"profile":{"schemaVersion":1,"providerId":"provider.fake","referenceId":"credential.account-a","credentialGeneration":"credential-generation-7"},"name":"credential.account-a"}],"continueAfterReset":true,"activatedAtMs":100,"updatedAtMs":100}');
INSERT INTO provider_recovery_policies (provider_id, record_json)
VALUES ('provider_recovery_policies.provider_id', '{"schemaVersion":1,"providerId":"provider.fake","revision":1,"enabled":true,"accounts":[{"profile":{"schemaVersion":1,"providerId":"provider.fake","referenceId":"credential.account-a","credentialGeneration":"credential-generation-7"},"name":"credential.account-a"}],"continueAfterReset":true,"activatedAtMs":100,"updatedAtMs":100}');
INSERT INTO provider_recovery_usage (provider_id, reference_id, credential_generation, used_percent, observed_at_ms, reported_at_ms, signed_out_at_ms)
VALUES ('provider_recovery_usage.provider_id', 'provider_recovery_usage.reference_id', 'provider_recovery_usage.credential_generation', 'provider_recovery_usage.used_percent', 1700000040000, 1700000040000, 1700000040000);

-- step 50 -> 51
INSERT INTO provider_credential_profile_aliases (provider_id, reference_id, canonical_reference_id)
VALUES ('provider_credential_profiles.provider_id', 'provider_credential_profile_aliases.reference_id', 'provider_credential_profiles.reference_id');

-- step 53 -> 54
INSERT INTO work_claims (repository, holder, record_json)
VALUES ('work_claims.repository', 'work_claims.holder', '{"schemaVersion":1,"claim":{"repository":"/work/repo/.git","holder":"engine-1","sessionId":null,"workspaceId":null,"issue":"2","branch":null,"worktree":null,"paths":["src/**"],"note":null},"claimedAtMs":1,"updatedAtMs":1}');

-- step 54 -> 55
INSERT INTO child_result_policies (operation_id, record_json)
VALUES ('child_result_policies.operation_id', '{"schemaVersion":1,"operationId":"run-1","notify":"none","updatedAtMs":1}');

-- step 62 -> 63
INSERT INTO agent_manager_choices (agent_id, record_json)
VALUES ('agent_manager_choices.agent_id', '{"schemaVersion":1,"agentId":"agent-a","managerChoice":{"topLevel":true},"updatedAtMs":1}');

-- step 63 -> 64
INSERT INTO agent_recovery_pins (agent_id, pinned_at_ms)
VALUES ('agent_recovery_pins.agent_id', 1699999980000);

-- step 64 -> 65
INSERT INTO pull_request_events (sequence, event_id, run_operation_id, kind, occurred_at_ms, event_json)
VALUES (1, 'pull_request_events.event_id', 'pull_request_events.run_operation_id', 'pull_request_events.kind', 1699999980000, '{"schemaVersion":1,"eventId":"pr.opened:https://github.com/example/app/pull/12","kind":"pr.opened","evidence":"observed","pullRequest":{"repository":"example/app","number":12,"url":"https://github.com/example/app/pull/12","headBranch":"agent/fix"},"subject":{"agentId":"agent-1","run":"spawn-1"},"occurredAtMs":10,"observedAtMs":20}');

-- step 65 -> 66
INSERT INTO app_selected_accounts (app_channel, provider_id, reference_id)
VALUES ('app_selected_accounts.app_channel', 'app_selected_accounts.provider_id', 'app_selected_accounts.reference_id');

-- step 66 -> 67
UPDATE agent_recovery_pins SET pinned = 2;

-- step 67 -> 68
INSERT INTO client_outbox_clients (client_id, label, last_seen_at_ms)
VALUES ('client_outbox_clients.client_id', 'client_outbox_clients.label', 1699999980000);
INSERT INTO client_outbox_entries (entry_id, sequence, client_id, recipient_key, sender_agent_id, state, created_at_ms, expires_at_ms, settled_at_ms, record_json)
VALUES ('client_outbox_entries.entry_id', 1, 'client_outbox_entries.client_id', 'client_outbox_entries.recipient_key', 'client_outbox_entries.sender_agent_id', 'client_outbox_entries.state', 1699999980000, 1699999980000, 1700000040000, '{"schemaVersion":1,"entryId":"00000000000000000000000000000004","sequence":4,"clientId":"laptop-0123456789abcdef","recipient":{"relay":{"profileId":"gpu-box","agentId":"claude-1"}},"sender":{"agentId":"work-3","name":"work-3"},"content":{"kind":"message","text":"relay 4"},"createdAtMs":0,"expiresAtMs":604800000}');
INSERT INTO client_outbox_meta (singleton, epoch, next_sequence)
VALUES (1, 'client_outbox_meta.epoch', 1);

-- step 68 -> 69
INSERT INTO client_link_consents (profile_id, record_json)
VALUES ('client_link_consents.profile_id', '{"schemaVersion":1,"consentId":"00000000000000000000000000000000","profileId":"ci-box","destination":{"host":"build.example.test","port":22,"user":"runner","endpoint":"tcp 127.0.0.1:4681","backendId":"backend-1"},"hostKeyPin":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","scope":"any","grantedVia":"terminal","grantedAtMs":1,"mac":""}');
INSERT INTO client_link_prompt_pause (id, in_a_row, paused_until_ms)
VALUES (1, 1, 1699999980000);

-- step 69 -> 70
UPDATE agent_spawn_events SET launch_features_json = '["experimental_code_mode"]';
UPDATE provider_launch_defaults SET launch_features_json = '{"codex":["experimental_code_mode"]}';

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
VALUES ('child_result_notices.operation_id', 'agent_interaction_sessions.interaction_session_id', '{"schemaVersion":1,"operationId":"work-8","interactionSessionId":"interaction-1","heard":"turn_completed:work-8:1","heardTurn":"turn_completed:work-8:1","pending":null,"heardPart":{"marker":"turn_completed:work-8:1","outcome":"turn_completed","inputId":"child-results-2","agentId":"agent-work-8","name":"work-8","markdown":"Your child Run **work-8** finished a turn."},"updatedAtMs":1}');

-- step 74 -> 75
INSERT INTO client_link_relay_consents (from_profile_id, to_profile_id, record_json)
VALUES ('client_link_relay_consents.from_profile_id', 'client_link_relay_consents.to_profile_id', '{"schemaVersion":1,"consentId":"11111111111111111111111111111111","from":{"profileId":"ci-box","destination":{"host":"ci-box.example.test","port":22,"user":"runner","endpoint":"tcp 127.0.0.1:4681","backendId":"backend-ci-box"},"hostKeyPin":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"to":{"profileId":"gpu-box","destination":{"host":"gpu-box.example.test","port":22,"user":"runner","endpoint":"tcp 127.0.0.1:4681","backendId":"backend-gpu-box"},"hostKeyPin":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"grantedVia":"terminal","grantedAtMs":1,"mac":""}');

-- step 76 -> 77
INSERT INTO agent_goal_pausers (agent_id, revision, paused_by)
VALUES ('agents.agent_id', 1, 'person');

-- step 77 -> 78
INSERT INTO agent_person_inputs (interaction_session_id, client_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_person_inputs.client_message_id');

-- step 79 -> 80
INSERT INTO remote_message_notices (interaction_session_id, client_message_id, record_json)
VALUES ('agent_interaction_sessions.interaction_session_id', 'remote_message_notices.client_message_id', '{"label":"an agent on build-box","remote":{"profileId":"build-box","agentId":"agent-remote-1","name":"claude-3"}}');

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

-- step 86 -> 87
UPDATE agent_runtime_closes SET resting_turn_json = '{"turn":"turn_completed:interaction-1:turn-3","heard_turn":"turn_completed:interaction-1:turn-2"}';

-- step 87 -> 88
INSERT INTO remote_servers (profile_id, server_id, destination_json, host_key_pin, recorded_at_ms)
VALUES ('remote_servers.profile_id', 'remote_servers.server_id', '{"host":"build.example.test","port":22,"user":"dev","endpoint":"unix /tmp/dure.sock","backendId":"dure-local"}', 'remote_servers.host_key_pin', 1699999980000);
INSERT INTO remote_manager_choices (server_id, agent_id, manager_agent_id, chosen_at_ms)
VALUES ('remote_manager_choices.server_id', 'remote_manager_choices.agent_id', 'remote_manager_choices.manager_agent_id', 1699999980000);

-- step 88 -> 89
UPDATE agents SET given_name = 'agents.given_name', named_by = 'person';

-- step 89 -> 90
-- The generated metadata is read from this typed lifecycle payload.
INSERT INTO agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, item_id, body_json, created_at_ms, turn_id, client_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_rows.timeline_epoch', 2, 'indexed-lifecycle', '{"type":"lifecycle","state":"turn_started","detail":null}', 1699999980001, 'indexed-turn', 'indexed-input');

-- step 90 -> 91
INSERT INTO held_agent_starts (operation_id, folder, prompt, held_at_ms)
VALUES ('held_agent_starts.operation_id', 'held_agent_starts.folder', 'held_agent_starts.prompt', 1699999980000);

-- step 91 -> 92
INSERT INTO agent_lifecycles (agent_id, mode, auto_remove_after_merge_ms, updated_at_ms)
VALUES ('agent_lifecycles.agent_id', 'ephemeral', 1800000, 1699999980000);

-- step 92 -> 93
INSERT INTO agent_start_names (agent_id, name, named_by)
VALUES ('agent_start_names.agent_id', 'agent_start_names.name', 'person');

-- step 95 -> 96
INSERT INTO agent_last_starts (agent_id, runtime_ref, cause, started_at_ms)
VALUES ('agent_last_starts.agent_id', 'agent_last_starts.runtime_ref', 'schedule', 1699999980000);

-- step 96 -> 97
INSERT INTO agent_runtime_at_rest_changes (agent_id, change_id, asked_revision, changes_account, account_id, changes_model, model, changes_effort, effort, shares_conversations, asked_at_ms, deadline_ms, cause, tries)
VALUES ('agent_runtime_at_rest_changes.agent_id', 'at-rest-5f2d0c1b9a7e4d3c8b6a5f4e3d2c1b0a9f8e7d6c5b4a39281706f5e4d3c2b1a0', 7, 1, 'account-home', 1, 'sonnet', 1, 'high', 1, 1699999980000, 1700003580000, 'deadline_passed', 2);
INSERT INTO agent_runtime_transition_requests (idempotency_key, agent_id, fingerprint, outcome_json)
VALUES ('at-rest-5f2d0c1b9a7e4d3c8b6a5f4e3d2c1b0a9f8e7d6c5b4a39281706f5e4d3c2b1a0', 'agents.agent_id', 'at-rest-fingerprint', '{"kind":"at_rest","change":{"agentId":"agents.agent_id","changeId":"at-rest-5f2d0c1b9a7e4d3c8b6a5f4e3d2c1b0a9f8e7d6c5b4a39281706f5e4d3c2b1a0","askedRevision":7,"choice":{"account":{"id":"account-home"},"model":{"id":"sonnet"},"effort":{"id":"high"}},"sharesConversations":true,"askedAtMs":1699999980000,"deadlineMs":1700003580000},"reasonCode":"agent_background_work"}');

-- step 97 -> 98
INSERT INTO agents_kept_awake (agent_id)
VALUES ('agents_kept_awake.agent_id');

-- step 98 -> 99
UPDATE agent_runtime_at_rest_changes SET interaction_profile = 'structured_protocol';
INSERT INTO agent_runtime_transition_requests (idempotency_key, agent_id, fingerprint, outcome_json)
VALUES ('at-rest-6a3e1d2c0b9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a3928170615', 'agents.agent_id', 'at-rest-chat-fingerprint', '{"kind":"at_rest","change":{"agentId":"agents.agent_id","changeId":"at-rest-6a3e1d2c0b9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a3928170615","askedRevision":7,"choice":{"interactionProfile":"structured_protocol"},"askedAtMs":1699999980000,"deadlineMs":1700003580000},"reasonCode":"agent_working"}');

-- step 101 -> 102
INSERT INTO agent_sent_inputs (interaction_session_id, client_message_id)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_sent_inputs.client_message_id');

-- step 105 -> 106
UPDATE schedule_occurrences SET progress_json = '{"kind":"blocked","reason":"no_turn","turn":0}'
WHERE idempotency_key = 'schedule_occurrences.idempotency_key.succeeded';
UPDATE schedules SET auto_pause_json = '{"reason":"no_turn","atMs":1699999980000}', progress_since_revision = 1
WHERE schedule_id = 'schedules.schedule_id';

-- step 107 -> 108
INSERT INTO agents_following_checks (agent_id) VALUES ('agents.agent_id');
INSERT INTO pull_request_deliveries (url, head_commit, agent_id, state, attempt, input_id)
VALUES ('https://github.com/example/app/pull/12', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'agents.agent_id', 'told', 1, 'pr-checks-235a003d50260fb65ac10a6f371948ab');

-- step 108 -> 109
UPDATE agent_runtime_at_rest_changes SET goes_on_from = 'terminal-1:attention-1';

-- step 109 -> 110
UPDATE agent_runtime_closes SET stopped_by_json = '{"agent":{"agentId":"agents.agent_id"}}';

-- step 110 -> 111
INSERT INTO agent_context_actions (agent_id, chat, terminal, input_id, active, asked_at_ms, record_json)
VALUES ('agent-1', 'chat-1', NULL, 'handover-1', 1, 100, '{"asked_at_ms":100,"progress_at_ms":100,"attempts":0,"waiting":false,"agent":"agent-1","revision":1,"conversation":"old-1","chat":"chat-1","terminal":null,"key":"handover-1","compact":false,"earlier":[],"step":"Waiting"}');
INSERT INTO agent_context_actions (agent_id, chat, terminal, input_id, active, asked_at_ms, record_json)
VALUES ('agent-2', NULL, 'terminal-2', 'handover-2', 1, 100, '{"asked_at_ms":100,"progress_at_ms":150,"attempts":0,"waiting":false,"agent":"agent-2","revision":2,"conversation":"old-2","chat":null,"terminal":"terminal-2","key":"handover-2","compact":false,"earlier":[],"step":{"Ready":"Message"}}');

-- step 111 -> 112
INSERT INTO child_result_terminal_deliveries (outcome_id, message_id)
VALUES ('message.child-result.144db6004b00fc44799fac1c61721c38', 'message.child-results.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa');

-- step 112 -> 113
INSERT INTO pull_request_review_starts (agent_id, since_ms) VALUES ('agents.agent_id', 1700000000000);

-- step 113 -> 114
INSERT INTO agent_hand_offs (agent_id, request_key, fingerprint, conversation_key, episode_start_ms, reserved_at_ms, reuse_id, recipient, summary, completed_at_ms, reporters_pending)
VALUES ('agent-1', 'split-1', 'brief-1', 'conversation-1', 50, 80, 'agent-2', 'agent-2', 'Review the tests', 100, 'agent-3');

-- step 114 -> 115
UPDATE agent_spawn_events SET started_by_agent = 1 WHERE sequence = 1;

-- step 115 -> 116
UPDATE agent_runtime_transition_requests SET restart_outcomes_json = '{"drop":[{"pid":42,"start_time":12,"stopped":"sleep"}]}' WHERE idempotency_key = 'at-rest-5f2d0c1b9a7e4d3c8b6a5f4e3d2c1b0a9f8e7d6c5b4a39281706f5e4d3c2b1a0';

-- step 117 -> 118
INSERT INTO pull_request_questions (slot, opening, head, request_id, revision, reader, state, review_json)
VALUES (1, 'pull_request_events.event_id', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 1, 'agent-2', 'not-yet', '{"author":"agent-1","number":12,"url":"https://github.com/example/app/pull/12","base":"main","asked":20,"backend":"work","reason":"Please check the release build.","answered":21,"previous":null,"proof":null}');
INSERT INTO pull_request_review_messages (id, slot, state, speaker, reason, delivery, attempts, due_ms)
VALUES (1, 1, 'not-yet', 'agent-2', 'Please check the release build.', 'retry', 1, 10);

-- step 118 -> 119
UPDATE work_claims SET proven_agent_id = 'agents.agent_id', proof_updated_at_ms = 1
WHERE repository = 'work_claims.repository' AND holder = 'work_claims.holder';

-- step 119 -> 120
INSERT INTO project_readers (project_id, reader, name, backend) VALUES ('example', 'agent-2', 'Finch', 'work');

-- step 120 -> 121
UPDATE agent_spawn_events SET start_folder = '/workspace/project/packages/app';
UPDATE agent_runtime_transitions SET start_folder = '/workspace/project/packages/app';

-- step 121 -> 122
INSERT INTO agent_start_queue (queue_id, idempotency_key, position, created_at_ms, updated_at_ms, request_json, wait_reason_json)
VALUES ('queue-1', 'run-queue-1', 1, 1699999980000, 1699999980000, '{"schemaVersion":1,"startBody":{"schemaVersion":1,"idempotencyKey":"run-queue-1","note":"Review auth","place":{"kind":"no_project"},"providerId":"claude","permissionOverride":"require_approvals"},"source":"desktop_or_cli","title":"Review auth"}', '{"kind":"computer_busy","workingAgents":4,"maxWorking":4}');
INSERT INTO agent_start_queue_settings (singleton, max_working, updated_at_ms)
VALUES (1, 4, 1699999980000);

-- step 122 -> 123
INSERT INTO agent_unfinished_dismissals (agent_id, episode, dismissed_at_ms)
VALUES ('agents.agent_id', 'rest:term:spawn-1:1', 1699999980000);

-- step 123 -> 124
INSERT INTO pull_request_review_messages (slot, state, speaker, answered_by)
VALUES (1, 'yes', 'agent-2', 'person');

-- step 124 -> 125
UPDATE work_claims SET other_issues_json = json_object(
    'primary', record_json, 'agent', proven_agent_id,
    'claims', json_array(json_set(record_json, '$.claim.issue', '3', '$.agentId', proven_agent_id)))
WHERE repository = 'work_claims.repository' AND holder = 'work_claims.holder';

-- step 125 -> 126
INSERT INTO agent_wake_policies (agent_id, batch_ms)
VALUES ('agent-1', 600000);

-- step 126 -> 127
INSERT INTO schedules (schedule_id, schema_version, revision, name, enabled, expression, timezone, run_template_json, created_at_ms, updated_at_ms, removal_pause_revision)
VALUES ('paused-by-removal', 1, 2, 'Review', 0, '0 9 * * *', 'UTC', '{"projectId":"dure","providerId":"codex","prompt":"Review"}', 1699999980000, 1700000040000, 2);

-- step 127 -> 128
INSERT INTO agent_runtime_at_rest_changes (agent_id, change_id, asked_revision, changes_account, changes_model, changes_effort, shares_conversations, asked_at_ms, deadline_ms, move_to_json)
VALUES ('agent-that-moves', 'at-rest-7b4f2e3d1c0a9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a39281706', 7, 0, 0, 0, 0, 1699999980000, 1700003580000, '{"providerId":"codex","account":{"id":"account-codex"}}');
INSERT INTO agent_runtime_transition_requests (idempotency_key, agent_id, fingerprint, outcome_json)
VALUES ('at-rest-7b4f2e3d1c0a9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a39281706', 'agents.agent_id', 'at-rest-move-fingerprint', '{"kind":"at_rest","change":{"agentId":"agents.agent_id","changeId":"at-rest-7b4f2e3d1c0a9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a39281706","askedRevision":7,"choice":{"moveTo":{"providerId":"codex","account":{"id":"account-codex"}}},"askedAtMs":1699999980000,"deadlineMs":1700003580000},"reasonCode":"agent_working"}');

-- step 128 -> 129
INSERT INTO agent_notice_parents (agent_id, parent_id, active, last_question)
VALUES ('agent-worker', 'agent-lead', 0, 'input_required:terminal:1:request-1');
UPDATE agent_hand_offs SET workers_json = '["agent-4"]' WHERE agent_id = 'agent-1';
INSERT INTO child_result_terminal_deliveries (outcome_id, message_id, operation_id, part_json, generation, waiting)
VALUES ('message.child-result.abc', 'message.child-result.abc.1', 'run-1', '{"run":"run-1","outcome_id":"message.child-result.abc","marker":"turn_completed:1","name":"Scout","outcome":"turn_completed","title":"Scout finished","markdown":"Scout finished a turn."}', 1, 1);

-- step 129 -> 130
INSERT INTO work_levels (singleton, document_json)
VALUES (1, '{"schemaVersion":1,"revision":1,"levelRevisions":{"easy":0,"medium":0,"hard":1},"levels":{"hard":[{"providerId":"fixture","model":"sample","effort":{"kind":"fixed","value":"high"}}]}}');

-- step 130 -> 131
INSERT INTO agent_spawn_work_levels (operation_id, plan_sequence, selection_json)
VALUES ('spawn-1', 1, '{"request":{"kind":"hard"},"levelRevision":1,"effortReason":"fixed"}');

-- step 131 -> 132
INSERT INTO agent_history_index (interaction_session_id, timeline_epoch, sequence, is_boundary, turn_at_ms)
VALUES ('agent_interaction_sessions.interaction_session_id', 'agent_timeline_rows.timeline_epoch', 2, 0, 1699999980001);

-- step 132 -> 133
INSERT INTO client_outbox_clients (client_id, label, last_seen_at_ms, accepts_json)
VALUES ('client-outbox-accepts-133', 'this computer 0123', 1699999980000, '["message","child_result","relay","recipient_words"]');

-- step 133 -> 134
INSERT INTO resource_reservations (reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms, note, session_id, owner_created, created_at_ms, updated_at_ms)
VALUES ('res-sample-1', 'staging-db', 'worker-1', 'agents.agent_id', 1700000000000, 1700000900000, 'sample reservation', 'session-1', 1, 1700000000000, 1700000000000);
INSERT INTO resource_blackouts (blackout_id, resource, days_mask, start_minute_utc, end_minute_utc, override_min_precedence, label, created_at_ms, updated_at_ms)
VALUES ('blk-sample-1', 'staging-db', 0, 860, 904, 100, 'daily quiet window', 1700000000000, 1700000000000);
INSERT INTO resource_precedence (resource, holder, precedence, note, updated_at_ms)
VALUES ('staging-db', 'release-bot', 100, 'release priority', 1700000000000);

-- step 134 -> 135
INSERT INTO agent_scope_revisions (agent_id, revision, record_json)
VALUES ('agents.agent_id', 1, '{"schemaVersion":1,"agentId":"agents.agent_id","revision":1,"objective":"Own area triage","mayDecide":["Split work into slices"],"mustNotDo":["Merge without green checks"],"ownerQuotes":[{"text":"You own triage for this area","context":"owner chat","recordedAtMs":1699999980000}],"changeNote":"Initial scope","createdAtMs":1699999980000,"updatedAtMs":1699999980000}');
INSERT INTO agent_scope_mutations (agent_id, idempotency_key, request_json, revision)
VALUES ('agents.agent_id', 'agent_scope_mutations.idempotency_key', '{"schemaVersion":1,"agentId":"agents.agent_id","expectedRevision":0,"idempotencyKey":"agent_scope_mutations.idempotency_key","objective":"Own area triage","mayDecide":["Split work into slices"],"mustNotDo":["Merge without green checks"],"ownerQuotes":[{"text":"You own triage for this area","context":"owner chat"}],"changeNote":"Initial scope"}', 1);

-- step 135 -> 136
INSERT INTO commitments (commitment_id, owner, owner_agent_id, counterpart, counterpart_kind, counterpart_agent_id, text, due_at_ms, status, note, idempotency_key, created_at_ms, updated_at_ms, closed_at_ms, woken_for_due_at_ms, woken_at_ms, wake_outcome, last_compaction_stop_ms)
VALUES ('owe-0123456789', 'scout', 'agent-1', 'lead', 'agent', 'agent-2', 'Report release checks', 1700003600000, 'done', 'Sent after CI queue', 'owe-idem-136', 1699999980000, 1700000040000, 1700003660000, 1700003600000, 1700003601000, 'sent', 1700000100000);

-- step 136 -> 137
INSERT INTO agent_cloud_inputs (interaction_session_id, client_message_id, base_commit, checked_digest, omitted)
VALUES ('agent_interaction_sessions.interaction_session_id', 'cloud-input-137', '0000000000000000000000000000000000000000', zeroblob(32), 2);
