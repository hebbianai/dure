-- Sample rows for the steps in store-steps.sql (#2774), written right after
-- each step. The store's tests build the store each older version held from
-- the steps and these rows, open it with this build and read every row back.
-- Under a step, `-- sets` and `-- drops` lines say what it does to rows from
-- before it; CONTRIBUTING.md (Store changes) has their form and the rules.
-- A section that is on main never changes: `pnpm store:check` refuses an
-- edit. A new step adds its own section.

-- step 0 -> 1
INSERT INTO audit (seq, form, previous_hash, hash, at_ms, principal, caller, for_whom, action, resource_kind, resource_id, device, home, denied)
VALUES (1, 'audit.form', 'audit.previous_hash', 'audit.hash', 1699999980000, 'audit.principal', 'audit.caller', '["prn-zoe","prn-mina"]', 'audit.action', 'audit.resource_kind', 'audit.resource_id', 'audit.device', 'audit.home', 'audit.denied');
INSERT INTO counter (kind, principal, conversation, window_start_ms, count)
VALUES ('counter.kind', 'counter.principal', 'counter.conversation', 1699999980000, 1);
INSERT INTO followed_thread (conversation, root, principal, following)
VALUES ('followed_thread.conversation', 1, 'followed_thread.principal', 0);
INSERT INTO log (seq, at_ms, happened)
VALUES (1, 1699999980000, '{"what":"edited","conversation":"abc-bots","seq":3}');
INSERT INTO mention (principal, conversation, seq)
VALUES ('mention.principal', 'mention.conversation', 1);
INSERT INTO organization (one, id, kind, person)
VALUES (1, 'organization.id', 'team', 'organization.person');
INSERT INTO principal (id, kind, standing, owner, expires_at_ms)
VALUES ('principal.id', 'principal.kind', 'active', 'principal.id', 1700000040000);
INSERT INTO read_mark (principal, conversation, seq)
VALUES ('read_mark.principal', 'read_mark.conversation', 1);
INSERT INTO relation (written, id, organization_id, principal, role, object_kind, object_id, condition)
VALUES (1, 'relation.id', 'organization.id', 'principal.id', 'relation.role', 'relation.object_kind', 'relation.object_id', '{"devices":["dev-theo"]}');
INSERT INTO relation (written, id, organization_id, set_kind, set_id, set_role, role, object_kind, object_id, condition)
VALUES (2, 'relation.id.set', 'organization.id', 'relation.set_kind', 'relation.set_id', 'relation.set_role', 'relation.role', 'relation.object_kind', 'relation.object_id', '{"devices":["dev-theo"]}');
INSERT INTO set_limit (kind, principal, conversation, max, window_ms)
VALUES ('set_limit.kind', 'set_limit.principal', 'set_limit.conversation', 1, 1700000040000);
INSERT INTO conversation (id, organization_id, kind, visibility, last_seq, purged_through, name, party, other_party)
VALUES ('conversation.id', 'organization.id', 'channel', 'open', 1, 1, 'conversation.name', 'conversation.party', 'conversation.other_party');
INSERT INTO conversation_request (principal, client_id, conversation)
VALUES ('conversation_request.principal', 'conversation_request.client_id', 'conversation.id');
INSERT INTO device (id, principal, standing, expires_at_ms)
VALUES ('device.id', 'principal.id', 'active', 1700000040000);
INSERT INTO message (conversation, seq, id, author, on_behalf_of, body, mentions, client_id, created_at_ms, replies, not_delivered, reactions, thread_root, edited_at_ms, deleted_at_ms)
VALUES ('conversation.id', 1, 'message.id', 'principal.id', '["prn-zoe","prn-mina"]', 'message.body', '["prn-eve"]', 'message.client_id', 1699999980000, 1, '[{"agent":"prn-bot","limit":"conversation.agent_run","untilMs":1700000000005}]', '[{"emoji":"👍","by":["prn-zoe"]}]', 1, 1700000040000, 1700000040000);

-- step 1 -> 2
INSERT INTO invite (id, key, maker, expires_at_ms, statement, hellos, cancelled, attempt_commitment, attempt_principal, attempt_device)
VALUES ('principal.id', 'd234076210de29fc9252a47e2b0b12803da41df5b8bb089ca9f0a9c09d9a0c73', 'invite.maker', 1699999980000, '{"by":"prn-mina","key":"3434343434343434343434343434343434343434343434343434343434343421","role":"organization.member","conversations":["cnv-general"],"expiresAtMs":1700000001000,"signature":"07070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707"}', 1, 0, '0303030303030303030303030303030303030303030303030303030303030303', 'invite.attempt_principal', 'invite.attempt_device');
INSERT INTO membership (seq, entry, hash)
VALUES (1, '{"seq":4,"prev":"0303030303030303030303030303030303030303030303030303030303030303","entry":"member","by":"prn-mina","principal":"prn-ada","personKey":"0505050505050505050505050505050505050505050505050505050505050521","role":"organization.owner","handle":"ada","displayName":"ADA","signature":"07070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707"}', 'c5e2acb2c6879ed1f4bab396cdfb565ed8b6b1a5a1a31cedaba5744d9e9aea17');
INSERT INTO person (id, key, handle, display_name, role, came, join_commitment, join_answer, join_random, join_left_out, gone, gone_seq, join_invite, join_request)
VALUES ('principal.id', '3499b2c777e100d0270b341a135599cd06e715d4768251dccf93e1ca3fd5f392', 'person.handle', 'person.display_name', 'person.role', 1, '0303030303030303030303030303030303030303030303030303030303030303', '{"by":"prn-mina","device":{"principal":"prn-mina","device":"mdev-mina","deviceKey":"6565656565656565656565656565656565656565656565656565656565656521","deviceKind":"desktop","keystoreClass":"os_bound","signature":"07070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707"},"random":"0505050505050505050505050505050505050505050505050505050505050505","signature":"09090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909"}', '0404040404040404040404040404040404040404040404040404040404040404', '["cnv-ops"]', 'removed', 1, 'person.join_invite', '{"principal":"prn-theo","device":"mdev-theo","personKey":"0202020202020202020202020202020202020202020202020202020202020221","deviceKey":"6666666666666666666666666666666666666666666666666666666666666621","displayName":"prn-theo","deviceKind":"desktop","keystoreClass":"os_bound","signature":"07070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707"}');
INSERT INTO superseded (number, sender, entry, hash)
VALUES (1, 'superseded.sender', '{"seq":4,"prev":"0303030303030303030303030303030303030303030303030303030303030303","entry":"member","by":"prn-mina","principal":"prn-ada","personKey":"0505050505050505050505050505050505050505050505050505050505050521","role":"organization.owner","handle":"ada","displayName":"ADA","signature":"07070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707070707"}', '0101010101010101010101010101010101010101010101010101010101010101');
UPDATE device SET keystore = 'device.keystore';
UPDATE device SET key = '11cbf89a82c5c66efa4f9a50e0380fb730e0444aa7b150dfa3598ecb66e03f9f';
UPDATE device SET kind = 'device.kind';
UPDATE device SET added_at_ms = 1700000040000;
UPDATE device SET certificate = '{"principal":"prn-eve","device":"dev-eve","deviceKey":"6cdcea23cbae078ed1bbdd4ff80de91757651a85ccd8102407653892a005d42e","deviceKind":"desktop","keystoreClass":"os_bound","signature":"2279f0c9836d4528798902e88b2848183636bef1b46478aaf5f186f7b5bf264e49bc750b8879a6c8610ee1685570320655ca4ed546ffbcb98a55472dd72df21c"}';
UPDATE device SET uses = 1;
UPDATE organization SET name = 'organization.name';
UPDATE organization SET root = 'organization.root';

-- step 2 -> 3
UPDATE message SET device = 'message.device';
UPDATE message SET sent_at_ms = 1700000040000;
UPDATE message SET signed = '{"log":{"seq":5,"hash":"c5e2acb2c6879ed1f4bab396cdfb565ed8b6b1a5a1a31cedaba5744d9e9aea17"},"signature":{"by":"dev-eve","revision":3,"editedAtMs":1700002347137,"value":"88f19d33551c0b165ddae2fe09afd181a660096f5604ddbc7758ba6227613de46b061dafab45dff5b436ab074638b46bb49b9719b94e9776b12c29688a4896e3"}}';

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
VALUES (1, 'delivery.id', 'delivery.home', 'delivery.agent', 'principal.id', 'conversation.id', 1, 1, '{"author":"prn-cd571fa67df41f7c418f42cfd209c805","kind":"person","requester":"prn-cd571fa67df41f7c418f42cfd209c805","through":[]}', 'delivery.body', 'pending', 1699999980000);
INSERT INTO delivery (written, id, home, agent, principal, conversation, seq, thread, sender, body, state, created_at_ms)
VALUES (2, 'delivery.id.taken', 'delivery.home', 'delivery.agent', 'principal.id', 'conversation.id', 2, 1, '{"author":"prn-cd571fa67df41f7c418f42cfd209c805","kind":"person","requester":"prn-cd571fa67df41f7c418f42cfd209c805","through":[]}', 'delivery.body', 'taken', 1699999980000);

-- step 10 -> 11
-- sets delivery.body = '' where delivery.state = 'taken'

-- step 11 -> 12
INSERT INTO home_held (written, agent, kind, item, held)
VALUES (1, 'home_held.agent', 'home_held.kind', 'home_held.item', '{"held":"team","organization":"org-harbor","delivery":{"id":"dlv-other","home":"home-mina","agent":"lead","principal":"prn-5dee4dd60ff8d0ba9900fe91e90e0dcf","conversation":"cnv-af5570f5a1810b7af78caf4bc70a660f","seq":2,"thread":1,"sender":{"author":"prn-75752012413ce14970bc56b7c8fcc267","kind":"person","requester":"prn-75752012413ce14970bc56b7c8fcc267","through":[]},"body":"and the docs","state":"pending","createdAtMs":1700000000000}}');
INSERT INTO home_seen (kind, item, dropped)
VALUES ('home_seen.kind', 'home_seen.item', 1);
INSERT INTO home_turn (agent, turn, busy)
VALUES ('home_turn.agent', '{"state":"claimed","origin":{"from":"team","organization":"org-harbor","requester":"prn-a91b69f50a9fd153e8521183a4d75777","through":[],"byOwner":true,"conversation":"cnv-af5570f5a1810b7af78caf4bc70a660f","thread":1,"delivery":"dlv-5924513516a5993435ec4a240610304a"},"gone":true}', 0);

-- step 12 -> 13
-- sets conversation.last_at_ms = 1699999980000
INSERT INTO upload (id, conversation, uploader, member, client_id, name, media_type, bytes, sha256, created_at_ms, attached_to, position, seen_at_ms, made_room_at_ms)
VALUES ('upload.id', 'conversation.id', 'principal.id', 'principal.id', 'upload.client_id', 'upload.name', 'upload.media_type', 1, 'upload.sha256', 1699999980000, 1, 1, 1700000040000, 1700000040000);
UPDATE delivery SET reason = 'delivery.reason';
INSERT INTO home_agent_name (agent, name)
VALUES ('home_agent_name.agent', 'home_agent_name.name');
UPDATE message SET ask = '{"response":{"kind":"select","options":[{"id":"o1","label":"Keep the old tokens","descriptionMarkdown":"needs a migration"},{"id":"o2","label":"Start fresh"}],"minSelections":1,"maxSelections":1},"state":"answered","settledBy":1,"settledAtMs":1700000040000,"otherwise":"Start fresh","byMs":1700000040000}';
UPDATE message SET answers = '{"seq":1,"value":{"kind":"select","optionIds":["o2"]}}';
INSERT INTO open_ask (conversation, seq, author, by_ms)
VALUES ('conversation.id', 1, 'principal.id', 1700000040000);

-- step 14 -> 15
INSERT INTO decision (number, project, question, answer, asked_by, decided_at_ms, conversation, seq)
VALUES (2, 'decision.project', 'decision.question', 'decision.answer', 'principal.id', 1700000040000, 'conversation.id', 1);
UPDATE organization SET decided = 2;
UPDATE message SET ask = '{"response":{"kind":"select","options":[{"id":"o1","label":"Keep the old tokens"},{"id":"o2","label":"Start fresh"}],"minSelections":1,"maxSelections":1},"permission":true,"project":"/work/harbor/.git","state":"answered","settledBy":1,"settledAtMs":1700000040000}';

-- step 15 -> 16
UPDATE message SET secret_used_at_ms = 1700000045000 WHERE conversation = 'conversation.id' AND seq = 1;

-- step 16 -> 17
UPDATE message SET secret_offer = '{"label":"Publishing","source":"computer"}' WHERE conversation = 'conversation.id' AND seq = 1;

-- step 17 -> 18
UPDATE message SET secret_wait = '{"deadlineMs":1700000080000,"end":"used","endedAtMs":1700000045000}' WHERE conversation = 'conversation.id' AND seq = 1;

-- step 18 -> 19
UPDATE message SET replaces = '{"seq":1,"first":1,"earlier":1}' WHERE conversation = 'conversation.id' AND seq = 1;
UPDATE message SET replaced_by = 2 WHERE conversation = 'conversation.id' AND seq = 1;

-- step 19 -> 20
UPDATE delivery SET message_update = '{"after":1,"retracted":false}';

-- step 20 -> 21
UPDATE message SET person_origin = 'app' WHERE conversation = 'conversation.id' AND seq = 1;
INSERT INTO quote (id, conversation, seq, created_by, created_at_ms)
VALUES ('quo-0123456789abcdef0123456789abcdef', 'conversation.id', 1, 'principal.id', 1700000040000);
