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
