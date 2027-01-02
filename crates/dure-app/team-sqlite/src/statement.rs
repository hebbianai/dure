//! Every statement the store runs.
//!
//! A [`Statement`] is made only in the table below and is the only way to
//! reach SQLite while a request is served, so the test that asks SQLite how
//! it would run each one leaves none out.

use rusqlite::{Connection, Params, Row};

use crate::error::StoreError;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Statement {
    name: &'static str,
    sql: &'static str,
}

impl Statement {
    pub(crate) const fn new(name: &'static str, sql: &'static str) -> Self {
        Self { name, sql }
    }

    /// Writes, and says how many rows that touched.
    pub(crate) fn write(
        self,
        connection: &Connection,
        values: impl Params,
    ) -> Result<usize, StoreError> {
        let mut statement = connection.prepare_cached(self.sql)?;
        let written = statement.execute(values)?;
        #[cfg(test)]
        meter::count(&statement);
        Ok(written)
    }

    /// Writes exactly one row. Anything else means the change does not fit
    /// what is stored.
    pub(crate) fn write_one(
        self,
        connection: &Connection,
        values: impl Params,
    ) -> Result<(), StoreError> {
        match self.write(connection, values)? {
            1 => Ok(()),
            _ => Err(StoreError::Conflict(self.name)),
        }
    }

