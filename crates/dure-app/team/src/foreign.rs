//! What a host on another computer says, as an app may show it (#2825).
//!
//! An app also reads what the person's agents on other computers wrote, and
//! the host there may be of any release. This build's host keeps no file
//! whose name is a path, and gives no message a time that has not come. What
//! another one says is held to that here, before anybody is shown it.

use crate::admission::MAX_WINDOW_MS;
use crate::ask::{Answers, Ask, AskAnswer, AskResponse};
use crate::conversation::{
    MAX_BODY_BYTES, MAX_NAME_BYTES, Message, NotDelivered, Reaction, beginning, check_called,
    check_name, check_reaction, is_unseen,
};
use crate::file::{Attachment, MAX_ATTACHMENTS, Received, check_file};
use crate::host::{Event, Newest, Party, RECENT_TEXT_CHARACTERS, Recent, RecentPage};
use crate::id::PrincipalId;
use crate::redact::redact;

/// The most unread messages a row says it has: a screen shows no higher count.
const MOST_UNREAD: u64 = 9_999;
/// The most of those in a conversation that a row names.
const MOST_IN_A_ROW: usize = 50;

/// Who is shown what another host says, and when.
#[derive(Clone, Copy, Debug)]
pub struct Foreign<'a> {
    /// The person, as that host names them. What looks like a secret stays
    /// in their own words: those went out as they are.
    pub person: Option<&'a PrincipalId>,
    pub now_ms: i64,
    /// Only desktop Work can verify a direct path to a server holder.
    pub desktop_work: bool,
}

