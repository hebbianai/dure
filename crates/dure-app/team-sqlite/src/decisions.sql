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