    /// The row a key names, if there is one.
    pub(crate) fn one<T>(
        self,
        connection: &Connection,
        values: impl Params,
        read: impl FnOnce(&Row<'_>) -> Result<T, StoreError>,
    ) -> Result<Option<T>, StoreError> {
        let mut statement = connection.prepare_cached(self.sql)?;
        let found = {
            let mut rows = statement.query(values)?;
            rows.next()?.map(read).transpose()
        };
        #[cfg(test)]
        meter::count(&statement);
        found
    }

    pub(crate) fn many<T>(
        self,
        connection: &Connection,
        values: impl Params,
        read: impl FnMut(&Row<'_>) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        let mut statement = connection.prepare_cached(self.sql)?;
        let found = statement.query_and_then(values, read)?.collect();
        #[cfg(test)]
        meter::count(&statement);
        found
    }

    /// The one number a statement gives.
    pub(crate) fn number(
        self,
        connection: &Connection,
        values: impl Params,
    ) -> Result<i64, StoreError> {
        let number = self.one(connection, values, |row| Ok(row.get(0)?))?;
        Ok(number.unwrap_or(0))
    }
}

macro_rules! statements {
    ($($(#[$doc:meta])* $name:ident = $sql:expr;)+) => {
        $($(#[$doc])* pub(crate) const $name: $crate::statement::Statement =
            $crate::statement::Statement::new(stringify!($name), $sql);)+

        pub(crate) const ALL: &[$crate::statement::Statement] = &[$($name),+];
    };
}

pub(crate) use statements;

macro_rules! message_where {
    ($condition:literal) => {
        concat!(
            "SELECT id, conversation, seq, thread_root, author, on_behalf_of, body, mentions,
                    client_id, created_at_ms, edited_at_ms, deleted_at_ms, replies,
                    not_delivered, reactions, device, sent_at_ms, signed, ask, answers,
                    replaces, replaced_by
             FROM message WHERE ",
            $condition
        )
    };
}

macro_rules! upload_where {
    ($condition:literal) => {
        concat!(
            "SELECT id, conversation, uploader, member, client_id, name, media_type, bytes, sha256,
                    created_at_ms, attached_to
             FROM upload WHERE ",
            $condition
        )
    };
}

macro_rules! decision_where {
    ($condition:literal) => {
        concat!(
            "SELECT number, project, question, answer, asked_by, decided_at_ms, conversation, seq
             FROM decision WHERE ",
            $condition
        )
    };
}

macro_rules! relation_where {
    ($condition:literal) => {
        concat!(
            "SELECT id, principal, set_kind, set_id, set_role, role, object_kind, object_id,
                    condition
             FROM relation WHERE ",
            $condition
        )
    };
}

macro_rules! audit_where {
    ($condition:literal) => {
        concat!(
            "SELECT seq, form, previous_hash, hash, at_ms, principal, caller, device, home, for_whom,
                    action, resource_kind, resource_id, denied, about
             FROM audit WHERE ",
            $condition
        )
    };
}

statements! {
    /// Whose file it is. Read before the tables are brought up to date, so
    /// it names only what every version of them has.
    PINNED = "SELECT id FROM organization WHERE one = 1";
    ORGANIZATION = "SELECT kind, person FROM organization WHERE one = 1";
    FROZEN = "SELECT frozen FROM organization WHERE one = 1";
    FREEZES = "SELECT freeze FROM organization WHERE one = 1";
    FREEZE = "UPDATE organization SET frozen = 1, freeze = ?1 WHERE one = 1";
    UNFREEZE = "UPDATE organization SET frozen = 0 WHERE one = 1";
    FOUND_ORGANIZATION = "INSERT INTO organization (one, id, kind, person) VALUES (1, ?1, ?2, ?3)";

    PRINCIPAL = "SELECT kind, standing, owner, expires_at_ms FROM principal WHERE id = ?1";
    DEVICE = "SELECT principal, standing, expires_at_ms, keystore FROM device WHERE id = ?1";
    DEVICES_IN_USE =
        "SELECT id FROM device WHERE principal = ?1 AND standing = 'active'
           AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
         ORDER BY id LIMIT ?3";

    OWN_ROWS = relation_where!(
        "object_kind = ?1 AND object_id = ?2 AND principal = ?3 ORDER BY written"
    );
    SET_ROWS = relation_where!(
        "object_kind = ?1 AND object_id = ?2 AND principal IS NULL ORDER BY written LIMIT ?3"
    );
    /// The objects of one kind someone has a row of their own on.
    OWN_OBJECTS =
        "SELECT DISTINCT object_id FROM relation
         WHERE principal = ?1 AND object_kind = ?2 AND object_id > ?3
         ORDER BY object_id LIMIT ?4";
    /// The sets someone is in, by a row of their own, that have a row on
    /// any object of one kind.
    SETS_OF =
        "SELECT object_kind, object_id, role FROM relation AS own
         WHERE principal = ?1 AND EXISTS (
             SELECT 1 FROM relation
             WHERE set_kind = own.object_kind AND set_id = own.object_id
               AND set_role = own.role AND object_kind = ?2
         )";
    /// The objects of one kind on which one set has one role.
    SET_OBJECTS =
        "SELECT DISTINCT object_id FROM relation
         WHERE set_kind = ?1 AND set_id = ?2 AND set_role = ?3
           AND object_kind = ?4 AND role = ?5 AND object_id > ?6
         ORDER BY object_id LIMIT ?7";
    HOLDERS =
        "SELECT DISTINCT principal FROM relation
         WHERE object_kind = ?1 AND object_id = ?2 AND principal > ?3
           AND (?4 IS NULL OR role = ?4)
         ORDER BY principal LIMIT ?5";
    ADD_RELATION =
        "INSERT INTO relation (id, organization_id, principal, set_kind, set_id, set_role, role,
                               object_kind, object_id, condition)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
    REVOKE_RELATION = "DELETE FROM relation WHERE id = ?1";

    CONVERSATION =
        "SELECT id, kind, visibility, name, party, other_party, last_seq, purged_through
         FROM conversation WHERE id = ?1";
    /// The channels whose names look like one, among the objects someone
    /// holds a row of their own on. It starts from their rows, so what it costs
    /// tells nothing of anyone else's channels: `CROSS JOIN` keeps that order
    /// whatever SQLite comes to think of the tables, and each channel is found
    /// by its key, which never misses, before its look is compared (`+` keeps
    /// an index of looks out of it: how far a miss there reads would tell of
    /// the looks of others' channels).
    OWN_CHANNELS_LIKE =
        "SELECT DISTINCT own.object_id FROM relation AS own
         CROSS JOIN conversation AS channel ON channel.id = own.object_id
         WHERE own.principal = ?1 AND own.object_kind = ?2
           AND +channel.name_looks = looks_like(?3)
         ORDER BY own.object_id LIMIT ?4";
    /// The channels whose names look like one, among the objects of one kind
    /// on which one set has one role. It starts from that set's rows, and
    /// finds each channel as the one before.
    SET_CHANNELS_LIKE =
        "SELECT DISTINCT given.object_id FROM relation AS given
         CROSS JOIN conversation AS channel ON channel.id = given.object_id
         WHERE given.set_kind = ?1 AND given.set_id = ?2 AND given.set_role = ?3
           AND given.object_kind = ?4 AND given.role = ?5
           AND +channel.name_looks = looks_like(?6)
         ORDER BY given.object_id LIMIT ?7";
    DM_BETWEEN = "SELECT id FROM conversation WHERE party = ?1 AND other_party = ?2";
    /// The direct conversations someone is a party to, newest message first:
    /// it walks the newest-first index and keeps theirs.
    DIRECT_NEWEST =
        "SELECT id, kind, visibility, name, party, other_party, last_seq, purged_through, last_at_ms
         FROM conversation
         WHERE kind = 'dm' AND (last_at_ms, id) < (?2, ?3) AND (party = ?1 OR other_party = ?1)
         ORDER BY last_at_ms DESC, id DESC
         LIMIT ?4";
    PUT_CONVERSATION =
        "INSERT INTO conversation (id, organization_id, kind, visibility, name, name_looks,
                                   party, other_party, last_seq, purged_through)
         VALUES (?1, ?2, ?3, ?4, ?5, looks_like(?5), ?6, ?7, ?8, ?9)
         ON CONFLICT (id) DO UPDATE SET
             kind = excluded.kind, visibility = excluded.visibility, name = excluded.name,
             name_looks = excluded.name_looks,
             party = excluded.party, other_party = excluded.other_party,
             last_seq = excluded.last_seq, purged_through = excluded.purged_through";
    REQUESTED =
        "SELECT conversation FROM conversation_request WHERE principal = ?1 AND client_id = ?2";
    CHANNELS_MADE =
        "SELECT COUNT(*) FROM
         (SELECT 1 FROM conversation_request WHERE principal = ?1 LIMIT ?2)";
    ADD_REQUEST =
        "INSERT INTO conversation_request (principal, client_id, conversation)
         VALUES (?1, ?2, ?3)";

    MESSAGE = message_where!("conversation = ?1 AND seq = ?2");
    MESSAGE_BY_ID = message_where!("id = ?1");
    MESSAGE_BY_CLIENT = message_where!("author = ?1 AND client_id = ?2");
    /// What was said in a conversation and is still there, for a search.
    SAID_IN =
        "SELECT seq, body, created_at_ms FROM message
         WHERE conversation = ?1 AND deleted_at_ms IS NULL";
    LAST_MESSAGE_BY = message_where!(
        "conversation = ?1 AND author = ?2 ORDER BY seq DESC LIMIT 1"
    );
    /// The messages under one root, or with none, the top-level ones.
    MESSAGES_AFTER = message_where!(
        "conversation = ?1 AND thread_root IS ?2 AND seq > ?3 ORDER BY seq LIMIT ?4"
    );
    MESSAGES_BEFORE = message_where!(
        "conversation = ?1 AND thread_root IS ?2 AND seq < ?3 ORDER BY seq DESC LIMIT ?4"
    );
    /// Every message of a conversation, top-level ones and replies alike.
    EVERY_MESSAGE_AFTER =
        message_where!("conversation = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3");
    EVERY_MESSAGE_BEFORE =
        message_where!("conversation = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3");
    ADD_MESSAGE =
        "INSERT INTO message (id, conversation, seq, thread_root, author, on_behalf_of, body,
                              mentions, client_id, created_at_ms, edited_at_ms, deleted_at_ms,
                              replies, not_delivered, reactions, device, sent_at_ms, signed,
                              ask, answers, replaces)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                 ?18, ?19, ?20, ?21)";
    SET_REPLACED_BY =
        "UPDATE message SET replaced_by = ?3 WHERE conversation = ?1 AND seq = ?2";
    NEWEST_VERSION =
        "SELECT seq FROM message
         WHERE conversation = ?1 AND replaces IS NOT NULL
           AND json_extract(replaces, '$.first') = ?2 AND deleted_at_ms IS NULL
         ORDER BY seq DESC LIMIT 1";
    REPLACED_AFTER =
        "SELECT COUNT(*) FROM message
         WHERE conversation = ?1 AND seq > ?2 AND replaced_by IS NOT NULL";
    /// Only the message after the newest one becomes the newest.
    MOVE_LAST_SEQ =
        "UPDATE conversation SET last_seq = ?2, last_at_ms = ?3 WHERE id = ?1 AND last_seq = ?2 - 1";
    COUNT_REPLY = "UPDATE message SET replies = replies + 1 WHERE conversation = ?1 AND seq = ?2";
    EDIT_MESSAGE =
        "UPDATE message SET body = ?3, edited_at_ms = ?4, signed = ?5
         WHERE conversation = ?1 AND seq = ?2";
    DELETE_MESSAGE =
        "UPDATE message SET body = '', mentions = '[]', reactions = '[]', deleted_at_ms = ?3,
                            sent_at_ms = NULL, ask = NULL, answers = NULL, secret_used_at_ms = NULL, secret_offer = NULL, secret_wait = NULL,
                            person_origin = NULL, signed = ?4
         WHERE conversation = ?1 AND seq = ?2";
    MESSAGE_ORIGIN =
        "SELECT person_origin FROM message WHERE conversation = ?1 AND seq = ?2";
    SET_MESSAGE_ORIGIN =
        "UPDATE message SET person_origin = ?3 WHERE conversation = ?1 AND seq = ?2";
    /// Only the approval on this exact card, and only once. A removed
    /// message or a failed update cannot authorize delivery.
    USE_SECRET =
        "UPDATE message SET secret_used_at_ms = ?2,
            secret_wait = json_set(secret_wait, '$.end', 'used', '$.endedAtMs', ?2)
         WHERE id = ?1 AND secret_used_at_ms IS NULL AND deleted_at_ms IS NULL
         AND json_extract(secret_wait, '$.end') IS NULL
         AND json_extract(ask, '$.response.kind') = 'secret'
         AND json_extract(ask, '$.state') = 'answered'";
    WAITING_SECRETS =
        "SELECT id, json_extract(secret_wait, '$.deadlineMs') FROM message
         WHERE secret_wait IS NOT NULL AND json_extract(secret_wait, '$.end') IS NULL";
    SECRET_WAIT =
        "SELECT secret_wait, json_extract(ask, '$.settledAtMs') FROM message
         WHERE conversation = ?1 AND seq = ?2 AND secret_wait IS NOT NULL";
    END_WAIT =
        "UPDATE message SET secret_wait = json_set(secret_wait, '$.end', ?2, '$.endedAtMs', ?3, '$.told', ?4)
         WHERE id = ?1 AND secret_wait IS NOT NULL AND json_extract(secret_wait, '$.end') IS NULL";
    UNTOLD =
        "SELECT m.conversation, m.seq, coalesce(n.name, a.agent)
         FROM message m JOIN conversation c ON c.id = m.conversation
         JOIN agent a ON a.principal = CASE WHEN m.secret_offer IS NULL THEN m.author
             WHEN m.author = c.party THEN c.other_party ELSE c.party END
         LEFT JOIN home_agent_name n ON n.agent = a.agent
         WHERE json_extract(m.secret_wait, '$.told') = 0
         ORDER BY m.conversation, m.seq LIMIT ?1";
    SEEN_END =
        "UPDATE message SET secret_wait = json_set(secret_wait, '$.told', 1)
         WHERE conversation = ?1 AND seq = ?2 AND json_extract(secret_wait, '$.told') = 0";
    AGE_ENDS =
        "UPDATE message SET secret_wait = json_set(secret_wait, '$.told', 1)
         WHERE json_extract(secret_wait, '$.told') = 0 AND json_extract(secret_wait, '$.endedAtMs') < ?1";
    /// Keep the latest use readable by the first step-18 reader. Only
    /// timed offers also append to the bounded list, oldest first.
    RELEASE_OFFER =
        "UPDATE message SET secret_offer = json_set(
            CASE WHEN secret_wait IS NULL THEN secret_offer ELSE
              json_set(secret_offer,
                '$.earlier', coalesce(json_extract(secret_offer, '$.earlier'), 0)
                    + (coalesce(json_array_length(secret_offer, '$.uses'), 0) >= ?4),
                '$.uses', json_insert(
                    CASE WHEN json_array_length(secret_offer, '$.uses') >= ?4
                         THEN json_remove(json_extract(secret_offer, '$.uses'), '$[0]')
                         ELSE coalesce(json_extract(secret_offer, '$.uses'), '[]') END,
                    '$[#]', json_object('atMs', ?2, 'command', ?3)))
            END, '$.command', ?3, '$.usedAtMs', ?2)
         WHERE id = ?1 AND deleted_at_ms IS NULL AND secret_offer IS NOT NULL
         AND json_extract(secret_wait, '$.end') IS NULL
         AND (secret_wait IS NOT NULL OR json_extract(secret_offer, '$.usedAtMs') IS NULL)";
    SECRET_OFFER =
        "SELECT secret_offer, secret_wait FROM message WHERE id = ?1 AND deleted_at_ms IS NULL
         AND secret_offer IS NOT NULL";
    USED_SECRETS =
        "SELECT seq, json_extract(ask, '$.settledAtMs'), secret_used_at_ms FROM message
         WHERE conversation = ?1 AND seq BETWEEN ?3 AND ?4 AND secret_used_at_ms IS NOT NULL
         ORDER BY seq DESC LIMIT ?2";
    SET_ASK = "UPDATE message SET ask = ?3 WHERE conversation = ?1 AND seq = ?2";
    /// The questions that wait, oldest first.
    OPEN_ASKS = "SELECT seq FROM open_ask WHERE conversation = ?1 ORDER BY seq LIMIT ?2";
    /// One question waits, asked by the message's author.
    OPEN_ASK =
        "INSERT INTO open_ask (conversation, seq, author, by_ms)
         SELECT conversation, seq, author, ?3 FROM message WHERE conversation = ?1 AND seq = ?2
         ON CONFLICT (conversation, seq) DO UPDATE SET by_ms = excluded.by_ms";
    /// One no longer does.
    CLOSE_ASK = "DELETE FROM open_ask WHERE conversation = ?1 AND seq = ?2";
    /// The questions that wait whose time came by then, soonest first. It
    /// reads all of `open_ask`, which holds only the questions still open.
    DUE_ASKS = "SELECT conversation, seq FROM open_ask WHERE by_ms <= ?1 ORDER BY by_ms LIMIT ?2";
    /// When the next question that waits after then has its time, read as
    /// [`DUE_ASKS`] is.
    NEXT_DUE = "SELECT min(by_ms) AS by_ms FROM open_ask WHERE by_ms > ?1";
    SET_REACTIONS = "UPDATE message SET reactions = ?3 WHERE conversation = ?1 AND seq = ?2";

