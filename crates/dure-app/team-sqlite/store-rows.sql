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

-- step 0 -> 1
INSERT INTO audit (seq, form, previous_hash, hash, at_ms, principal, caller, for_whom, action, resource_kind, resource_id, device, home, denied)
VALUES (1, 'audit.form', 'audit.previous_hash', 'audit.hash', 1699999980000, 'audit.principal', 'audit.caller', 'audit.for_whom', 'audit.action', 'audit.resource_kind', 'audit.resource_id', 'audit.device', 'audit.home', 'audit.denied');
INSERT INTO counter (kind, principal, conversation, window_start_ms, count)
VALUES ('counter.kind', 'counter.principal', 'counter.conversation', 1699999980000, 1);
INSERT INTO followed_thread (conversation, root, principal, following)
VALUES ('followed_thread.conversation', 1, 'followed_thread.principal', 0);
INSERT INTO log (seq, at_ms, happened)
VALUES (1, 1699999980000, 'log.happened');
INSERT INTO mention (principal, conversation, seq)
VALUES ('mention.principal', 'mention.conversation', 1);
INSERT INTO organization (one, id, kind, person)
VALUES (1, 'organization.id', 'organization.kind', 'organization.person');
INSERT INTO principal (id, kind, standing, owner, expires_at_ms)
VALUES ('principal.id', 'principal.kind', 'principal.standing', 'principal.id', 1700000040000);
INSERT INTO read_mark (principal, conversation, seq)
VALUES ('read_mark.principal', 'read_mark.conversation', 1);
INSERT INTO relation (written, id, organization_id, principal, role, object_kind, object_id, condition)
VALUES (1, 'relation.id', 'organization.id', 'principal.id', 'relation.role', 'relation.object_kind', 'relation.object_id', 'relation.condition');
INSERT INTO relation (written, id, organization_id, set_kind, set_id, set_role, role, object_kind, object_id, condition)
VALUES (2, 'relation.id.set', 'organization.id', 'relation.set_kind', 'relation.set_id', 'relation.set_role', 'relation.role', 'relation.object_kind', 'relation.object_id', 'relation.condition');
INSERT INTO set_limit (kind, principal, conversation, max, window_ms)
VALUES ('set_limit.kind', 'set_limit.principal', 'set_limit.conversation', 1, 1700000040000);
INSERT INTO conversation (id, organization_id, kind, visibility, last_seq, purged_through, name, party, other_party)
VALUES ('conversation.id', 'organization.id', 'conversation.kind', 'conversation.visibility', 1, 1, 'conversation.name', 'conversation.party', 'conversation.other_party');
INSERT INTO conversation_request (principal, client_id, conversation)
VALUES ('conversation_request.principal', 'conversation_request.client_id', 'conversation.id');
INSERT INTO device (id, principal, standing, expires_at_ms)
VALUES ('device.id', 'principal.id', 'device.standing', 1700000040000);
INSERT INTO message (conversation, seq, id, author, on_behalf_of, body, mentions, client_id, created_at_ms, replies, not_delivered, reactions, thread_root, edited_at_ms, deleted_at_ms)
VALUES ('conversation.id', 1, 'message.id', 'principal.id', 'message.on_behalf_of', 'message.body', 'message.mentions', 'message.client_id', 1699999980000, 1, 'message.not_delivered', 'message.reactions', 1, 1700000040000, 1700000040000);

-- step 1 -> 2
INSERT INTO invite (id, key, maker, expires_at_ms, statement, hellos, cancelled, attempt_commitment, attempt_principal, attempt_device)
VALUES ('principal.id', 'invite.key', 'invite.maker', 1699999980000, 'invite.statement', 1, 0, 'invite.attempt_commitment', 'invite.attempt_principal', 'invite.attempt_device');
INSERT INTO membership (seq, entry, hash)
VALUES (1, 'membership.entry', 'membership.hash');
INSERT INTO person (id, key, handle, display_name, role, came, join_commitment, join_answer, join_random, join_left_out, gone, gone_seq, join_invite, join_request)
VALUES ('principal.id', 'person.key', 'person.handle', 'person.display_name', 'person.role', 1, 'person.join_commitment', 'person.join_answer', 'person.join_random', 'person.join_left_out', 'removed', 1, 'person.join_invite', 'person.join_request');
INSERT INTO superseded (number, sender, entry, hash)
VALUES (1, 'superseded.sender', 'superseded.entry', 'superseded.hash');
UPDATE device SET keystore = 'device.keystore';
UPDATE device SET key = 'device.key';
UPDATE device SET kind = 'device.kind';
UPDATE device SET added_at_ms = 1700000040000;
UPDATE device SET certificate = 'device.certificate';
UPDATE device SET uses = 1;
UPDATE organization SET name = 'organization.name';
UPDATE organization SET root = 'organization.root';

-- step 2 -> 3
UPDATE message SET device = 'message.device';
UPDATE message SET sent_at_ms = 1700000040000;
UPDATE message SET signed = 'message.signed';

-- step 3 -> 4
-- sets conversation.name_looks = 'conversation.narne'
UPDATE conversation SET name_looks = 'conversation.name_looks';

-- step 6 -> 7
UPDATE organization SET frozen = 1;

-- step 7 -> 8
UPDATE audit SET about = 'audit.about';

-- step 8 -> 9
-- sets organization.freeze = 1 where organization.frozen = 1
UPDATE organization SET freeze = 1;

-- step 9 -> 10
INSERT INTO agent (principal, home, agent)
VALUES ('principal.id', 'agent.home', 'agent.agent');
INSERT INTO agent_manager (agent, position, manager)
VALUES ('principal.id', 1, 'principal.id');
INSERT INTO delivery (written, id, home, agent, principal, conversation, seq, thread, sender, body, state, created_at_ms)
VALUES (1, 'delivery.id', 'delivery.home', 'delivery.agent', 'principal.id', 'conversation.id', 1, 1, 'delivery.sender', 'delivery.body', 'delivery.state', 1699999980000);

-- step 10 -> 11
-- sets delivery.body = ''

-- step 11 -> 12
INSERT INTO home_held (written, agent, kind, item, held)
VALUES (1, 'home_held.agent', 'home_held.kind', 'home_held.item', 'home_held.held');
INSERT INTO home_seen (kind, item, dropped)
VALUES ('home_seen.kind', 'home_seen.item', 1);
INSERT INTO home_turn (agent, turn, busy)
VALUES ('home_turn.agent', 'home_turn.turn', 0);
