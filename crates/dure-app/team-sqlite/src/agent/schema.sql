-- An organization's agents and the messages on their way to them (#2651).

-- An agent is a principal, whose owner and standing are kept with every
-- other's. Beside it: the backend it runs on and what that backend calls it.
CREATE TABLE agent (
    principal TEXT NOT NULL PRIMARY KEY REFERENCES principal (id),
    home TEXT NOT NULL,
    agent TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX agent_at_home ON agent (home, agent, principal);

-- The agents that manage an agent, nearest first, as its backend last said.
CREATE TABLE agent_manager (
    agent TEXT NOT NULL REFERENCES agent (principal),
    position INTEGER NOT NULL CHECK (position >= 0),
    manager TEXT NOT NULL REFERENCES agent (principal),
    PRIMARY KEY (agent, position)
) STRICT, WITHOUT ROWID;

-- One message on its way to one agent, as it was when it was posted.
-- `written` keeps the order they were made; the sender is the JSON it
-- travels as.
CREATE TABLE delivery (
    written INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    home TEXT NOT NULL,
    agent TEXT NOT NULL,
    principal TEXT NOT NULL REFERENCES agent (principal),
    conversation TEXT NOT NULL REFERENCES conversation (id),
    seq INTEGER NOT NULL,
    thread INTEGER NOT NULL,
    sender TEXT NOT NULL,
    body TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
) STRICT;

-- What waits to be sent to a backend, oldest first, and to one agent.
CREATE INDEX delivery_pending ON delivery (home, written) WHERE state = 'pending';
CREATE INDEX delivery_queued ON delivery (principal) WHERE state = 'pending';
-- The deliveries made of one message, whose copy of its text goes with it.
CREATE INDEX delivery_of_message ON delivery (conversation, seq);