    /// A file received for a conversation, by its id there, or by the
    /// request its uploader sent it with.
    UPLOAD = upload_where!("conversation = ?1 AND id = ?2");
    UPLOAD_BY_CLIENT = upload_where!("uploader = ?1 AND client_id = ?2");
    ADD_UPLOAD =
        "INSERT INTO upload (id, conversation, uploader, member, client_id, name, media_type,
                             bytes, sha256, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
    /// Only a file that no message carries yet is attached to one.
    ATTACH_UPLOAD =
        "UPDATE upload SET attached_to = ?3, position = ?4
         WHERE conversation = ?1 AND id = ?2 AND attached_to IS NULL";
    /// The files a message carries, in its order.
    FILES_OF_MESSAGE =
        "SELECT id, name, media_type, bytes, sha256 FROM upload
         WHERE conversation = ?1 AND attached_to = ?2 ORDER BY position";
    /// The newest message before one that carries a file of this name from
    /// this uploader. It walks back over the conversation's files only.
    FILE_SENT_BEFORE =
        "SELECT attached_to FROM upload
         WHERE conversation = ?1 AND attached_to < ?2 AND uploader = ?3 AND name = ?4
         ORDER BY attached_to DESC LIMIT 1";
    /// Takes the files a message carries with it, and says which they were.
    DROP_FILES_OF_MESSAGE =
        "DELETE FROM upload WHERE conversation = ?1 AND attached_to = ?2 RETURNING id";
    /// Only a file that no message carries goes for having waited.
    DROP_UPLOAD = "DELETE FROM upload WHERE conversation = ?1 AND id = ?2 AND attached_to IS NULL";

