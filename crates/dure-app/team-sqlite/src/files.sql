-- Files go between the person and their agents (#2651): the rows of step
-- 13's `upload` are read now, so the indexes its readers need come here,
-- and nothing else changes.

-- A message's files, in their order, for the messages of a page.
CREATE INDEX upload_of_message ON upload (conversation, attached_to, position);

-- The files nobody attached, by conversation and oldest first: a sweep
-- finds the conversations that hold some, and drops those of each that
-- waited a day.
CREATE INDEX upload_unattached ON upload (conversation, created_at_ms) WHERE attached_to IS NULL;
