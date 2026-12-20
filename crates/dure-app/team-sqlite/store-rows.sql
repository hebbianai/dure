-- Sample rows for the steps in store-steps.sql (#2774): a row in every
-- table, written right after the step that makes the table. The store's
-- tests build the store each older version held from the steps and these
-- rows, open it with this build and read every row back as it was. Under a
-- step, `-- sets table.column = value` is what the step writes into rows
-- from before it, and `-- drops table` or `-- drops table.column` what it
-- takes away. A section that is on main never changes: `pnpm store:check`
-- refuses an edit. A new step adds its own section.

-- step 0 -> 1
INSERT INTO audit (seq, form, previous_hash, hash, at_ms, principal, caller, for_whom, action, resource_kind, resource_id)
VALUES (1, 'audit.form', 'audit.previous_hash', 'audit.hash', 1699999980000, 'audit.principal', 'audit.caller', 'audit.for_whom', 'audit.action', 'audit.resource_kind', 'audit.resource_id');
INSERT INTO counter (kind, principal, conversation, window_start_ms, count)
VALUES ('counter.kind', 'counter.principal', 'counter.conversation', 1699999980000, 1);
INSERT INTO followed_thread (conversation, root, principal, following)
VALUES ('followed_thread.conversation', 1, 'followed_thread.principal', 0);
INSERT INTO log (seq, at_ms, happened)
VALUES (1, 1699999980000, 'log.happened');
INSERT INTO mention (principal, conversation, seq)
VALUES ('mention.principal', 'mention.conversation', 1);
INSERT INTO organization (one, id, kind)
VALUES (1, 'organization.id', 'organization.kind');
INSERT INTO principal (id, kind, standing)
VALUES ('principal.id', 'principal.kind', 'principal.standing');
INSERT INTO read_mark (principal, conversation, seq)
VALUES ('read_mark.principal', 'read_mark.conversation', 1);
INSERT INTO relation (written, id, organization_id, principal, role, object_kind, object_id, condition)
VALUES (1, 'relation.id', 'organization.id', 'principal.id', 'relation.role', 'relation.object_kind', 'relation.object_id', 'relation.condition');
INSERT INTO set_limit (kind, principal, conversation, max)
VALUES ('set_limit.kind', 'set_limit.principal', 'set_limit.conversation', 1);
INSERT INTO conversation (id, organization_id, kind, visibility, last_seq, purged_through)
VALUES ('conversation.id', 'organization.id', 'conversation.kind', 'conversation.visibility', 1, 1);
INSERT INTO conversation_request (principal, client_id, conversation)
VALUES ('conversation_request.principal', 'conversation_request.client_id', 'conversation.id');
INSERT INTO device (id, principal, standing)
VALUES ('device.id', 'principal.id', 'device.standing');
INSERT INTO message (conversation, seq, id, author, on_behalf_of, body, mentions, client_id, created_at_ms, replies, not_delivered, reactions)
VALUES ('conversation.id', 1, 'message.id', 'principal.id', 'message.on_behalf_of', 'message.body', 'message.mentions', 'message.client_id', 1699999980000, 1, 'message.not_delivered', 'message.reactions');

-- step 1 -> 2
INSERT INTO invite (id, key, maker, expires_at_ms, statement, hellos, cancelled)
VALUES ('principal.id', 'invite.key', 'invite.maker', 1699999980000, 'invite.statement', 1, 0);
INSERT INTO membership (seq, entry, hash)
VALUES (1, 'membership.entry', 'membership.hash');
INSERT INTO person (id, key, handle, display_name, role)
VALUES ('principal.id', 'person.key', 'person.handle', 'person.display_name', 'person.role');
INSERT INTO superseded (number, sender, entry, hash)
VALUES (1, 'superseded.sender', 'superseded.entry', 'superseded.hash');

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
VALUES ('home_seen.kind', 'home_seen.item', 0);
INSERT INTO home_turn (agent, turn, busy)
VALUES ('home_turn.agent', 'home_turn.turn', 0);