    /// What the person decided for a project, oldest first; one by its
    /// number, or by the question it came from.
    DECISIONS = decision_where!("project = ?1 ORDER BY number LIMIT ?2");
    DECISION = decision_where!("number = ?1");
    DECISION_FROM = decision_where!("conversation = ?1 AND seq = ?2");
    /// The highest number a decision was given, also one taken away since.
    LAST_DECISION = "SELECT decided FROM organization WHERE one = 1";
    DECIDED = "UPDATE organization SET decided = max(decided, ?1) WHERE one = 1";
    ADD_DECISION =
        "INSERT INTO decision (number, project, question, answer, asked_by, decided_at_ms,
                               conversation, seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
    DROP_DECISION = "DELETE FROM decision WHERE number = ?1";
    QUOTE =
        "SELECT id, conversation, seq, created_by, created_at_ms FROM quote WHERE id = ?1";
    QUOTE_FOR =
        "SELECT id, conversation, seq, created_by, created_at_ms FROM quote
         WHERE conversation = ?1 AND seq = ?2";
    ADD_QUOTE =
        "INSERT INTO quote (id, conversation, seq, created_by, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)";
    /// The files of a conversation that no message carries and that came
    /// before a time, oldest first.
    STALE_UPLOADS =
        "SELECT id FROM upload
         WHERE conversation = ?1 AND attached_to IS NULL AND created_at_ms < ?2
         ORDER BY created_at_ms LIMIT ?3";
    /// The next conversation after one that holds a file no message
    /// carries: one step for each such conversation, whatever else is kept.
    UNATTACHED_AFTER =
        "SELECT conversation FROM upload INDEXED BY upload_unattached
         WHERE attached_to IS NULL AND conversation > ?1 ORDER BY conversation LIMIT 1";
    /// What a member keeps, in kibibytes counted file by file. A file whose
    /// bytes made room for newer ones counts no more.
    STORED_KIBIBYTES =
        "SELECT COALESCE(SUM((bytes + 1023) / 1024), 0) FROM upload
         WHERE member = ?1 AND made_room_at_ms IS NULL";
    /// Drops what someone forgotten received that no message carries.
    FORGET_UPLOADS = "DELETE FROM upload WHERE member = ?1 AND attached_to IS NULL RETURNING id";
    /// Whether a file's row is kept. Its bytes are kept only with it.
    UPLOAD_KEPT = "SELECT 1 FROM upload WHERE id = ?1";

