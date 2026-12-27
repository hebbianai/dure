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
