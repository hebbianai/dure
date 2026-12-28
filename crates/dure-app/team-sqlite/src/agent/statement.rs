//! Every statement of the agent rows. They are asked how SQLite runs them
//! with the store's own ([`crate::statement`]).

use crate::statement::statements;

macro_rules! delivery_where {
    ($condition:literal) => {
        concat!(
            "SELECT id, home, agent, principal, conversation, seq, thread, sender, body, state,
                    created_at_ms, message_update
             FROM delivery WHERE ",
            $condition
        )
    };
}

statements! {
    ADD_AGENT = "INSERT INTO agent (principal, home, agent) VALUES (?1, ?2, ?3)";
    /// The principal an agent has, whoever owns it: one at most, by the
    /// unique `agent_at_home`.
    AGENT_PRINCIPAL = "SELECT principal FROM agent WHERE home = ?1 AND agent = ?2";
    AGENT_HOME = "SELECT home, agent FROM agent WHERE principal = ?1";
    /// The person an agent, as a resource, belongs to.
    OWNER = "SELECT principal.owner FROM agent JOIN principal ON principal.id = agent.principal
             WHERE agent.principal = ?1 AND principal.owner IS NOT NULL";

    MANAGERS = "SELECT manager FROM agent_manager WHERE agent = ?1 ORDER BY position";
    FORGET_MANAGERS = "DELETE FROM agent_manager WHERE agent = ?1";
    ADD_MANAGER = "INSERT INTO agent_manager (agent, position, manager) VALUES (?1, ?2, ?3)";

    ADD_DELIVERY =
        "INSERT INTO delivery (id, home, agent, principal, conversation, seq, thread, sender,
                               body, state, created_at_ms, message_update)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
    REVISE_DELIVERY =
        "UPDATE delivery SET body = CASE WHEN state = 'pending' THEN ?2 ELSE '' END,
                             message_update = ?3 WHERE id = ?1";
    REVISE_HELD =
        "UPDATE home_held SET held = json_set(held, '$.delivery.body', ?2, '$.delivery.update', json(?3))
         WHERE kind = 'delivery' AND item = ?1";
    /// A delivery the rules settle is one they read; one that is not there
    /// is left so, as the in-memory host leaves it. Settled, it is sent no
    /// more, and its copy of the message's text serves nobody: it goes, as
    /// a delete takes it. The row stays as the record a turn it started
    /// acts by.
    SETTLE_DELIVERY = "UPDATE delivery SET state = ?2, body = '' WHERE id = ?1";
    /// The copies of a deleted message's text.
    FORGET_TEXT = "UPDATE delivery SET body = '' WHERE conversation = ?1 AND seq = ?2";
    DELIVERY = delivery_where!("id = ?1");
    MESSAGE_DELIVERIES = delivery_where!(
        "conversation = ?1 AND seq = ?2
         AND NOT EXISTS (SELECT 1 FROM delivery newer
                         WHERE newer.conversation = ?1 AND newer.seq = ?2
                           AND newer.principal = delivery.principal AND newer.written > delivery.written)
         ORDER BY written"
    );
    UNREAD_UPDATES = delivery_where!(
        "conversation = ?1 AND seq <= ?2 AND principal = ?3 AND state = 'taken'
         AND message_update IS NOT NULL AND COALESCE(json_extract(message_update, '$.read'), 0) = 0
         AND NOT EXISTS (SELECT 1 FROM delivery newer
                         WHERE newer.conversation = ?1 AND newer.seq = delivery.seq
                           AND newer.principal = ?3 AND newer.written > delivery.written)"
    );
    PENDING_DELIVERIES = delivery_where!(
        "home = ?1 AND state = 'pending'
           AND written > COALESCE((SELECT written FROM delivery WHERE id = ?2), 0)
         ORDER BY written LIMIT ?3"
    );
    QUEUED =
        "SELECT COUNT(*) FROM (
             SELECT 1 FROM delivery WHERE principal = ?1 AND state = 'pending' LIMIT ?2
         )";
}
