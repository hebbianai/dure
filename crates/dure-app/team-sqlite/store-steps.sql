-- The steps that take this store from one version to the next, oldest
-- first, each with the SQL it runs on a store that every step before it
-- made. The store's tests fail while this file differs from the code,
-- and `pnpm store:write` writes it. A step that is on main never changes:
-- `pnpm store:check` compares this file with main's, numbers new steps
-- and says which need the lead.

-- step 0 -> 1
-- One organization. Times are milliseconds since 1970. A list is a JSON
-- array where it is only ever read with its row.

CREATE TABLE organization (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    person TEXT
) STRICT;

CREATE TABLE principal (
    id TEXT NOT NULL PRIMARY KEY,
    kind TEXT NOT NULL,
    standing TEXT NOT NULL,
    owner TEXT REFERENCES principal (id),
    expires_at_ms INTEGER
) STRICT, WITHOUT ROWID;

CREATE TABLE device (
    id TEXT NOT NULL PRIMARY KEY,
    principal TEXT NOT NULL REFERENCES principal (id),
    standing TEXT NOT NULL,
    expires_at_ms INTEGER
) STRICT, WITHOUT ROWID;

CREATE INDEX device_in_use ON device (principal) WHERE standing = 'active';

-- A row's subject is one principal, or everyone who holds `set_role` on the
-- object (`set_kind`, `set_id`). `written` keeps the order rows were added.
CREATE TABLE relation (
    written INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    organization_id TEXT NOT NULL REFERENCES organization (id),
    principal TEXT REFERENCES principal (id),
    set_kind TEXT,
    set_id TEXT,
    set_role TEXT,
    role TEXT NOT NULL,
    object_kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    condition TEXT NOT NULL,
    CHECK ((principal IS NULL) = (set_kind IS NOT NULL)),
    CHECK ((set_kind IS NULL) = (set_id IS NULL) AND (set_kind IS NULL) = (set_role IS NULL))
) STRICT;

-- By what a row is on, by who has it, and by the set it is for: what each
-- gives someone is found without passing over what it gives others.
CREATE INDEX relation_on_object ON relation (object_kind, object_id, principal);
CREATE INDEX relation_of_principal ON relation (principal, object_kind, object_id, role)
    WHERE principal IS NOT NULL;
CREATE INDEX relation_of_set
    ON relation (set_kind, set_id, set_role, object_kind, role, object_id)
    WHERE set_kind IS NOT NULL;

CREATE TABLE conversation (
    id TEXT NOT NULL PRIMARY KEY,
    organization_id TEXT NOT NULL REFERENCES organization (id),
    kind TEXT NOT NULL,
    visibility TEXT NOT NULL,
    name TEXT UNIQUE,
    party TEXT,
    other_party TEXT,
    last_seq INTEGER NOT NULL,
    purged_through INTEGER NOT NULL,
    UNIQUE (party, other_party),
    CHECK ((party IS NULL) = (other_party IS NULL))
) STRICT, WITHOUT ROWID;

