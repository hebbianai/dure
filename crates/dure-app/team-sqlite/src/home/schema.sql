-- This backend as the home of the agents in its personal workspace (#2651):
-- what the home rules keep of each agent, beside the host's records in the
-- same file. A hold, its seen mark and the host's settle are then one
-- transaction: a backend that stops before it is written gets the delivery
-- again, and one that stops after has it on disk.

-- Where each agent is between turns, as the core's JSON of it. An agent
-- with no row is idle, last under its owner's own authority. `busy` while
-- a turn runs or is claimed: what waits for an agent waits only behind
-- such a turn, so these are the agents whose turns this backend follows.
CREATE TABLE home_turn (
    agent TEXT NOT NULL PRIMARY KEY,
    turn TEXT NOT NULL,
    busy INTEGER NOT NULL CHECK (busy IN (0, 1))
) STRICT, WITHOUT ROWID;

CREATE INDEX home_turn_busy ON home_turn (busy, agent);

-- What waits for an agent's turn to end, oldest first. It is the home's own
-- copy: the host keeps none once it is told the delivery is held, and a
-- delete takes this one's text as it takes the message's.
CREATE TABLE home_held (
    written INTEGER PRIMARY KEY,
    agent TEXT NOT NULL,
    kind TEXT NOT NULL,
    item TEXT NOT NULL,
    held TEXT NOT NULL,
    UNIQUE (kind, item)
) STRICT;

CREATE INDEX home_held_of_agent ON home_held (agent, written);

-- Everything this home received, whatever became of it, so receiving it
-- again does nothing; `dropped` once it waited and was let go unread. It
-- stays as long as the deliveries do.
CREATE TABLE home_seen (
    kind TEXT NOT NULL,
    item TEXT NOT NULL,
    dropped INTEGER NOT NULL DEFAULT 0 CHECK (dropped IN (0, 1)),
    PRIMARY KEY (kind, item)
) STRICT, WITHOUT ROWID;
