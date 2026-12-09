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

-- The open channels that look like a name, and then the private ones, each in
-- the order of their ids.
CREATE INDEX conversation_by_looks ON conversation (name_looks, visibility);
