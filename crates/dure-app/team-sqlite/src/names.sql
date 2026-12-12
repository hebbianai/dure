-- What a channel's name looks like (UTS 39 skeleton, the core's `looks_like`),
-- so that no two look the same. `looks_like` is a function of this store's
-- connection; a direct conversation has no name and none of it.
ALTER TABLE conversation ADD COLUMN name_looks TEXT;
UPDATE conversation SET name_looks = looks_like(name) WHERE name IS NOT NULL;
-- Not unique: a file from before may hold two that look the same, and opens all
-- the same. The rules refuse a third.
CREATE INDEX conversation_by_looks ON conversation (name_looks);
