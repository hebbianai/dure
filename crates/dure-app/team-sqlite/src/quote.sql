-- Verifiable single-message quote references (#5695). Minting one requires
-- reading its conversation; resolving one by its unguessable id returns only
-- that message (and any question it directly settled), never the rest of the
-- conversation.
CREATE TABLE quote (
    id TEXT NOT NULL PRIMARY KEY,
    conversation TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    created_by TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (conversation, seq),
    FOREIGN KEY (conversation, seq) REFERENCES message (conversation, seq) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
