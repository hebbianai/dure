-- Whether its host froze the organization (D0 6): one mark on its one row.
-- A file from before holds an organization that was never frozen.
ALTER TABLE organization ADD COLUMN frozen INTEGER NOT NULL DEFAULT 0 CHECK (frozen IN (0, 1));