-- The conversation each creator's request made. A request is written before
-- the conversation it names, so the reference is checked when both are. That
-- check looks for requests by conversation.
CREATE TABLE conversation_request (
    principal TEXT NOT NULL,
    client_id TEXT NOT NULL,
    conversation TEXT NOT NULL REFERENCES conversation (id) DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (principal, client_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX request_of_conversation ON conversation_request (conversation);

CREATE TABLE message (
    conversation TEXT NOT NULL REFERENCES conversation (id),
    seq INTEGER NOT NULL CHECK (seq > 0),
    id TEXT NOT NULL UNIQUE,
    thread_root INTEGER,
    author TEXT NOT NULL REFERENCES principal (id),
    on_behalf_of TEXT NOT NULL,
    body TEXT NOT NULL,
    mentions TEXT NOT NULL,
    client_id TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    edited_at_ms INTEGER,
    deleted_at_ms INTEGER,
    replies INTEGER NOT NULL,
    not_delivered TEXT NOT NULL,
    reactions TEXT NOT NULL,
    UNIQUE (conversation, seq),
    UNIQUE (author, client_id)
) STRICT;

CREATE INDEX message_in_thread ON message (conversation, thread_root, seq);

-- Who a message that is still there names, for counting.
CREATE TABLE mention (
    principal TEXT NOT NULL,
    conversation TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (principal, conversation, seq)
) STRICT, WITHOUT ROWID;

CREATE TABLE read_mark (
    principal TEXT NOT NULL,
    conversation TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (principal, conversation)
) STRICT, WITHOUT ROWID;

-- Whether a principal follows a thread, once that was said.
CREATE TABLE followed_thread (
    conversation TEXT NOT NULL,
    root INTEGER NOT NULL,
    principal TEXT NOT NULL,
    following INTEGER NOT NULL CHECK (following IN (0, 1)),
    PRIMARY KEY (conversation, root, principal)
) STRICT, WITHOUT ROWID;

-- A limit is set for one principal, one conversation, or with neither, for
-- the organization. A counter counts for either or both. An id is never
-- empty, so '' is "none" in both keys.
CREATE TABLE set_limit (
    kind TEXT NOT NULL,
    principal TEXT NOT NULL,
    conversation TEXT NOT NULL,
    max INTEGER NOT NULL,
    window_ms INTEGER,
    PRIMARY KEY (kind, principal, conversation)
) STRICT, WITHOUT ROWID;

CREATE TABLE counter (
    kind TEXT NOT NULL,
    principal TEXT NOT NULL,
    conversation TEXT NOT NULL,
    window_start_ms INTEGER NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (kind, principal, conversation)
) STRICT, WITHOUT ROWID;

-- What happened, for watchers. Only the newest entries are kept.
CREATE TABLE log (
    seq INTEGER PRIMARY KEY,
    at_ms INTEGER NOT NULL,
    happened TEXT NOT NULL
) STRICT;

CREATE TABLE audit (
    seq INTEGER PRIMARY KEY,
    form TEXT NOT NULL,
    previous_hash TEXT NOT NULL,
    hash TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    principal TEXT NOT NULL,
    caller TEXT NOT NULL,
    device TEXT,
    home TEXT,
    for_whom TEXT NOT NULL,
    action TEXT NOT NULL,
    resource_kind TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    denied TEXT
) STRICT;

CREATE INDEX audit_of_act ON audit (principal, action, resource_id, at_ms);
CREATE INDEX audit_of_denial ON audit (caller, at_ms) WHERE denied IS NOT NULL;

-- step 1 -> 2
-- The people of a team organization, its membership log and its invites
-- (#1402). A signed document is kept as the JSON it travels as.

-- What the organization was founded as: its name and who made it. An
-- organization stored with no more than its kind has neither.
ALTER TABLE organization ADD COLUMN name TEXT;
ALTER TABLE organization ADD COLUMN root TEXT;

-- Where a device keeps its keys, as it declared. A device recorded before
-- this was kept counts as the least trusted kind.
ALTER TABLE device ADD COLUMN keystore TEXT NOT NULL DEFAULT 'unknown';
-- A device of a person on record. A device the policy knows of only by its
-- standing has none of these.
ALTER TABLE device ADD COLUMN key TEXT;
ALTER TABLE device ADD COLUMN kind TEXT;
ALTER TABLE device ADD COLUMN added_at_ms INTEGER;
ALTER TABLE device ADD COLUMN certificate TEXT;
-- How many hellos verified under the device's key (D0 3.2). It only rises,
-- and a new or returned device begins at zero.
ALTER TABLE device ADD COLUMN uses INTEGER NOT NULL DEFAULT 0;

-- On a host that went back to an older copy, two members' devices may name
-- one key, so a device's key is not unique.
CREATE INDEX device_by_key ON device (key, id) WHERE key IS NOT NULL;

-- Someone who never came is forgotten whole. What refers to a principal is
-- found by them, and not by reading every row of its kind.
CREATE INDEX device_of_principal ON device (principal);
-- That index also finds a person's devices in use, so the partial one the
-- first version kept for it goes.
DROP INDEX device_in_use;
CREATE INDEX principal_by_owner ON principal (owner);

-- Someone who is in the organization, was, or waits to be. A person's key
-- is theirs alone.
CREATE TABLE person (
    id TEXT NOT NULL PRIMARY KEY REFERENCES principal (id),
    key TEXT NOT NULL UNIQUE,
    handle TEXT NOT NULL,
    display_name TEXT NOT NULL,
    role TEXT NOT NULL,
    came INTEGER,
    gone TEXT CHECK (gone IN ('removed', 'left')),
    gone_seq INTEGER,
    -- How they asked to join, while there is a join.
    join_invite TEXT,
    join_commitment TEXT,
    join_request TEXT,
    join_answer TEXT,
    join_random TEXT,
    join_left_out TEXT,
    CHECK ((gone IS NULL) = (gone_seq IS NULL)),
    CHECK ((join_invite IS NULL) = (join_request IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX person_by_handle ON person (handle, id);
CREATE INDEX person_waiting ON person (id) WHERE came IS NULL;
CREATE INDEX person_owning ON person (role, id) WHERE came IS NOT NULL AND gone IS NULL;

-- The membership log, in its order.
CREATE TABLE membership (
    seq INTEGER PRIMARY KEY CHECK (seq > 0),
    entry TEXT NOT NULL,
    hash TEXT NOT NULL
) STRICT;

-- Entries kept beside the membership log, in the order they came. Nothing
-- they say holds here.
CREATE TABLE superseded (
    number INTEGER PRIMARY KEY,
    sender TEXT NOT NULL,
    entry TEXT NOT NULL,
    hash TEXT NOT NULL
) STRICT;

CREATE INDEX superseded_by_hash ON superseded (hash);
CREATE INDEX superseded_by_sender ON superseded (sender);

-- An invitation for one person, which is a principal too, under the same
-- id. Its key is its own. Who made it and when it ends are what its
-- statement says, kept beside it to be asked.
CREATE TABLE invite (
    id TEXT NOT NULL PRIMARY KEY REFERENCES principal (id),
    key TEXT NOT NULL UNIQUE,
    maker TEXT NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    statement TEXT NOT NULL,
    hellos INTEGER NOT NULL,
    cancelled INTEGER NOT NULL CHECK (cancelled IN (0, 1)),
    attempt_commitment TEXT,
    attempt_principal TEXT,
    attempt_device TEXT,
    CHECK ((attempt_commitment IS NULL) = (attempt_principal IS NULL)
        AND (attempt_commitment IS NULL) = (attempt_device IS NULL))
) STRICT, WITHOUT ROWID;

-- What may still be used, by when it ends. An invite that met its ten
-- hellos (MAX_INVITE_HELLOS) is spent, and out of it too.
CREATE INDEX invite_open ON invite (expires_at_ms)
    WHERE attempt_commitment IS NULL AND cancelled = 0 AND hellos < 10;

-- step 2 -> 3
-- What its author signed of a message (D0 8.2): the device that posted it, the
-- author's clock and the signature on it as it now stands. A message stored
-- before this, an agent's, and one in a personal organization have none.
ALTER TABLE message ADD COLUMN device TEXT;
-- Both as the JSON they travel as. The time is the author's own number, of any
-- size, and is kept as they signed it.
ALTER TABLE message ADD COLUMN sent_at_ms TEXT;
ALTER TABLE message ADD COLUMN signed TEXT;

-- step 3 -> 4
-- What a channel's name looks like (UTS 39 skeleton, the core's `looks_like`),
-- so that no two look the same. `looks_like` is a function of this store's
-- connection; a direct conversation has no name and none of it.
ALTER TABLE conversation ADD COLUMN name_looks TEXT;
UPDATE conversation SET name_looks = looks_like(name) WHERE name IS NOT NULL;
-- Not unique: a file from before may hold two that look the same, and opens all
-- the same. The rules refuse a third.
CREATE INDEX conversation_by_looks ON conversation (name_looks);

-- step 4 -> 5
-- A channel's name is one channel's only among what someone sees (contract D0
-- 11): two private channels may share one, and an open channel the name of a
-- private one its maker is not in. So the name is no longer unique, which SQLite
-- changes only by making the table again. Its references from requests and
-- messages are checked once all steps are done.
CREATE TABLE conversation_again (
    id TEXT NOT NULL PRIMARY KEY,
    organization_id TEXT NOT NULL REFERENCES organization (id),
    kind TEXT NOT NULL,
    visibility TEXT NOT NULL,
    name TEXT,
    party TEXT,
    other_party TEXT,
    last_seq INTEGER NOT NULL,
    purged_through INTEGER NOT NULL,
    name_looks TEXT,
    UNIQUE (party, other_party),
    CHECK ((party IS NULL) = (other_party IS NULL))
) STRICT, WITHOUT ROWID;

INSERT INTO conversation_again (id, organization_id, kind, visibility, name, party,
                                other_party, last_seq, purged_through, name_looks)
SELECT id, organization_id, kind, visibility, name, party, other_party, last_seq,
       purged_through, name_looks
FROM conversation;

DROP TABLE conversation;
ALTER TABLE conversation_again RENAME TO conversation;

-- The channels that look like a name, in the order of their ids.
CREATE INDEX conversation_by_looks ON conversation (name_looks);

-- step 5 -> 6
-- What a channel's name looks like is compared on the channel found by its key,
-- from the rows of whoever asks: an index of looks would tell, by how far a
-- miss reads, of the looks of channels kept from them. No statement uses it.
DROP INDEX conversation_by_looks;

-- step 6 -> 7
-- Whether its host froze the organization (D0 6): one mark on its one row.
-- A file from before holds an organization that was never frozen.
ALTER TABLE organization ADD COLUMN frozen INTEGER NOT NULL DEFAULT 0 CHECK (frozen IN (0, 1));

-- step 7 -> 8
-- Whom an audit entry is about, when that is someone besides who asked: an
-- entry of the audit's second form. Entries from before name nobody.
ALTER TABLE audit ADD COLUMN about TEXT;

-- step 8 -> 9
-- The number of the newest freeze of the organization (D0 6), which an
-- unfreeze answers: 0 while its host never froze it. One that was frozen
-- before is frozen as its first freeze.
ALTER TABLE organization ADD COLUMN freeze INTEGER NOT NULL DEFAULT 0 CHECK (freeze >= 0);
UPDATE organization SET freeze = frozen;

-- step 9 -> 10
-- An organization's agents and the messages on their way to them (#2651).

-- An agent is a principal, whose owner and standing are kept with every
-- other's. Beside it: the backend it runs on and what that backend calls it.
CREATE TABLE agent (
    principal TEXT NOT NULL PRIMARY KEY REFERENCES principal (id),
    home TEXT NOT NULL,
    agent TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX agent_at_home ON agent (home, agent, principal);

-- The agents that manage an agent, nearest first, as its backend last said.
CREATE TABLE agent_manager (
    agent TEXT NOT NULL REFERENCES agent (principal),
    position INTEGER NOT NULL CHECK (position >= 0),
    manager TEXT NOT NULL REFERENCES agent (principal),
    PRIMARY KEY (agent, position)
) STRICT, WITHOUT ROWID;

-- One message on its way to one agent, as it was when it was posted.
-- `written` keeps the order they were made; the sender is the JSON it
-- travels as.
CREATE TABLE delivery (
    written INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    home TEXT NOT NULL,
    agent TEXT NOT NULL,
    principal TEXT NOT NULL REFERENCES agent (principal),
    conversation TEXT NOT NULL REFERENCES conversation (id),
    seq INTEGER NOT NULL,
    thread INTEGER NOT NULL,
    sender TEXT NOT NULL,
    body TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
) STRICT;

-- What waits to be sent to a backend, oldest first, and to one agent.
CREATE INDEX delivery_pending ON delivery (home, written) WHERE state = 'pending';
CREATE INDEX delivery_queued ON delivery (principal) WHERE state = 'pending';
-- The deliveries made of one message, whose copy of its text goes with it.
CREATE INDEX delivery_of_message ON delivery (conversation, seq);

-- step 10 -> 11
-- One agent stands once in an organization (#2651): a second principal for
-- the agent a backend calls by one name would have one mention wake it
-- twice. The rules find the principal an agent has before they make one,
-- standing or not; the index keeps that so in the file too. A home is one
-- person's backend, so no owner of its agents is left out by it.
DROP INDEX agent_at_home;
CREATE UNIQUE INDEX agent_at_home ON agent (home, agent);

-- Settled deliveries keep no copy of their message's text: one written by
-- a build before this took it only when the message went.
UPDATE delivery SET body = '' WHERE state <> 'pending';

-- step 11 -> 12
-- This backend as the home of the agents in its personal workspace (#2651):
-- what the home rules keep of each agent, beside the host's records in the
-- same file. A hold, its seen mark and the host's settle are then one
-- transaction: a backend that stops before it is written gets the delivery
-- again, and one that stops after has it on disk.

-- Where each agent is between turns, as the core's JSON of it. An agent
-- with no row is idle, last under its owner's own authority. `busy` while
-- a turn runs or is claimed: what waits for an agent waits only behind
-- such a turn, so these are the agents whose turns this backend follows.
CREATE TABLE home_turn (
    agent TEXT NOT NULL PRIMARY KEY,
    turn TEXT NOT NULL,
    busy INTEGER NOT NULL CHECK (busy IN (0, 1))
) STRICT, WITHOUT ROWID;

CREATE INDEX home_turn_busy ON home_turn (busy, agent);

-- What waits for an agent's turn to end, oldest first. It is the home's own
-- copy: the host keeps none once it is told the delivery is held, and a
-- delete takes this one's text as it takes the message's.
CREATE TABLE home_held (
    written INTEGER PRIMARY KEY,
    agent TEXT NOT NULL,
    kind TEXT NOT NULL,
    item TEXT NOT NULL,
    held TEXT NOT NULL,
    UNIQUE (kind, item)
) STRICT;

CREATE INDEX home_held_of_agent ON home_held (agent, written);

-- Everything this home received, whatever became of it, so receiving it
-- again does nothing; `dropped` once it waited and was let go unread. It
-- stays as long as the deliveries do.
CREATE TABLE home_seen (
    kind TEXT NOT NULL,
    item TEXT NOT NULL,
    dropped INTEGER NOT NULL DEFAULT 0 CHECK (dropped IN (0, 1)),
    PRIMARY KEY (kind, item)
) STRICT, WITHOUT ROWID;

-- step 12 -> 13
-- What an agent says to its person is kept, with what it asks them, and so
-- are the files that go either way (#2651): one step, so that nothing moves
-- when files and questions come.

-- When each conversation's newest message was written, for listing the
-- person's direct conversations newest first. None while it has no message.
ALTER TABLE conversation ADD COLUMN last_at_ms INTEGER;

UPDATE conversation SET last_at_ms = (
    SELECT created_at_ms FROM message
    WHERE message.conversation = conversation.id AND message.seq = conversation.last_seq
);

CREATE INDEX conversation_newest ON conversation (kind, last_at_ms, id);

-- The files received for a conversation. Their bytes lie in the
-- organization's folder, one file each, named by the file's id; a row is
-- kept only once its bytes are, and deleting the message that carries it
-- takes both. `attached_to` and `position` place it in that message.
-- `seen_at_ms` is when the one it was for first had it: a file nobody has
-- seen is never removed to make room. `made_room_at_ms` is when its bytes
-- were removed to make room for newer ones; the row stays, so the message
-- still says what it carried. Its index by member finds a forgotten
-- principal's files, and later each member's total; the others come with
-- what reads them.
CREATE TABLE upload (
    id TEXT NOT NULL PRIMARY KEY,
    conversation TEXT NOT NULL REFERENCES conversation (id),
    uploader TEXT NOT NULL REFERENCES principal (id),
    member TEXT NOT NULL REFERENCES principal (id),
    client_id TEXT NOT NULL,
    name TEXT NOT NULL,
    media_type TEXT NOT NULL,
    bytes INTEGER NOT NULL CHECK (bytes >= 0),
    sha256 TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    attached_to INTEGER,
    position INTEGER,
    seen_at_ms INTEGER,
    made_room_at_ms INTEGER,
    UNIQUE (uploader, client_id),
    CHECK ((attached_to IS NULL) = (position IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX upload_of_member ON upload (member);

-- Why a delivery stopped after its message was written: the agent was
-- removed, or its inbox was full. None for one that went, or stopped as
-- the message was written.
ALTER TABLE delivery ADD COLUMN reason TEXT;

-- The name each agent of this backend was last known by here, so that its
-- conversation still says whose it is once the agent is gone.
CREATE TABLE home_agent_name (
    agent TEXT NOT NULL PRIMARY KEY,
    name TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- What an agent's message asks the person, and which message of the same
-- conversation a message answers: a question, or any other it replies to.
-- As the core checked them, in the shape of its answer, as `reactions` is
-- kept. None for a message that does neither.
ALTER TABLE message ADD COLUMN ask TEXT;
ALTER TABLE message ADD COLUMN answers TEXT;

-- The questions still open, one row each, until one is answered, withdrawn
-- (by its agent, by deleting its message, by retention or by removing the
-- agent) or passed. What waits for the person is read from here. `by_ms`
-- is when one that says what happens without an answer passes; its index
-- comes with what reads it.
CREATE TABLE open_ask (
    conversation TEXT NOT NULL,
    seq INTEGER NOT NULL,
    author TEXT NOT NULL,
    by_ms INTEGER,
    PRIMARY KEY (conversation, seq)
) STRICT, WITHOUT ROWID;

-- step 13 -> 14
-- Files go between the person and their agents (#2651): the rows of step
-- 13's `upload` are read now, so the indexes its readers need come here,
-- and nothing else changes.

-- A message's files, in their order, for the messages of a page.
CREATE INDEX upload_of_message ON upload (conversation, attached_to, position);

-- The files nobody attached, by conversation and oldest first: a sweep
-- finds the conversations that hold some, and drops those of each that
-- waited a day.
CREATE INDEX upload_unattached ON upload (conversation, created_at_ms) WHERE attached_to IS NULL;

-- step 14 -> 15
-- What the person decided for a project (#2846): the answer they gave on a
-- question's card, kept so that every agent of the project reads it before
-- it asks. Its words are copied: it outlives its message and its agent. A
-- removed one is deleted.
CREATE TABLE decision (
    number INTEGER PRIMARY KEY,
    project TEXT NOT NULL,
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    asked_by TEXT NOT NULL,
    decided_at_ms INTEGER NOT NULL,
    conversation TEXT NOT NULL,
    seq INTEGER NOT NULL,
    UNIQUE (conversation, seq)
) STRICT;

-- A project's decisions, oldest first.
CREATE INDEX decision_of_project ON decision (project, number);

-- The number the newest decision was given: 0 before the first. A number is
-- never given twice, also once its decision was removed, so that a newer
-- decision always has a higher one: an agent names the list it read by the
-- highest it saw.
ALTER TABLE organization ADD COLUMN decided INTEGER NOT NULL DEFAULT 0 CHECK (decided >= 0);

-- step 15 -> 16
-- Only the time a local card's approval was spent. Earlier cards have
-- no known release time. Nothing here is part of the shared message.
ALTER TABLE message ADD COLUMN secret_used_at_ms INTEGER;
CREATE INDEX used_secret_cards ON message (conversation, seq) WHERE secret_used_at_ms IS NOT NULL;

-- step 16 -> 17
-- Personal, local metadata only. The holder alone knows whether a value is waiting.
ALTER TABLE message ADD COLUMN secret_offer TEXT;

-- step 17 -> 18
-- Only the personal workspace keeps a deadline and its outcome.
ALTER TABLE message ADD COLUMN secret_wait TEXT;
CREATE INDEX waiting_secret_cards ON message (json_extract(secret_wait, '$.end'))
    WHERE secret_wait IS NOT NULL AND json_extract(secret_wait, '$.end') IS NULL;
CREATE INDEX untold_secret_cards ON message (json_extract(secret_wait, '$.told'), conversation, seq)
    WHERE json_extract(secret_wait, '$.told') = 0;

-- step 18 -> 19
-- An agent's message can be a newer version of one it sent before (#4573):
-- which one it replaces, and on that one, which message is its next version.
-- A message stored before this has neither.
ALTER TABLE message ADD COLUMN replaces TEXT;
ALTER TABLE message ADD COLUMN replaced_by INTEGER;

-- The versions of one message, in order.
CREATE INDEX message_version ON message (conversation, json_extract(replaces, '$.first'), seq)
    WHERE replaces IS NOT NULL;

-- The messages with a newer version, which nobody has left to read.
CREATE INDEX message_replaced ON message (conversation, seq) WHERE replaced_by IS NOT NULL;

-- step 19 -> 20
-- Original deliveries have no update. The host keeps the previous
-- delivery identity and the conversation position, never the old text.
ALTER TABLE delivery ADD COLUMN message_update TEXT;

-- step 20 -> 21
-- Verifiable single-message quote references and verified person-origin
-- recording (#5695). Only a person's message proved from its connection
-- (`app` or `phone`) may be quoted; older or unverified messages keep NULL.
ALTER TABLE message ADD COLUMN person_origin TEXT;

CREATE TABLE quote (
    id TEXT NOT NULL PRIMARY KEY,
    conversation TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    created_by TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (conversation, seq),
    FOREIGN KEY (conversation, seq) REFERENCES message (conversation, seq) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
