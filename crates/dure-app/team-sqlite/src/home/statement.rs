//! Every statement of the home's records. They are asked how SQLite runs
//! them with the store's own ([`crate::statement`]).

use crate::statement::statements;

statements! {
    TURN = "SELECT turn FROM home_turn WHERE agent = ?1";
    SET_TURN =
        "INSERT INTO home_turn (agent, turn, busy) VALUES (?1, ?2, ?3)
         ON CONFLICT (agent) DO UPDATE SET turn = excluded.turn, busy = excluded.busy";
    BUSY = "SELECT agent FROM home_turn WHERE busy = 1 AND agent > ?1 ORDER BY agent LIMIT ?2";
    HELD = "SELECT held FROM home_held WHERE agent = ?1 ORDER BY written LIMIT ?2";
    HOLD = "INSERT INTO home_held (agent, kind, item, held) VALUES (?1, ?2, ?3, ?4)";
    LET_GO = "DELETE FROM home_held WHERE kind = ?1 AND item = ?2 AND agent = ?3";
    SEEN = "SELECT dropped FROM home_seen WHERE kind = ?1 AND item = ?2";
    SEE = "INSERT INTO home_seen (kind, item) VALUES (?1, ?2) ON CONFLICT DO NOTHING";
    DELIVERY_NOTICES =
        "UPDATE message SET not_delivered = ?2 WHERE id = ?1 AND deleted_at_ms IS NULL";
    DEADLINE =
        "UPDATE message SET secret_wait = json_object('deadlineMs', ?2)
         WHERE id = ?1 AND deleted_at_ms IS NULL AND secret_wait IS NULL AND secret_used_at_ms IS NULL
         AND (secret_offer IS NOT NULL OR
              (json_extract(ask, '$.response.kind') = 'secret' AND json_extract(ask, '$.state') = 'answered'))";
    OFFER =
        "UPDATE message SET secret_offer = CASE WHEN ?3 IS NULL
             THEN json_object('label', ?2, 'source', 'computer')
             ELSE json_object('label', ?2, 'source', 'phone', 'phoneName', ?3) END
         WHERE id = ?1 AND author = (SELECT person FROM organization WHERE one = 1)
         AND ask IS NULL AND secret_offer IS NULL AND deleted_at_ms IS NULL";
    NAMED = "SELECT name FROM home_agent_name WHERE agent = ?1";
    NAME =
        "INSERT INTO home_agent_name (agent, name) VALUES (?1, ?2)
         ON CONFLICT (agent) DO UPDATE SET name = excluded.name";
    DROPPED =
        "INSERT INTO home_seen (kind, item, dropped) VALUES (?1, ?2, 1)
         ON CONFLICT (kind, item) DO UPDATE SET dropped = 1";
    /// The held copies of a deleted message's text.
    FORGET_HELD_TEXT =
        "UPDATE home_held SET held = json_set(held, '$.delivery.body', '')
         WHERE kind = 'delivery'
           AND item IN (SELECT id FROM delivery WHERE conversation = ?1 AND seq = ?2)";
}