impl Foreign<'_> {
    /// Makes `message` one that may be shown. Every field is named here, so
    /// one that a message gains is not shown before it is said how.
    pub fn message(&self, message: &mut Message) {
        let Message {
            id: _,
            conversation: _,
            seq: _,
            thread_root: _,
            author,
            on_behalf_of: _,
            body,
            mentions: _,
            client_id: _,
            created_at_ms,
            edited_at_ms,
            deleted_at_ms,
            replies: _,
            not_delivered,
            reactions,
            attachments,
            ask,
            choices,
            answers,
            replaces: _,
            replaced_by: _,
            device: _,
            sent_at_ms,
            signed: _,
        } = message;
        // Only that host knows the direct parties and which messages were
        // orders. Take its offer as a signal only, never its labels. A card
        // hidden here must not turn into suggested replies either.
        let offered = !choices.is_empty() && ask.is_none();
        choices.clear();
        *ask = ask.take().and_then(|ask| self.question(ask));
        if let Some(answers) = answers {
            self.answers(author, answers);
        }
        *body = cut(self.words(author, body), MAX_BODY_BYTES);
        *created_at_ms = self.past(*created_at_ms);
        *edited_at_ms = edited_at_ms.map(|at_ms| self.past(at_ms));
        *deleted_at_ms = deleted_at_ms.map(|at_ms| self.past(at_ms));
        let now = u64::try_from(self.now_ms).unwrap_or_default();
        *sent_at_ms = sent_at_ms.map(|at_ms| at_ms.min(now));
        self.not_delivered(not_delivered);
        reactions.retain(is_shown);
        attachments.retain(is_file);
        attachments.truncate(MAX_ATTACHMENTS);
        if offered && let Some(person) = self.person {
            message.choices = crate::choices::for_message(message, person);
        }
    }

    /// Makes every row of `page` one that may be shown. Every field is named,
    /// as a message's are.
    pub fn recent(&self, page: &mut RecentPage) {
        for row in &mut page.items {
            let Recent {
                conversation: _,
                kind: _,
                with,
                newest,
                messages_withdrawn: _,
                messages_received: _,
                messages_unconfirmed: _,
                unread,
                asking,
                last_read_seq: _,
            } = row;
            *unread = (*unread).min(MOST_UNREAD);
            // Its row waits for none of its questions: one that shows here
            // as words, such as a secret, would never stop it waiting.
            *asking = 0;
            with.truncate(MOST_IN_A_ROW);
            for party in with {
                let Party {
                    principal: _,
                    kind: _,
                    agent_id: _,
                    name,
                    here: _,
                    provider,
                    project,
                } = party;
                for said in [name, provider, project] {
                    *said = said
                        .take()
                        .and_then(|said| called(&redact(&plain(&said)).text));
                }
            }
            if let Some(newest) = newest {
                let Newest {
                    seq: _,
                    at_ms,
                    author,
                    text,
                    files: _,
                } = newest;
                *at_ms = self.past(*at_ms);
                *text = beginning(&self.words(author, text), RECENT_TEXT_CHARACTERS);
            }
        }
    }

    /// Makes `event` one that may be shown.
    pub fn event(&self, event: &mut Event) {
        match event {
            Event::Posted(message) | Event::Edited(message) | Event::Deleted(message) => {
                self.message(message);
            }
            Event::Conversation(conversation) => {
                conversation.name = conversation
                    .name
                    .take()
                    .filter(|name| check_name(name).is_ok());
            }
            Event::Reacted { reactions, .. } => reactions.retain(is_shown),
            Event::Purged { .. }
            | Event::Entered { .. }
            | Event::Left { .. }
            | Event::Members
            | Event::Unknown => {}
        }
    }

    /// `ask` as a card may show it, taken as this computer's host takes its
    /// own agents' questions (#2825): measured as it came, and again once
    /// what looks like a secret is out, which can make a line longer. None
    /// where the message's words must do: a question that host would refuse,
    /// and a secret outside desktop Work.
    /// No decision kept here holds for another host's project: that host
    /// owns what its projects allow.
    fn question(&self, ask: Ask) -> Option<Ask> {
        ask.question.check().ok()?;
        let Ask {
            question,
            state,
            settled_by,
            settled_at_ms,
        } = ask;
        let mut question = question.redacted();
        question.check().ok()?;
        if !self.desktop_work && matches!(question.response, Some(AskResponse::Secret { .. })) {
            return None;
        }
        question.project = None;
        Some(Ask {
            question,
            state,
            settled_by,
            settled_at_ms: settled_at_ms.map(|at_ms| self.past(at_ms)),
        })
    }

    /// What `answers` answered with, as it may be shown.
    fn answers(&self, author: &PrincipalId, answers: &mut Answers) {
        if let Some(AskAnswer::Fields { values }) = &mut answers.value {
            for field in values {
                field.value = self.words(author, &field.value);
            }
        }
    }

    /// What `author` wrote, as it may be shown. What looks like a secret goes
    /// before any cut, which could leave half of one that no longer looks like
    /// it.
    fn words(&self, author: &PrincipalId, text: &str) -> String {
        let words = plain(text);
        if self.person == Some(author) {
            words
        } else {
            redact(&words).text
        }
    }

    /// Bounds when each limit ends.
    pub fn not_delivered(&self, not_delivered: &mut [NotDelivered]) {
        for stopped in not_delivered {
            stopped.until_ms = stopped.until_ms.map(|until_ms| self.until(until_ms));
        }
    }

    /// When a limit ends that the host says ends at `until_ms`: within the
    /// longest window any limit counts over.
    pub fn until(&self, until_ms: i64) -> i64 {
        until_ms
            .min(self.now_ms.saturating_add(MAX_WINDOW_MS))
            .max(0)
    }

    /// When something was that the host says was at `at_ms`: never later
    /// than now.
    fn past(&self, at_ms: i64) -> i64 {
        at_ms.min(self.now_ms).max(0)
    }
}

/// `text` without what nobody sees and what steers a reader or a terminal.
/// Line breaks stay, and so does what is undrawn and changes how the
/// characters beside it are drawn.
fn plain(text: &str) -> String {
    let picks_a_form = |character| matches!(character, '\u{e0100}'..='\u{e01ef}');
    text.chars()
        .filter(|&character| {
            matches!(character, '\n' | '\t')
                || !character.is_control() && (!is_unseen(character) || picks_a_form(character))
        })
        .collect()
}