    MENTIONS_AFTER =
        "SELECT COUNT(*) FROM (
             SELECT 1 FROM mention
             WHERE principal = ?1 AND conversation = ?2 AND seq > ?3 LIMIT ?4
         )";
    ADD_MENTION = "INSERT INTO mention (principal, conversation, seq) VALUES (?1, ?2, ?3)";
    DROP_MENTION = "DELETE FROM mention WHERE principal = ?1 AND conversation = ?2 AND seq = ?3";

    LAST_READ = "SELECT seq FROM read_mark WHERE principal = ?1 AND conversation = ?2";
    MARK_READ =
        "INSERT INTO read_mark (principal, conversation, seq) VALUES (?1, ?2, ?3)
         ON CONFLICT (principal, conversation) DO UPDATE SET seq = excluded.seq";

    FOLLOWS =
        "SELECT following FROM followed_thread
         WHERE conversation = ?1 AND root = ?2 AND principal = ?3";
    FOLLOWERS =
        "SELECT principal FROM followed_thread
         WHERE conversation = ?1 AND root = ?2 AND principal > ?3 AND following = 1
         ORDER BY principal LIMIT ?4";
    FOLLOW =
        "INSERT INTO followed_thread (conversation, root, principal, following)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (conversation, root, principal) DO UPDATE SET
             following = excluded.following";

    LIMIT =
        "SELECT max, window_ms FROM set_limit
         WHERE kind = ?1 AND principal = ?2 AND conversation = ?3";
    SET_LIMIT =
        "INSERT INTO set_limit (kind, principal, conversation, max, window_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (kind, principal, conversation) DO UPDATE SET
             max = excluded.max, window_ms = excluded.window_ms";
    REMOVE_LIMIT =
        "DELETE FROM set_limit WHERE kind = ?1 AND principal = ?2 AND conversation = ?3";
    COUNTER =
        "SELECT window_start_ms, count FROM counter
         WHERE kind = ?1 AND principal = ?2 AND conversation = ?3";
    COUNT =
        "INSERT INTO counter (kind, principal, conversation, window_start_ms, count)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (kind, principal, conversation) DO UPDATE SET
             window_start_ms = excluded.window_start_ms, count = excluded.count";

    LOG_HEAD = "SELECT COALESCE(MAX(seq), 0) FROM log";
    LOG_AFTER = "SELECT seq, at_ms, happened FROM log WHERE seq > ?1 ORDER BY seq LIMIT ?2";
    ADD_LOG = "INSERT INTO log (seq, at_ms, happened) VALUES (?1, ?2, ?3)";
    // Reads what goes and the first entry that stays, and nothing after it.
    TRIM_LOG =
        "DELETE FROM log WHERE seq <
         (SELECT seq FROM log WHERE seq > 0 AND at_ms BETWEEN ?1 AND ?2
          ORDER BY seq LIMIT 1)";

    AUDIT_TAIL = audit_where!("seq = (SELECT MAX(seq) FROM audit)");
    AUDIT_AFTER = audit_where!("seq > ?1 ORDER BY seq LIMIT ?2");
    /// Whether the same was recorded in a window, at whatever time of it.
    AUDITED_IN =
        "SELECT 1 FROM audit
         WHERE principal = ?1 AND action = ?2 AND resource_id = ?3 AND at_ms >= ?4 AND at_ms < ?5
           AND resource_kind = ?6 AND caller = ?7 AND device IS ?8 AND home IS ?9
           AND for_whom = ?10 AND denied IS ?11 AND about IS ?12
         LIMIT 1";
    DENIALS_IN =
        "SELECT denied FROM audit
         WHERE caller = ?1 AND at_ms >= ?2 AND at_ms < ?3 AND denied IS NOT NULL
         ORDER BY at_ms, seq LIMIT ?4";
    ADD_AUDIT =
        "INSERT INTO audit (seq, form, previous_hash, hash, at_ms, principal, caller, device,
                            home, for_whom, action, resource_kind, resource_id, denied, about)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)";
}

