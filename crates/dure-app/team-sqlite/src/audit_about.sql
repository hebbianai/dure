-- Whom an audit entry is about, when that is someone besides who asked: an
-- entry of the audit's second form. Entries from before name nobody.
ALTER TABLE audit ADD COLUMN about TEXT;
