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
