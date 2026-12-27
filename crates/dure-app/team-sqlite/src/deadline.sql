-- Only the personal workspace keeps a deadline and its outcome.
ALTER TABLE message ADD COLUMN secret_wait TEXT;
CREATE INDEX waiting_secret_cards ON message (json_extract(secret_wait, '$.end'))
    WHERE secret_wait IS NOT NULL AND json_extract(secret_wait, '$.end') IS NULL;
CREATE INDEX untold_secret_cards ON message (json_extract(secret_wait, '$.told'), conversation, seq)
    WHERE json_extract(secret_wait, '$.told') = 0;
