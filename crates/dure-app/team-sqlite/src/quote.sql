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
