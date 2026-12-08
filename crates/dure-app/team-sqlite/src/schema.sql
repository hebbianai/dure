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

CREATE INDEX relation_on_object ON relation (object_kind, object_id, principal);
CREATE INDEX relation_of_principal ON relation (principal, object_kind, object_id)
    WHERE principal IS NOT NULL;
-- `principal` is always null here. It is named because SQLite then prefers
-- this index to `relation_on_object` for rows whose subject is a set.
CREATE INDEX relation_of_set ON relation (object_kind, object_id, principal)
    WHERE principal IS NULL;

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
    stored INTEGER PRIMARY KEY,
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

-- Whether a principal follows a thread, once that was said. `said` keeps the
-- order it was: saying it again moves it to the end.
CREATE TABLE followed_thread (
    said INTEGER PRIMARY KEY,
    conversation TEXT NOT NULL,
    root INTEGER NOT NULL,
    principal TEXT NOT NULL,
    following INTEGER NOT NULL CHECK (following IN (0, 1)),
    UNIQUE (conversation, root, principal)
) STRICT;

CREATE INDEX follower ON followed_thread (conversation, root, said) WHERE following = 1;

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
