-- What its author signed of a message (D0 8.2): the device that posted it, the
-- author's clock and the signature on it as it now stands. A message stored
-- before this, an agent's, and one in a personal organization have none.
ALTER TABLE message ADD COLUMN device TEXT;
-- Both as the JSON they travel as. The time is the author's own number, of any
-- size, and is kept as they signed it.
ALTER TABLE message ADD COLUMN sent_at_ms TEXT;
ALTER TABLE message ADD COLUMN signed TEXT;
