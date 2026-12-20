-- One agent stands once in an organization (#2651): a second principal for
-- the agent a backend calls by one name would have one mention wake it
-- twice. The rules find the principal an agent has before they make one,
-- standing or not; the index keeps that so in the file too. A home is one
-- person's backend, so no owner of its agents is left out by it.
DROP INDEX agent_at_home;
CREATE UNIQUE INDEX agent_at_home ON agent (home, agent);

-- Settled deliveries keep no copy of their message's text: one written by
-- a build before this took it only when the message went.
UPDATE delivery SET body = '' WHERE state <> 'pending';
