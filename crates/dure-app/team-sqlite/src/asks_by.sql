-- The questions that wait with a time, soonest first (#2843): the backend
-- passes each once its time has come, and rests until the next one.
CREATE INDEX open_ask_by ON open_ask (by_ms) WHERE by_ms IS NOT NULL;
