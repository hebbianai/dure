-- Only the time a local card's approval was spent. Earlier cards have
-- no known release time. Nothing here is part of the shared message.
ALTER TABLE message ADD COLUMN secret_used_at_ms INTEGER;
CREATE INDEX used_secret_cards ON message (conversation, seq) WHERE secret_used_at_ms IS NOT NULL;
