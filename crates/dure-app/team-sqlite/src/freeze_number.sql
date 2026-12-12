-- The number of the newest freeze of the organization (D0 6), which an
-- unfreeze answers: 0 while its host never froze it. One that was frozen
-- before is frozen as its first freeze.
ALTER TABLE organization ADD COLUMN freeze INTEGER NOT NULL DEFAULT 0 CHECK (freeze >= 0);
UPDATE organization SET freeze = frozen;
