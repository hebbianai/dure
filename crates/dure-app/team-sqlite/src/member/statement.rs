//! Every statement of the membership rows. They are asked how SQLite runs
//! them with the store's own ([`crate::statement`]).

use crate::statement::statements;

macro_rules! person_where {
    ($condition:literal) => {
        concat!(
            "SELECT id, key, handle, display_name, role, came, gone, gone_seq, join_invite,
                    join_commitment, join_request, join_answer, join_random, join_left_out
             FROM person WHERE ",
            $condition
        )
    };
}

macro_rules! invite_where {
    ($condition:literal) => {
        concat!(
            "SELECT id, statement, hellos, cancelled, attempt_commitment, attempt_principal,
                    attempt_device
             FROM invite WHERE ",
            $condition
        )
    };
}

statements! {
    CHARTER = "SELECT name, kind, root FROM organization WHERE one = 1 AND name IS NOT NULL";
    FOUND = "INSERT INTO organization (one, id, kind, person, name, root)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)";

    ADD_PRINCIPAL = "INSERT INTO principal (id, kind, standing, owner, expires_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)";
    /// Let in: in, and no longer until a time.
    CERTIFY_PRINCIPAL =
        "UPDATE principal SET standing = ?2, expires_at_ms = NULL WHERE id = ?1";
    /// Taken out, or turned away: their standing ends, and when it would
    /// have ended stays as it was.
    END_STANDING = "UPDATE principal SET standing = ?2 WHERE id = ?1";
    FORGET_PRINCIPAL = "DELETE FROM principal WHERE id = ?1";

    PERSON = person_where!("id = ?1");
    PERSON_BY_KEY = "SELECT id FROM person WHERE key = ?1";
    /// Whose handle it is: someone the log let in, for good, or someone who
    /// was not turned away.
    PERSON_CALLED = "SELECT person.id FROM person JOIN principal ON principal.id = person.id
                     WHERE person.handle = ?1
                       AND (person.came IS NOT NULL OR principal.standing != ?2)
                     ORDER BY person.id LIMIT 1";
    UNCERTIFIED = person_where!("came IS NULL AND id > ?1 ORDER BY id LIMIT ?2");
    KEY_WAS_GIVEN = "SELECT 1 FROM person WHERE key = ?1 AND came IS NOT NULL";
    OTHER_OWNER = "SELECT 1 FROM person
                   WHERE role = ?1 AND came IS NOT NULL AND gone IS NULL AND id != ?2
                   LIMIT 1";
    ADD_PERSON = "INSERT INTO person (id, key, handle, display_name, role, came, gone, gone_seq,
                                      join_invite, join_commitment, join_request, join_answer,
                                      join_random, join_left_out)
                  VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)";
    PERSON_CAME = "UPDATE person SET came = ?2 WHERE id = ?1";
    PERSON_GONE = "UPDATE person SET gone = ?2, gone_seq = ?3 WHERE id = ?1";
    SET_JOIN = "UPDATE person SET join_invite = ?2, join_commitment = ?3, join_request = ?4,
                                  join_answer = ?5, join_random = ?6, join_left_out = ?7
                WHERE id = ?1";
    FORGET_PERSON = "DELETE FROM person WHERE id = ?1";

    DEVICE_RECORD = "SELECT id, principal, key, kind, keystore, added_at_ms, certificate, uses
                     FROM device WHERE id = ?1 AND key IS NOT NULL";
    /// The first device on record whose key it is: on a host that went back,
    /// two may name one.
    DEVICE_HOLDER = "SELECT principal FROM device WHERE key = ?1 ORDER BY id LIMIT 1";
    /// A device of someone who is gone may be named again, and the new one
    /// takes its place.
    PUT_DEVICE = "INSERT INTO device (id, principal, standing, expires_at_ms, keystore, key, kind,
                                      added_at_ms, certificate, uses)
                  VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8, ?9)
                  ON CONFLICT (id) DO UPDATE SET
                      principal = excluded.principal, standing = excluded.standing,
                      expires_at_ms = NULL, keystore = excluded.keystore, key = excluded.key,
                      kind = excluded.kind, added_at_ms = excluded.added_at_ms,
                      certificate = excluded.certificate, uses = excluded.uses";
    /// A device's count of its hellos, as the rules set it.
    USE_DEVICE = "UPDATE device SET uses = ?2 WHERE id = ?1 AND key IS NOT NULL";
    CERTIFY_DEVICE = "UPDATE device SET certificate = ?2 WHERE id = ?1 AND key IS NOT NULL";
    FORGET_DEVICES = "DELETE FROM device WHERE principal = ?1";

    MEMBERSHIP_HEAD =
        "SELECT seq, hash FROM membership WHERE seq = (SELECT MAX(seq) FROM membership)";
    MEMBERSHIP_HASH = "SELECT hash FROM membership WHERE seq = ?1";
    MEMBERSHIP_AFTER = "SELECT entry FROM membership WHERE seq > ?1 ORDER BY seq LIMIT ?2";
    RECORD = "INSERT INTO membership (seq, entry, hash) VALUES (?1, ?2, ?3)";

    SUPERSEDED = "SELECT entry FROM superseded WHERE hash = ?1 ORDER BY number LIMIT 1";
    /// Kept rows are never taken away, so the first `count` are those
    /// numbered up to it.
    SUPERSEDED_AFTER =
        "SELECT entry FROM superseded WHERE number > ?1 ORDER BY number LIMIT ?2";
    SUPERSEDED_BY = "SELECT COUNT(*) FROM superseded WHERE sender = ?1";
    SUPERSEDE = "INSERT INTO superseded (sender, entry, hash) VALUES (?1, ?2, ?3)";

    INVITE = invite_where!("id = ?1");
    INVITE_BY_KEY = invite_where!("key = ?1");
    /// Open invites whose maker is still in, counted up to a limit.
    OPEN_INVITES = "SELECT COUNT(*) FROM (
                        SELECT 1 FROM invite JOIN person ON person.id = invite.maker
                        WHERE invite.attempt_commitment IS NULL AND invite.cancelled = 0
                          AND invite.hellos < 10 AND invite.expires_at_ms > ?1
                          AND person.gone IS NULL
                        LIMIT ?2)";
    ADD_INVITE = "INSERT INTO invite (id, key, maker, expires_at_ms, statement, hellos, cancelled,
                                      attempt_commitment, attempt_principal, attempt_device)
                  VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
    PUT_INVITE = "UPDATE invite SET key = ?2, maker = ?3, expires_at_ms = ?4, statement = ?5,
                                    hellos = ?6, cancelled = ?7, attempt_commitment = ?8,
                                    attempt_principal = ?9, attempt_device = ?10
                  WHERE id = ?1";
}