/// `name` as one line that shows what it holds, or none when nothing of it
/// does.
fn called(name: &str) -> Option<String> {
    let drawn: String = name
        .chars()
        .filter(|&character| {
            character.is_whitespace() || !character.is_control() && !is_unseen(character)
        })
        .collect();
    let line = drawn.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = cut(line, MAX_NAME_BYTES).trim_end().to_owned();
    check_called(&line).is_ok().then_some(line)
}

/// The beginning of `text` that is at most `bytes` long, cut between two
/// characters.
fn cut(mut text: String, bytes: usize) -> String {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

/// Whether a reaction is one short token that shows what it holds.
fn is_shown(reaction: &Reaction) -> bool {
    check_reaction(&reaction.emoji).is_ok() && check_called(&reaction.emoji).is_ok()
}

/// Whether a file is one this build's host would have kept.
pub fn is_file(file: &Attachment) -> bool {
    let received = Received {
        media_type: file.media_type.clone(),
        bytes: file.bytes,
        sha256: file.sha256.clone(),
    };
    check_file(&file.name, &received).is_ok()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const NOW: i64 = 1_797_760_000_000;
    const SECRET: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";

    /// A message of the agent's that says `body`, with `more` of its fields.
    fn message(body: &str, more: Value) -> Message {
        let mut message = json!({
            "id": "msg-1", "conversation": "cnv-1", "seq": 1, "author": "prn-agent",
            "onBehalfOf": [], "body": body, "mentions": [], "clientId": "c-1",
            "createdAtMs": NOW - 1_000,
        });
        for (field, value) in more.as_object().expect("fields") {
            message[field] = value.clone();
        }
        serde_json::from_value(message).expect("a message")
    }

    fn shown(mut message: Message) -> Message {
        let person = PrincipalId::new("prn-me").expect("an id");
        let reader = Foreign {
            desktop_work: false,
            person: Some(&person),
            now_ms: NOW,
        };
        reader.message(&mut message);
        message
    }

    #[test]
    fn choices_come_only_from_the_words_shown() {
        let text = "Which?\n- He\u{200b}re\n- There";
        assert_eq!(json!(shown(message(text, json!({})))).get("choices"), None);
        let offered = json!({"choices":["Injected"]});
        let read = shown(message(text, offered.clone()));
        assert_eq!(json!(read)["choices"], json!(["Here", "There"]));
        for extra in [
            json!({"author":"prn-me"}),
            json!({"threadRoot":1}),
            json!({"deletedAtMs":1}),
            json!({"replacedBy":2}),
        ] {
            let mut fields = offered.clone();
            fields
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert_eq!(json!(shown(message(text, fields))).get("choices"), None);
        }
        assert_eq!(
            json!(shown(message("No list", offered))).get("choices"),
            None
        );
    }

    #[test]
    fn words_lose_what_nobody_sees_and_what_looks_like_a_secret() {
        let body = format!("Ready\u{202e} to\u{200b} ship\u{7}.\nUse {SECRET}");
        assert_eq!(
            shown(message(&body, json!({}))).body,
            "Ready to ship.\nUse [redacted]"
        );
    }

    /// An emoji of two, a Persian word and a kanji in one of its forms.
    #[test]
    fn what_changes_how_a_character_is_drawn_stays() {
        for drawn in [
            "\u{1f469}\u{200d}\u{1f4bb}",
            "\u{645}\u{6cc}\u{200c}\u{631}\u{648}\u{62f}",
            "\u{845b}\u{e0100}",
        ] {
            assert_eq!(shown(message(drawn, json!({}))).body, drawn);
        }
    }

    #[test]
    fn the_persons_own_words_keep_what_looks_like_a_secret() {
        assert_eq!(
            shown(message(SECRET, json!({ "author": "prn-me" }))).body,
            SECRET
        );
    }

    #[test]
    fn a_text_longer_than_a_message_is_cut_between_characters() {
        let body = shown(message(&"가".repeat(MAX_BODY_BYTES), json!({}))).body;
        assert!(body.len() <= MAX_BODY_BYTES && body.len() > MAX_BODY_BYTES - 3);
        assert!(body.chars().all(|character| character == '가'));
    }

    #[test]
    fn the_cut_leaves_no_half_of_a_secret() {
        let body = format!("{} {SECRET}", "a".repeat(MAX_BODY_BYTES - 13));
        let body = shown(message(&body, json!({}))).body;
        assert!(body.len() <= MAX_BODY_BYTES);
        assert!(!body.contains("ghp_"), "{}", &body[MAX_BODY_BYTES - 20..]);
    }

    /// A clock there may be wrong by any amount, and an app can't write a
    /// date that is too far off.
    #[test]
    fn no_time_is_later_than_now_or_out_of_reach() {
        let at = |at_ms: i64, sent_at_ms: u64| {
            let times = json!({
                "createdAtMs": at_ms, "editedAtMs": at_ms, "deletedAtMs": at_ms,
                "sentAtMs": sent_at_ms,
                "notDelivered": [{ "agent": "prn-lead", "limit": "agent.posts", "untilMs": at_ms }],
            });
            let message = shown(message("Done.", times));
            (
                message.created_at_ms,
                message.edited_at_ms,
                message.deleted_at_ms,
                message.sent_at_ms,
                message.not_delivered[0].until_ms,
            )
        };
        let now = NOW.unsigned_abs();
        assert_eq!(
            at(NOW - 5, now - 5),
            (
                NOW - 5,
                Some(NOW - 5),
                Some(NOW - 5),
                Some(now - 5),
                Some(NOW - 5)
            )
        );
        assert_eq!(
            at(i64::MAX, u64::MAX),
            (
                NOW,
                Some(NOW),
                Some(NOW),
                Some(now),
                Some(NOW + MAX_WINDOW_MS)
            )
        );
        assert_eq!(at(i64::MIN, 0), (0, Some(0), Some(0), Some(0), Some(0)));
    }

    /// The one row of a page, whose newest message and agent's name have
    /// `newest` and `name` in them.
    fn row(newest: Value, name: &str) -> Recent {
        let mut row = json!({
            "conversation": "cnv-1", "kind": "dm",
            "with": [{ "principal": "prn-agent", "kind": "agent", "agentId": "agent-1",
                "name": name, "here": true, "provider": name, "project": name }],
            "newest": { "seq": 4, "atMs": NOW - 1_000, "author": "prn-agent", "text": "Done.",
                "files": 0 },
            "unread": 1, "lastReadSeq": 3,
        });
        for (field, value) in newest.as_object().expect("fields") {
            row["newest"][field] = value.clone();
        }
        let page = json!({ "organizationId": "org-1", "kinds": ["dm"], "items": [row] });
        let mut page: RecentPage = serde_json::from_value(page).expect("a page");
        let person = PrincipalId::new("prn-me").expect("an id");
        Foreign {
            desktop_work: false,
            person: Some(&person),
            now_ms: NOW,
        }
        .recent(&mut page);
        page.items.remove(0)
    }

    /// A row shows the beginning of a message before it is opened, so what
    /// holds for the message holds there.
    #[test]
    fn a_row_shows_its_newest_message_as_the_message_is_shown() {
        let newest = |fields: Value| row(fields, "Builder").newest.expect("a message");
        let body = format!("Ready\u{202e} to ship.\nUse {SECRET}");
        let late = newest(json!({ "text": body, "atMs": NOW + 60_000 }));
        assert_eq!(late.text, "Ready to ship.\nUse [redacted]");
        assert_eq!(late.at_ms, NOW);
        let own = newest(json!({ "text": SECRET, "author": "prn-me" }));
        assert_eq!(own.text, SECRET);
        assert_eq!(own.at_ms, NOW - 1_000);
        let long = newest(json!({ "text": "word ".repeat(400) })).text;
        assert!(long.chars().count() <= RECENT_TEXT_CHARACTERS);
        assert!(long.ends_with("word…"), "{long}");
    }

    #[test]
    fn an_agent_goes_by_a_name_of_one_line_that_shows_what_it_holds() {
        let called = |name: &str| row(json!({}), name).with.remove(0).name;
        assert_eq!(called("Builder").as_deref(), Some("Builder"));
        assert_eq!(
            called(" Build\u{202e}er\n\tof  the\u{7} docs ").as_deref(),
            Some("Builder of the docs")
        );
        let long = called(&"가".repeat(100)).expect("a name");
        assert!(long.len() <= MAX_NAME_BYTES);
        assert!(long.chars().all(|character| character == '가'));
        assert_eq!(called("\u{200b}\u{200d} \n"), None);
        assert_eq!(called(SECRET).as_deref(), Some("[redacted]"));
        // Its provider and project are another host's words as well.
        let party = row(json!({}), SECRET).with.remove(0);
        assert_eq!(party.provider.as_deref(), Some("[redacted]"));
        assert_eq!(party.project.as_deref(), Some("[redacted]"));
        let split = SECRET.replace("ghp_", "ghp_\u{200b}");
        assert_eq!(called(&split).as_deref(), Some("[redacted]"));
    }

    /// A host may say any number, and name anybody.
    #[test]
    fn a_row_counts_and_names_no_more_than_a_row_shows() {
        let mut page: RecentPage = serde_json::from_value(json!({
            "organizationId": "org-1", "kinds": ["dm"], "items": [{
                "conversation": "cnv-1", "kind": "dm", "unread": u64::MAX, "lastReadSeq": 3,
                "with": vec![json!({ "principal": "prn-agent", "kind": "agent" }); 5_000],
            }],
        }))
        .expect("a page");
        let reader = Foreign {
            desktop_work: false,
            person: None,
            now_ms: NOW,
        };
        reader.recent(&mut page);
        assert_eq!(page.items[0].unread, MOST_UNREAD);
        assert_eq!(page.items[0].with.len(), MOST_IN_A_ROW);
    }

    /// A server's row waits for none of its questions: neither the list here
    /// nor a phone says one waits for the person. A card shows only in its
    /// conversation, which names the server (#2825).
    #[test]
    fn a_server_s_row_waits_for_none_of_its_questions() {
        let mut page: RecentPage = serde_json::from_value(json!({
            "organizationId": "org-1", "kinds": ["dm"], "items": [{
                "conversation": "cnv-1", "kind": "dm", "unread": 1, "lastReadSeq": 0,
                "asking": 3, "with": [],
            }],
        }))
        .expect("a page");
        let reader = Foreign {
            desktop_work: false,
            person: None,
            now_ms: NOW,
        };
        reader.recent(&mut page);
        assert_eq!(page.items[0].asking, 0);
    }

    /// A server's question shows as a card when this computer's host would
    /// let its own agents ask it, with what looks like a secret taken out as
    /// that host takes it out (#2825).
    #[test]
    fn a_server_s_question_this_host_would_let_its_agents_ask_shows_as_a_card() {
        let explained = format!("Uses {SECRET}");
        let ask = json!({"response": {"kind": "select", "minSelections": 1, "maxSelections": 1,
            "options": [{"id": "a", "label": "Alpha", "descriptionMarkdown": explained},
                {"id": "b", "label": "Beta"}]},
            "permission": true, "state": "answered", "settledBy": 2, "settledAtMs": NOW + 60_000});
        let answers = json!({"seq": 1, "value": {"kind": "fields",
            "values": [{"id": "f", "value": "main\u{202e}"}]}});
        let shown = shown(message("Which?", json!({ "ask": ask, "answers": answers })));
        assert_eq!(shown.body, "Which?");
        let ask = shown.ask.expect("a card");
        let Some(AskResponse::Select { options, .. }) = &ask.question.response else {
            panic!("a choice");
        };
        assert_eq!(options[0].label, "Alpha");
        let explanation = options[0]
            .description_markdown
            .as_deref()
            .expect("explained");
        assert!(!explanation.contains(SECRET), "{explanation}");
        assert!(
            ask.question.permission,
            "it asks leave, as a card here says"
        );
        assert_eq!(ask.settled_at_ms, Some(NOW));
        let answers = shown.answers.expect("what it answers");
        assert_eq!(answers.seq, 1);
        let Some(AskAnswer::Fields { values }) = answers.value else {
            panic!("fields");
        };
        assert_eq!(values[0].value, "main");
    }

    /// A value a server's fields suggest is held as its other words are.
    #[test]
    fn a_server_s_fields_show_their_suggested_values_without_a_secret() {
        let ask = json!({"response": {"kind": "fields",
            "fields": [{"id": "f", "label": "Remote", "value": format!("origin {SECRET}")}]},
            "state": "open"});
        let shown = shown(message("Which remote?", json!({ "ask": ask })));
        let Some(AskResponse::Fields { fields }) = shown.ask.expect("a card").question.response
        else {
            panic!("fields");
        };
        let value = fields[0].value.as_deref().expect("suggested");
        assert!(
            value.starts_with("origin ") && !value.contains(SECRET),
            "{value}"
        );
    }

    /// No decision this computer keeps holds for a server's project: that
    /// server's backend owns what its project allows.
    #[test]
    fn a_server_s_question_names_no_project_here() {
        let ask = json!({"response": {"kind": "select", "minSelections": 1, "maxSelections": 1,
            "options": [{"id": "a", "label": "Alpha"}, {"id": "b", "label": "Beta"}]},
            "project": "dure", "state": "open"});
        let shown = shown(message("Which?", json!({ "ask": ask })));
        assert_eq!(shown.ask.expect("a card").question.project, None);
    }

    /// One this computer's host would not let its agents ask shows as the
    /// message's words, as before: a single option, a label with what nobody
    /// sees in it, one too long as it came though not once a secret is out of
    /// it, a field that asks for a password, a question that says what happens
    /// without an answer but not by when.
    #[test]
    fn a_server_s_question_this_host_would_refuse_shows_as_words() {
        for ask in [
            json!({"response": {"kind": "select", "minSelections": 1, "maxSelections": 1,
                "options": [{"id": "a", "label": "Alpha"}]}, "state": "open"}),
            json!({"response": {"kind": "select", "minSelections": 1, "maxSelections": 1,
                "options": [{"id": "a", "label": "Al\u{202e}pha"}, {"id": "b", "label": "Beta"}]},
                "state": "open"}),
            json!({"response": {"kind": "select", "minSelections": 1, "maxSelections": 1,
                "options": [{"id": "a", "label": format!("{} {SECRET}", "x".repeat(50))},
                    {"id": "b", "label": "Beta"}]},
                "state": "open"}),
            json!({"response": {"kind": "fields",
                "fields": [{"id": "f", "label": "API key"}]}, "state": "open"}),
            json!({"response": {"kind": "fields", "fields": [{"id": "f", "label": "Branch"}]},
                "otherwise": "I go on with main.", "state": "open"}),
        ] {
            let shown = shown(message("Which?", json!({ "ask": ask.clone() })));
            assert_eq!(shown.body, "Which?");
            assert_eq!(shown.ask, None, "{ask}");
        }
    }

    /// A server's question that says what its agent goes on with, and by
    /// when, shows as its card with both: the server passes it (#2843).
    #[test]
    fn a_server_s_question_keeps_what_happens_without_an_answer() {
        let ask = json!({"response": {"kind": "fields", "fields": [{"id": "f", "label": "Branch"}]},
            "otherwise": "I go on with main.", "byMs": NOW, "state": "open"});
        let shown = shown(message("Which?", json!({ "ask": ask })));
        let question = shown.ask.expect("a card").question;
        assert_eq!(question.otherwise.as_deref(), Some("I go on with main."));
        assert_eq!(question.by_ms, Some(NOW));
    }

    /// A phone connected through this computer sees no server prompt.
    #[test]
    fn a_server_s_secret_question_shows_as_words() {
        let ask = json!({"response": {"kind": "secret", "label": "Deploy token",
            "name": "DEPLOY_TOKEN", "command": "./deploy.sh", "folder": "/srv/app"},
            "state": "open"});
        let shown = shown(message("May I have the token?", json!({ "ask": ask })));
        assert_eq!(shown.body, "May I have the token?");
        assert_eq!(shown.ask, None);
    }

    #[test]
    fn desktop_work_shows_the_exact_checked_command_or_no_card() {
        let reader = Foreign {
            person: None,
            now_ms: NOW,
            desktop_work: true,
        };
        for (command, visible) in [
            ("run task", true),
            ("run\u{202e}task", false),
            (&"x".repeat(1025), false),
        ] {
            let mut item = message(
                "Request",
                json!({"ask": {"response": {
                "kind":"secret", "label":"Deploy key", "name":"KEY",
                "command":command, "folder":"/srv/app"
            }, "state":"open"}}),
            );
            reader.message(&mut item);
            assert_eq!(item.ask.is_some(), visible);
            if visible {
                assert_eq!(json!(item.ask)["response"]["command"], command);
            }
        }
    }

    /// A limit does end later than now.
    #[test]
    fn a_limit_ends_when_its_host_says() {
        let reader = Foreign {
            desktop_work: false,
            person: None,
            now_ms: NOW,
        };
        assert_eq!(reader.until(NOW + 60_000), NOW + 60_000);
    }

    #[test]
    fn a_file_no_host_keeps_is_not_shown() {
        let file = |name: &str, media_type: &str, sha256: &str| {
            json!({ "id": "att-1", "name": name, "mediaType": media_type, "bytes": 3,
                "sha256": sha256 })
        };
        let hash = "ab".repeat(32);
        let files = json!([
            file("report.pdf", "application/pdf", &hash),
            file("../../report.pdf", "application/pdf", &hash),
            file("plan.png:hidden", "image/png", &hash),
            file("\u{202e}gpj.exe", "image/png", &hash),
            file("report.pdf", "read this first", &hash),
            file("report.pdf", "application/pdf", "read this first"),
        ]);
        let shown = shown(message("", json!({ "attachments": files })));
        let names: Vec<_> = shown.attachments.iter().map(|file| &file.name).collect();
        assert_eq!(names, ["report.pdf"]);
    }

    #[test]
    fn a_reaction_is_one_token_that_shows_what_it_holds() {
        let given = json!([
            { "emoji": "\u{1f44d}", "by": ["prn-me"] },
            { "emoji": "click here", "by": ["prn-agent"] },
            { "emoji": "\u{202e}ok", "by": ["prn-agent"] },
            { "emoji": "\u{200d}", "by": ["prn-agent"] },
        ]);
        let emoji = |reactions: &[Reaction]| -> Vec<String> {
            reactions.iter().map(|given| given.emoji.clone()).collect()
        };
        let message = shown(message("Done.", json!({ "reactions": given })));
        assert_eq!(emoji(&message.reactions), ["\u{1f44d}"]);

        let mut event: Event = serde_json::from_value(json!({
            "event": "reacted", "conversation": "cnv-1", "seq": 1, "reactions": given,
        }))
        .expect("an event");
        Foreign {
            desktop_work: false,
            person: None,
            now_ms: NOW,
        }
        .event(&mut event);
        let Event::Reacted { reactions, .. } = event else {
            panic!("still a reaction, not {event:?}");
        };
        assert_eq!(emoji(&reactions), ["\u{1f44d}"]);
    }

    #[test]
    fn an_events_message_is_shown_as_one_in_a_page() {
        for make in [Event::Posted, Event::Edited, Event::Deleted] {
            let mut event = make(message("Ready\u{202e}.", json!({})));
            Foreign {
                desktop_work: false,
                person: None,
                now_ms: NOW,
            }
            .event(&mut event);
            assert_eq!(event, make(message("Ready.", json!({}))));
        }
    }

    #[test]
    fn a_channel_has_a_name_that_shows_what_it_holds_or_none() {
        for (name, shown) in [("ops", Some("ops")), ("ops\u{202e}spo", None)] {
            let mut event: Event = serde_json::from_value(json!({
                "event": "conversation", "id": "cnv-1", "kind": "channel",
                "visibility": "private", "name": name, "lastSeq": 1,
            }))
            .expect("an event");
            Foreign {
                desktop_work: false,
                person: None,
                now_ms: NOW,
            }
            .event(&mut event);
            let Event::Conversation(conversation) = event else {
                panic!("still a conversation, not {event:?}");
            };
            assert_eq!(conversation.name.as_deref(), shown);
        }
    }
}