#[cfg(test)]
impl Statement {
    /// How SQLite would run it.
    pub(crate) fn plan(self, connection: &Connection) -> Result<Vec<String>, StoreError> {
        let mut explain = connection.prepare(&format!("EXPLAIN QUERY PLAN {}", self.sql))?;
        let mut steps = Vec::new();
        let mut rows = explain.raw_query();
        while let Some(row) = rows.next()? {
            steps.push(row.get("detail")?);
        }
        Ok(steps)
    }

    /// How much work SQLite does to run it to its end.
    pub(crate) fn work(
        self,
        connection: &Connection,
        values: impl Params,
    ) -> Result<i32, StoreError> {
        let mut statement = connection.prepare(self.sql)?;
        let mut rows = statement.query(values)?;
        while rows.next()?.is_some() {}
        drop(rows);
        Ok(statement.get_status(rusqlite::StatementStatus::VmStep))
    }

    /// Its text, for a test that holds it to the tables it reads.
    #[cfg(test)]
    pub(crate) fn sql(self) -> &'static str {
        self.sql
    }

    pub(crate) fn name(self) -> &'static str {
        self.name
    }
}

/// What the statements run on one thread cost, for a test that holds all a
/// request reads to a bound: the store serves each request on its own thread.
#[cfg(test)]
pub(crate) mod meter {
    use std::cell::Cell;

    use rusqlite::StatementStatus;

    thread_local! {
        static STEPS: Cell<u64> = const { Cell::new(0) };
    }

    /// Adds what `statement` did since it was last counted.
    pub(super) fn count(statement: &rusqlite::Statement<'_>) {
        let steps = statement.reset_status(StatementStatus::VmStep);
        STEPS.with(|total| total.set(total.get() + u64::try_from(steps).unwrap_or(0)));
    }

    /// What it costs this thread to run `work`, in SQLite's VM steps.
    pub(crate) fn steps<T>(work: impl FnOnce() -> T) -> (T, u64) {
        let before = STEPS.with(Cell::get);
        let done = work();
        (done, STEPS.with(Cell::get) - before)
    }
}
