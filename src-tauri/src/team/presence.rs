//! The person's approval of one management command (contract D0, section 7).
//!
//! An agent can drive this app's windows, so a click in them proves nobody's
//! presence. The system asks instead, and what it shows is written here, from
//! the command itself. A program that drives the windows can choose which
//! command the person is asked about, and cannot choose the words: the phrases
//! of every language are part of the app.
//!
//! Nor can it take away the language. Any program can change the one the
//! account prefers, and the system's half of the sentence does not follow at
//! once. Only an administrator can change the computer's, so the words are
//! always there in that one.

use std::collections::HashMap;
use std::fmt;
use std::sync::{LazyLock, Mutex, TryLockError};

use dure_team::conversation::check_called;
use dure_team::id::{Handle, OrgId, PrincipalId, ResourceId, RoleName};
use dure_team::identity::JoinCode;
use dure_team::names::role;
use regex::Regex;
use unicode_normalization::char::is_combining_mark;
use unicode_security::confusable_detection::skeleton;

use super::keystore::Class;

#[cfg(target_os = "macos")]
#[path = "presence_macos.rs"]
mod system;

/// No other system has a prompt yet, and no build there has a keystore that
/// would let one count.
#[cfg(not(target_os = "macos"))]
mod system {
    pub(super) fn ask(_reason: &str) -> Result<(), super::PresenceError> {
        Err(super::PresenceError::Unavailable)
    }

    pub(super) fn languages() -> super::Languages {
        super::Languages::default()
    }
}

/// The person approved one command. Only [`approve`] and [`approve_each`]
/// make it, and it is neither copied nor kept: attesting the command takes
/// it. A command that adds or removes a person carries a statement and an
/// attestation, and one prompt covers both and nothing after them; or, for a
/// restore, each change the prompt lists and nothing else, one approval each
/// (#1402, the lead's ruling on PR 4).
#[derive(Debug)]
#[must_use]
pub(super) struct Presence(());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresenceError {
    /// The person, or the system on their behalf, closed the prompt.
    Cancelled,
    /// Someone answered, and it was not this account's finger or password.
    Failed,
    /// This computer cannot ask now: no password is set, or no prompt can be
    /// shown.
    Unavailable,
    /// This app is asking about another command.
    Busy,
    /// This build keeps its keys where other programs can read them, so
    /// nobody's presence makes it a device that manages.
    Unbound,
    /// The prompt could not name what it asks about, so it is not shown.
    Unnamed,
}

impl fmt::Display for PresenceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Cancelled => "the confirmation was cancelled",
            Self::Failed => "the confirmation did not succeed",
            Self::Unavailable => "this computer cannot ask for confirmation now",
            Self::Busy => "another confirmation is open",
            Self::Unbound => "this build of Dure cannot manage a workspace",
            Self::Unnamed => "the confirmation could not say what it is for",
        })
    }
}

impl std::error::Error for PresenceError {}

/// A management command, as the person is asked about it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Request<'a> {
    pub organization: &'a OrgId,
    pub workspace: &'a str,
    pub action: Action<'a>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Action<'a> {
    Create,
    Invite {
        role: &'a RoleName,
    },
    CancelInvite,
    /// `code` is the one both people compare. The person and the handle are
    /// not the app's own words, so they come last.
    Admit {
        code: &'a JoinCode,
        role: &'a RoleName,
        person: &'a str,
        handle: &'a Handle,
    },
    Refuse {
        person: &'a str,
        principal: &'a PrincipalId,
    },
    /// Two members can have one display name. The handle is theirs alone.
    Remove {
        person: &'a str,
        handle: &'a Handle,
    },
    Leave,
    /// Someone else's message, as a moderator. A channel's name is the
    /// host's word, so it is quoted like every name, and the channel's id
    /// stands in when it can't be shown.
    TakeDown {
        author: Author<'a>,
        channel: &'a str,
        conversation: &'a ResourceId,
    },
    /// This app's memory of the workspace, which no longer holds, cleared:
    /// it gives up what it remembered against a host going back.
    ResetMemory,
    /// A workspace this computer hosts, deleted for everyone in it.
    Delete,
    /// A workspace its host froze, opened again for everyone in it.
    Unfreeze,
    /// A workspace this device can't manage any more, forgotten here only:
    /// it may still exist for the others in it.
    Forget,
    /// The person's own changes a host that went back lost, signed again:
    /// every one listed, at most [`MOST_RESTORED`] (#1402).
    Restore {
        items: &'a [Restoring<'a>],
    },
    /// The joiner's own confirmation (D0 5.4, 5.5): only if the inviter said
    /// that the number they heard was this one. The inviter is named as the
    /// owners' certificates name them, quoted, before the code, and brings no
    /// number of their own.
    KeepJoin {
        code: &'a JoinCode,
        inviter: &'a str,
    },
}

/// One change a restore lists. The handle is theirs alone; the display name
/// is somebody else's word, so it comes after the app's, in quotes.
#[derive(Clone, Copy, Debug)]
pub(super) enum Restoring<'a> {
    Remove {
        person: &'a str,
        handle: &'a Handle,
    },
    Admit {
        person: &'a str,
        handle: &'a Handle,
        role: &'a RoleName,
    },
}

/// Whether the prompt has words for admitting someone to `role` again: a
/// role this build has none for is not signed again.
pub(super) fn restorable(role: &RoleName) -> bool {
    named(role, RESTORE_ADMIT).is_ok()
}

/// How much of a reason, in UTF-16 units, the system's panel shows: on a
/// hosted macOS 15 runner it cut a longer one at 512 (#1904). A restore's
/// words stay within this, with room to spare, or are not shown at all.
pub(super) const MOST_SHOWN: usize = 500;

/// The most changes one restore's prompt lists: each is named, and a prompt
/// longer than that is not read.
pub(super) const MOST_RESTORED: usize = 10;

/// Who wrote a message that is taken down.
#[derive(Clone, Copy, Debug)]
pub(super) enum Author<'a> {
    /// A person, by the certificate in the membership log.
    Person { name: &'a str, handle: &'a Handle },
    /// An agent, which has no certificate to name it by yet.
    Agent,
}

/// The languages a person may read, as the system names them.
#[derive(Debug, Default)]
struct Languages {
    /// The computer's. Only an administrator changes it.
    computer: Option<String>,
    /// The account's. Any of its programs can change it.
    account: Option<String>,
}

/// Asks the person to approve `request`, where this build's keystore lets an
/// approval count. Blocks until they answer, so never call it on the main
/// thread.
pub(super) fn approve(class: Class, request: &Request<'_>) -> Result<Presence, PresenceError> {
    static OPEN: Mutex<()> = Mutex::new(());
    approve_through(class, request, system::languages, |reason| {
        alone(&OPEN, || system::ask(reason))
    })
}

/// Asks the person once to approve what `request` names, as [`approve`]
/// does. For a restore, the prompt lists the first of its changes that one
/// prompt shows whole, at most ten, and the person gives one approval for
/// each of those, taken by attesting that change's command; the rest wait for
/// another prompt (the lead's review of #1904).
pub(super) fn approve_each(
    class: Class,
    request: &Request<'_>,
) -> Result<Vec<Presence>, PresenceError> {
    let Action::Restore { items } = request.action else {
        return approve(class, request).map(|approved| vec![approved]);
    };
    let count = shown_whole(&system::languages(), request, items).max(1);
    let request = Request {
        organization: request.organization,
        workspace: request.workspace,
        action: Action::Restore {
            items: &items[..count],
        },
    };
    #[cfg(test)]
    {
        RESTORES_ASKED.with(|asked| asked.borrow_mut().push(request.in_english()));
        if let Some(answer) = RESTORE_ANSWER.with(std::cell::Cell::take) {
            return Err(answer);
        }
    }
    let Presence(()) = approve(class, &request)?;
    Ok((0..count).map(|_| Presence(())).collect())
}

/// How many of `items`, from the first and at most ten, one restore prompt in
/// `languages` shows whole; none when not even the first fits.
fn shown_whole(languages: &Languages, request: &Request<'_>, items: &[Restoring<'_>]) -> usize {
    (1..=items.len().min(MOST_RESTORED))
        .rev()
        .find(|count| {
            let request = Request {
                organization: request.organization,
                workspace: request.workspace,
                action: Action::Restore {
                    items: &items[..*count],
                },
            };
            request.words(languages).is_ok()
        })
        .unwrap_or(0)
}

#[cfg(test)]
thread_local! {
    /// The restores this thread asked about, by their words: what a test
    /// finds the person was asked.
    pub(super) static RESTORES_ASKED: std::cell::RefCell<Vec<Result<String, PresenceError>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// How the next restore's prompt is answered, where a test says.
    pub(super) static RESTORE_ANSWER: std::cell::Cell<Option<PresenceError>> =
        const { std::cell::Cell::new(None) };
}

/// A question shown in a native dialog, which no page can answer: what a
/// device whose keystore can't prompt asks before a change it can't undo.
#[derive(Debug, PartialEq)]
pub(crate) struct NativeConfirm {
    pub message: String,
    pub confirm: String,
    pub cancel: String,
}

/// Shows a native confirmation, and says whether the person confirmed.
pub(crate) type Native = std::sync::Arc<dyn Fn(&NativeConfirm) -> bool + Send + Sync>;

/// Asks the person to confirm `request`, a change they can't undo, where
/// no page can answer for them: the system's prompt where this build's
/// keystore lets an approval count, a native dialog with the same words
/// where it can't (os_unbound), and nobody in a disposable test root. Blocks
/// until they answer, so never call it on the main thread.
pub(super) fn confirm(
    class: Class,
    request: &Request<'_>,
    native: &dyn Fn(&NativeConfirm) -> bool,
) -> Result<(), PresenceError> {
    if class == Class::OsUnbound {
        return confirm_natively(request, native);
    }
    approve(class, request).map(drop)
}

/// Asks in a native dialog, with the words the system's prompt would show.
pub(super) fn confirm_natively(
    request: &Request<'_>,
    native: &dyn Fn(&NativeConfirm) -> bool,
) -> Result<(), PresenceError> {
    static OPEN: Mutex<()> = Mutex::new(());
    confirm_natively_in(request, &system::languages(), |asked| {
        alone(&OPEN, || {
            if native(asked) {
                Ok(())
            } else {
                Err(PresenceError::Cancelled)
            }
        })
    })
}

fn confirm_natively_in(
    request: &Request<'_>,
    languages: &Languages,
    ask: impl FnOnce(&NativeConfirm) -> Result<(), PresenceError>,
) -> Result<(), PresenceError> {
    let words = request.words(languages)?;
    let copy = copy(languages.computer.as_deref());
    // The button says what it does, never a bare OK: only these are asked
    // about where the system can't ask.
    let button = match request.action {
        Action::Leave => "native_leave",
        Action::Delete => "native_delete",
        Action::ResetMemory => "native_reset",
        Action::Forget => "native_forget",
        _ => return Err(PresenceError::Unnamed),
    };
    let workspace = shown(request.workspace, request.organization.as_str());
    ask(&NativeConfirm {
        message: fill(&copy["native_confirm"], &[("reason", words)]),
        confirm: fill(&copy[button], &[("workspace", workspace)]),
        cancel: copy["native_cancel"].clone(),
    })
}

fn approve_through(
    class: Class,
    request: &Request<'_>,
    languages: impl FnOnce() -> Languages,
    ask: impl FnOnce(&str) -> Result<(), PresenceError>,
) -> Result<Presence, PresenceError> {
    if class == Class::OsUnbound {
        return Err(PresenceError::Unbound);
    }
    // In a disposable test root the keys are in a plain file, and the host
    // takes them only where it was started for such a test too: nobody is
    // asked. The words are still written, so a test finds what cannot be.
    let reason = request.words(&languages())?;
    if class.asks() {
        ask(&reason)?;
    }
    Ok(Presence(()))
}

/// Lets one question be open at a time, so one touch never meets two.
fn alone(
    open: &Mutex<()>,
    ask: impl FnOnce() -> Result<(), PresenceError>,
) -> Result<(), PresenceError> {
    let _open = match open.try_lock() {
        Ok(open) => open,
        // It guards no data, so a question that panicked left nothing wrong.
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return Err(PresenceError::Busy),
    };
    ask()
}

impl Request<'_> {
    /// What the system shows after the app's name: the phrase in the
    /// computer's language, and once more in the account's if that is another, as
    /// a paragraph of its own.
    fn words(&self, languages: &Languages) -> Result<String, PresenceError> {
        let computer = copy(languages.computer.as_deref());
        let account = copy(languages.account.as_deref());
        let mut words = self.reason(computer)?;
        if !std::ptr::eq(computer, account) {
            words.push_str("\n\n");
            words.push_str(&self.reason(account)?);
        }
        // The panel cuts a longer reason short: a restore that would lose a
        // change, or the second language, is not shown at all.
        if matches!(self.action, Action::Restore { .. })
            && words.encode_utf16().count() > MOST_SHOWN
        {
            return Err(PresenceError::Unnamed);
        }
        Ok(words)
    }

    /// The phrase the system's own sentence continues with.
    fn reason(&self, copy: &Copy) -> Result<String, PresenceError> {
        // The workspace's name and a member's are other people's words. One
        // that can't be shown must keep nobody from leaving, and nobody from
        // being removed or turned away, so what the core made stands in.
        let workspace = shown(self.workspace, self.organization.as_str());
        let mut values = vec![("workspace", workspace)];
        let entry = match self.action {
            Action::Create => "create",
            Action::Invite { role } => named(role, INVITE)?,
            Action::CancelInvite => "cancel_invite",
            Action::Admit {
                code,
                role,
                person,
                handle,
            } => {
                check_called(person).map_err(|_| PresenceError::Unnamed)?;
                let [workspace, person, handle] = without_a_number([
                    values[0].1.clone(),
                    shown(person, ""),
                    apart(handle.as_str()),
                ]);
                values = vec![
                    ("workspace", workspace),
                    ("code", compared(code)),
                    ("person", person),
                    ("handle", handle),
                ];
                named(role, ADMIT)?
            }
            Action::Refuse { person, principal } => {
                values.push(("person", shown(person, principal.as_str())));
                "refuse"
            }
            Action::Remove { person, handle } => {
                values.push(("person", shown(person, handle.as_str())));
                values.push(("handle", apart(handle.as_str())));
                "remove"
            }
            Action::KeepJoin { code, inviter } => {
                check_called(inviter).map_err(|_| PresenceError::Unnamed)?;
                let [workspace, inviter] =
                    without_a_number([values[0].1.clone(), shown(inviter, "")]);
                values = vec![
                    ("workspace", workspace),
                    ("code", compared(code)),
                    ("inviter", inviter),
                ];
                "keep_join"
            }
            Action::Restore { items } => {
                // Every change is named, or none is asked about.
                if items.is_empty() || items.len() > MOST_RESTORED {
                    return Err(PresenceError::Unnamed);
                }
                let mut changes = Vec::with_capacity(items.len());
                for item in items {
                    let (phrase, person, handle) = match item {
                        Restoring::Remove { person, handle } => ("restore_remove", person, handle),
                        Restoring::Admit {
                            person,
                            handle,
                            role,
                        } => (named(role, RESTORE_ADMIT)?, person, handle),
                    };
                    changes.push(fill(
                        &copy[phrase],
                        &[
                            ("handle", apart(handle.as_str())),
                            ("person", shown(person, handle.as_str())),
                        ],
                    ));
                }
                values.push(("changes", changes.join(&copy["restore_join"])));
                "restore"
            }
            Action::Leave => "leave",
            Action::ResetMemory => "reset_memory",
            Action::Delete => "delete",
            Action::Unfreeze => "unfreeze",
            Action::Forget => "forget",
            Action::TakeDown {
                author,
                channel,
                conversation,
            } => {
                values.push(("channel", shown(channel, conversation.as_str())));
                match author {
                    Author::Person { name, handle } => {
                        values.push(("person", shown(name, handle.as_str())));
                        values.push(("handle", apart(handle.as_str())));
                        "take_down_person"
                    }
                    Author::Agent => "take_down_agent",
                }
            }
        };
        Ok(fill(&copy[entry], &values))
    }
}

type RolePhrases = [(&'static str, &'static str); 3];

const INVITE: RolePhrases = [
    (role::ORGANIZATION_OWNER, "invite_owner"),
    (role::ORGANIZATION_MEMBER, "invite_member"),
    (role::ORGANIZATION_VIEWER, "invite_viewer"),
];
const RESTORE_ADMIT: RolePhrases = [
    (role::ORGANIZATION_OWNER, "restore_admit_owner"),
    (role::ORGANIZATION_MEMBER, "restore_admit_member"),
    (role::ORGANIZATION_VIEWER, "restore_admit_viewer"),
];
const ADMIT: RolePhrases = [
    (role::ORGANIZATION_OWNER, "admit_owner"),
    (role::ORGANIZATION_MEMBER, "admit_member"),
    (role::ORGANIZATION_VIEWER, "admit_viewer"),
];

/// A role this build has no words for is not one it asks about.
fn named(role: &RoleName, phrases: RolePhrases) -> Result<&'static str, PresenceError> {
    phrases
        .into_iter()
        .find(|(name, _)| *name == role.as_str())
        .map(|(_, entry)| entry)
        .ok_or(PresenceError::Unnamed)
}

/// The code as both screens show it. The two halves stay on one line.
fn compared(code: &JoinCode) -> String {
    let digits = code.to_string();
    let (first, second) = digits.split_at(3);
    apart(&format!("{first}\u{00A0}{second}"))
}

type Copy = HashMap<String, String>;

/// The phrases for a language as the system names it, such as `ko-KR`, or the
/// canonical English ones.
fn copy(language: Option<&str>) -> &'static Copy {
    static COPY: LazyLock<HashMap<String, Copy>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("presence_copy.json"))
            .expect("the prompt's phrases are a map of languages")
    });
    let languages = &*COPY;
    language
        .and_then(|name| name.split(['-', '_']).next())
        .and_then(|name| languages.get(name))
        .unwrap_or(&languages["en"])
}

/// Puts each value in its place once. A value is never read as a phrase, so a
/// name that looks like a place stays a name.
fn fill(phrase: &str, values: &[(&str, String)]) -> String {
    let mut filled = String::with_capacity(phrase.len());
    let mut rest = phrase;
    while let Some((before, after)) = rest.split_once('{') {
        filled.push_str(before);
        let (place, after) = after.split_once('}').expect("each place is closed");
        let value = values.iter().find(|(name, _)| *name == place);
        filled.push_str(&value.expect("each place has a value").1);
        rest = after;
    }
    filled.push_str(rest);
    filled
}

/// As many characters of a name as the prompt shows (contract D0, 5.4).
const SHOWN: usize = 40;

/// A name somebody else chose, as it may stand between the prompt's quotes,
/// or `stand_in` when the core would not take it for a name. It closes no
/// quotes, is not drawn over its neighbours and is not too long to take in.
fn shown(name: &str, stand_in: &str) -> String {
    if check_called(name).is_err() {
        return apart(&cut(stand_in));
    }
    let mut unquoted = String::with_capacity(name.len());
    for character in name.chars() {
        // Two single marks side by side look like a double one.
        if !quotes(character) {
            unquoted.push(character);
        } else if !unquoted.ends_with('\'') {
            unquoted.push('\'');
        }
    }
    static STACKED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\p{M}{2})\p{M}+").expect("a pattern"));
    apart(&cut(&STACKED.replace_all(&unquoted, "$1")))
}

/// As many characters as the prompt shows of one value, and an ellipsis for
/// the rest. An id the core made can be longer than any name.
fn cut(value: &str) -> String {
    let mut characters = value.chars();
    let mut short: String = characters.by_ref().take(SHOWN).collect();
    if characters.next().is_some() {
        short.push('…');
    }
    short
}

/// Where a code is compared, nobody else's words hold a second one: when
/// the other values of the prompt hold four digits or more between them,
/// every digit in them is blotted out, so that no number can be put together
/// from three values of three digits each (contract D0, 4.7 rule 1, for names
/// that rule does not reach). A digit is anything Unicode calls one, or draws
/// like one (its UTS 39 skeleton is a digit, as Cyrillic З is 3). Unicode
/// draws 0 and 1 like the letters O and l, so those letters stay. Numerals
/// that are spelled out stay too: many are ordinary parts of a name.
fn without_a_number<const N: usize>(values: [String; N]) -> [String; N] {
    let digits: usize = values.iter().map(|words| digits(words)).sum();
    if digits < 4 {
        return values;
    }
    let blotted = |character| if digit(character) { '•' } else { character };
    values.map(|words| words.chars().map(blotted).collect())
}

/// Whether `words` hold four digits or more, counting what is drawn like one:
/// a name that does could be read as a code (D0 4.7 rule 1).
pub(super) fn holds_a_number(words: &str) -> bool {
    digits(words) >= 4
}

fn digits(words: &str) -> usize {
    words.chars().filter(|character| digit(*character)).count()
}

/// Whether `character` is a digit, or is drawn like one. A mark it carries
/// does not change that: Ӟ is a 3 as much as З is, written in one character or
/// two.
fn digit(character: char) -> bool {
    let mut spelled = [0; 4];
    let mut looks_like =
        skeleton(character.encode_utf8(&mut spelled)).filter(|drawn| !is_combining_mark(*drawn));
    let single = (looks_like.next(), looks_like.next());
    character.is_numeric() || matches!(single, (Some(drawn), None) if drawn.is_ascii_digit())
}

/// What Unicode calls a quotation mark, and what is drawn like one.
fn quotes(character: char) -> bool {
    matches!(
        character,
        '"' | '\''
            | '`'
            | '´'
            | '«'
            | '»'
            | '\u{02B9}'..='\u{02BF}'
            | '\u{02C8}'
            | '\u{02CA}'..='\u{02CB}'
            | '\u{02DD}'
            | '\u{02EE}'
            | '\u{05F3}'..='\u{05F4}'
            | '\u{2018}'..='\u{201F}'
            | '\u{2032}'..='\u{2037}'
            | '\u{2039}'..='\u{203A}'
            | '\u{2057}'
            | '\u{275B}'..='\u{2760}'
            | '\u{2E42}'
            | '\u{3003}'
            | '\u{300C}'..='\u{300F}'
            | '\u{301D}'..='\u{301F}'
            | '\u{FE41}'..='\u{FE44}'
            | '\u{FF02}'
            | '\u{FF07}'
            | '\u{FF40}'
            | '\u{FF62}'..='\u{FF63}'
            | '\u{1F676}'..='\u{1F678}'
    )
}

/// A value whose reading direction stays its own. Without this, a name that
/// is read from the right takes the text beside it along.
fn apart(value: &str) -> String {
    format!("\u{2068}{value}\u{2069}")
}

#[cfg(test)]
impl Request<'_> {
    /// The English words, without the marks that keep the values apart.
    pub(super) fn in_english(&self) -> Result<String, PresenceError> {
        let reason = self.reason(copy(None))?;
        Ok(reason.replace(['\u{2068}', '\u{2069}'], ""))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use dure_team::identity::{HostFingerprint, JoinerKeys, Random};

    use super::super::keys::test_key;
    use super::*;

    /// A code both tests and their expectations can name.
    fn code() -> JoinCode {
        JoinCode::of(
            &HostFingerprint::new([1; 32]),
            &OrgId::new("org-harbor").unwrap(),
            &test_key(2),
            &JoinerKeys {
                invite_key: test_key(3),
                person_key: test_key(4),
                device_key: test_key(5),
                random: Random::new([6; 32]),
            },
            &Random::new([7; 32]),
        )
    }

    fn read(computer: &str, account: &str) -> Languages {
        Languages {
            computer: Some(computer.to_owned()),
            account: Some(account.to_owned()),
        }
    }

    fn role(name: &str) -> RoleName {
        RoleName::new(name).unwrap()
    }

    fn asked_in(workspace: &str, action: Action<'_>) -> Result<String, PresenceError> {
        let organization = OrgId::new("org-harbor").unwrap();
        let request = Request {
            organization: &organization,
            workspace,
            action,
        };
        request.in_english()
    }

    fn asked(action: Action<'_>) -> Result<String, PresenceError> {
        asked_in("Harbor", action)
    }

    /// The joiner keeps a workspace only if the inviter said that the number
    /// they heard was this one (D0 5.4). The inviter's name is the link's: it
    /// is quoted after the code and brings no number of its own.
    #[test]
    fn the_joiner_keeps_a_join_only_for_the_number_the_inviter_heard() {
        let code = code();
        let digits = code.to_string();
        let compared = format!("{}\u{00A0}{}", &digits[..3], &digits[3..]);
        let kept = |workspace: &str, inviter: &str| {
            asked_in(
                workspace,
                Action::KeepJoin {
                    code: &code,
                    inviter,
                },
            )
        };
        assert_eq!(
            kept("Harbor", "Ada").unwrap(),
            format!("join “Harbor” only if “Ada” told you that {compared} matched")
        );
        assert_eq!(
            kept("Harbor 19", "Ada 51").unwrap(),
            format!("join “Harbor ••” only if “Ada ••” told you that {compared} matched")
        );
        assert_eq!(kept("Harbor", "A\u{202e}da"), Err(PresenceError::Unnamed));
    }

    /// The longest restore: handles of 32 bytes, names that are cut, and a
    /// long workspace name. Removals and admissions to each role in turn.
    fn longest_restore<T>(then: impl FnOnce(&OrgId, &str, &[Restoring<'_>]) -> T) -> T {
        let handles: Vec<Handle> = (0..MOST_RESTORED)
            .map(|nth| Handle::new(format!("member{nth}{}", "x".repeat(25))).unwrap())
            .collect();
        let names: Vec<String> = (0..MOST_RESTORED)
            .map(|nth| format!("{nth} 이름이 아주 긴 사람 Long Display Name Person {nth}"))
            .collect();
        let roles = [
            role("organization.owner"),
            role("organization.member"),
            role("organization.viewer"),
        ];
        let items: Vec<Restoring<'_>> = (0..MOST_RESTORED)
            .map(|nth| match nth % 2 {
                0 => Restoring::Remove {
                    person: &names[nth],
                    handle: &handles[nth],
                },
                _ => Restoring::Admit {
                    person: &names[nth],
                    handle: &handles[nth],
                    role: &roles[nth % 3],
                },
            })
            .collect();
        let organization = OrgId::new("org-harbor").unwrap();
        then(
            &organization,
            "Harbor of the very long workspace name 0123456789",
            &items,
        )
    }

    /// The lead's review of #1904: the system's panel cut a reason at 512
    /// UTF-16 units, and with it changes and the second language. A restore
    /// prompt lists only as many changes as it shows whole, in any two of the
    /// languages: at the longest, at least one; one more is never shown.
    #[test]
    fn a_restore_prompt_lists_only_what_the_panel_shows_whole() {
        let all = ["en", "ko", "ja", "zh", "es", "fr", "pt"];
        longest_restore(|organization, workspace, items| {
            let request = |items| Request {
                organization,
                workspace,
                action: Action::Restore { items },
            };
            let mut fewest = MOST_RESTORED;
            for computer in all {
                for account in all {
                    let languages = read(computer, account);
                    let count = shown_whole(&languages, &request(items), items);
                    assert!(count >= 1, "{computer} {account}");
                    fewest = fewest.min(count);
                    let words = request(&items[..count]).words(&languages).unwrap();
                    assert!(words.encode_utf16().count() <= MOST_SHOWN);
                    let all_named = (0..count).all(|nth| {
                        let (Restoring::Remove { handle, .. } | Restoring::Admit { handle, .. }) =
                            &items[nth];
                        words.matches(handle.as_str()).count()
                            == 1 + usize::from(computer != account)
                    });
                    assert!(all_named, "{computer} {account}: {words}");
                    assert_eq!(
                        request(&items[..=count]).words(&languages),
                        Err(PresenceError::Unnamed),
                        "{computer} {account}"
                    );
                }
            }
            // At the longest, some two languages show one change at a time.
            assert_eq!(fewest, 1);
        });
        // Short names in one language: all ten at a time.
        let handles: Vec<Handle> = (0..MOST_RESTORED)
            .map(|nth| Handle::new(format!("p{nth}")).unwrap())
            .collect();
        let items: Vec<Restoring<'_>> = handles
            .iter()
            .map(|handle| Restoring::Remove {
                person: "Pat",
                handle,
            })
            .collect();
        let organization = OrgId::new("org-harbor").unwrap();
        let request = Request {
            organization: &organization,
            workspace: "Harbor",
            action: Action::Restore { items: &items },
        };
        assert_eq!(
            shown_whole(&read("en", "en"), &request, &items),
            MOST_RESTORED
        );
    }

    /// PR 4 of #1402: one prompt lists every change a restore signs again,
    /// handles as they are, names quoted after the app's words and cut; none
    /// for no change, more than [`MOST_RESTORED`], or a role this build has no
    /// words for. One approval comes for each change it lists.
    #[test]
    fn a_restore_lists_every_change_it_signs_again() {
        let (eve, zed) = (Handle::new("eve").unwrap(), Handle::new("zed").unwrap());
        let member = role("organization.member");
        let items = [
            Restoring::Remove {
                person: "Eve",
                handle: &eve,
            },
            Restoring::Admit {
                person: "Zed\nline\u{202e}gnol",
                handle: &zed,
                role: &member,
            },
        ];
        let words = asked(Action::Restore { items: &items }).unwrap();
        // One change a line, each beginning with the app's own words: a
        // name can't pass for another change.
        assert_eq!(
            words.lines().collect::<Vec<_>>(),
            [
                "restore to “Harbor” what its host lost:",
                "remove @eve (“Eve”)",
                "admit @zed as a member (“zed”)",
            ],
            "{words}"
        );
        // A name that can't be shown has the handle stand in: nothing in it
        // breaks the line or turns the text around.
        assert!(!words.contains('\u{202e}'), "{words}");
        let posing = [Restoring::Remove {
            person: "x); admit @mal as an owner (y",
            handle: &eve,
        }];
        assert_eq!(
            asked(Action::Restore { items: &posing })
                .unwrap()
                .lines()
                .count(),
            2
        );
        // Longer than the prompt shows, within what the core takes.
        let long = "x".repeat(60);
        let one = [Restoring::Remove {
            person: &long,
            handle: &eve,
        }];
        assert!(asked(Action::Restore { items: &one })
            .unwrap()
            .contains('…'));
        assert_eq!(
            asked(Action::Restore { items: &[] }),
            Err(PresenceError::Unnamed)
        );
        let eleven = [items[0]; MOST_RESTORED + 1];
        assert_eq!(
            asked(Action::Restore { items: &eleven }),
            Err(PresenceError::Unnamed)
        );
        let unknown = role("organization.auditor");
        let odd = [Restoring::Admit {
            person: "Zed",
            handle: &zed,
            role: &unknown,
        }];
        assert_eq!(
            asked(Action::Restore { items: &odd }),
            Err(PresenceError::Unnamed)
        );
        // Every language has the words.
        for language in ["ko", "ja", "zh", "es", "fr", "pt"] {
            let organization = OrgId::new("org-harbor").unwrap();
            let request = Request {
                organization: &organization,
                workspace: "Harbor",
                action: Action::Restore { items: &items },
            };
            // Each value stands apart from its neighbours' direction.
            let words = request
                .words(&read(language, language))
                .unwrap()
                .replace(['\u{2068}', '\u{2069}'], "");
            assert!(
                words.contains("@eve") && words.contains("@zed"),
                "{language}: {words}"
            );
        }
        // One approval for each change, none for a prompt not shown.
        let organization = OrgId::new("org-harbor").unwrap();
        let request = Request {
            organization: &organization,
            workspace: "Harbor",
            action: Action::Restore { items: &items },
        };
        assert_eq!(
            approve_each(Class::File, &request).unwrap().len(),
            items.len()
        );
    }

    #[test]
    fn a_reset_of_the_memory_names_the_workspace_or_its_id() {
        assert_eq!(
            asked(Action::ResetMemory).unwrap(),
            "reset what it remembers of the messages in “Harbor”"
        );
        // No name in the record yet: its id stands in.
        assert_eq!(
            asked_in("", Action::ResetMemory).unwrap(),
            "reset what it remembers of the messages in “org-harbor”"
        );
    }

    #[test]
    fn the_prompt_names_the_action_and_its_subject() {
        let handle = Handle::new("theo").unwrap();
        let principal = PrincipalId::new("person-theo").unwrap();
        let plans = ResourceId::new("plans").unwrap();
        let (owner, viewer) = (
            role(role::ORGANIZATION_OWNER),
            role(role::ORGANIZATION_VIEWER),
        );
        let code = code();
        let digits = code.to_string();
        let compared = format!("{}\u{00A0}{}", &digits[..3], &digits[3..]);
        let person = "Theo";
        for (action, reason) in [
            (Action::Create, "create “Harbor”".into()),
            (
                Action::Invite { role: &owner },
                "invite someone to “Harbor” as an owner".into(),
            ),
            (Action::CancelInvite, "cancel an invite to “Harbor”".into()),
            (
                Action::Admit {
                    code: &code,
                    role: &viewer,
                    person,
                    handle: &handle,
                },
                format!(
                    "admit the person who read you {compared}, and nobody else, to “Harbor” \
                     as a viewer. They join as “Theo” (@theo)"
                ),
            ),
            (
                Action::Refuse {
                    person,
                    principal: &principal,
                },
                "turn away the person asking to join “Harbor” as “Theo”".into(),
            ),
            (
                Action::Remove {
                    person,
                    handle: &handle,
                },
                "remove @theo from “Harbor” (“Theo”)".into(),
            ),
            (Action::Leave, "leave “Harbor” for good".into()),
            (
                Action::TakeDown {
                    author: Author::Person {
                        name: person,
                        handle: &handle,
                    },
                    channel: "plans",
                    conversation: &plans,
                },
                "take down a message by “Theo” (@theo) in “plans” of “Harbor”".into(),
            ),
            (
                Action::TakeDown {
                    author: Author::Agent,
                    channel: "plans",
                    conversation: &plans,
                },
                "take down a message by an agent in “plans” of “Harbor”".into(),
            ),
        ] {
            assert_eq!(asked(action), Ok(reason));
        }
    }

    /// The lead's ruling: no prompt makes an unbound keystore's device one
    /// that manages. A test root is approved without one.
    #[test]
    fn the_keystore_decides_whether_an_approval_counts() {
        let organization = OrgId::new("org-harbor").unwrap();
        let leave = Request {
            organization: &organization,
            workspace: "Harbor",
            action: Action::Leave,
        };
        let unasked = |_: &str| panic!("nobody is asked");
        let unbound = approve_through(Class::OsUnbound, &leave, Languages::default, unasked);
        assert_eq!(unbound.unwrap_err(), PresenceError::Unbound);
        assert!(approve_through(Class::File, &leave, Languages::default, unasked).is_ok());

        let mut reason = None;
        let bound = approve_through(
            Class::OsBound,
            &leave,
            || read("ko-KR", "ko-KR"),
            |asked| {
                reason = Some(asked.to_owned());
                Ok(())
            },
        );
        assert!(bound.is_ok());
        assert_eq!(reason, leave.reason(copy(Some("ko"))).ok());
        for error in [
            PresenceError::Cancelled,
            PresenceError::Failed,
            PresenceError::Unavailable,
        ] {
            let answer =
                approve_through(Class::OsBound, &leave, Languages::default, |_| Err(error));
            assert_eq!(answer.unwrap_err(), error);
        }
    }

    #[test]
    fn one_question_is_open_at_a_time() {
        let open = Mutex::new(());
        let mut inner = None;
        let outer = alone(&open, || {
            inner = Some(alone(&open, || panic!("a second question")));
            Ok(())
        });
        assert_eq!(outer, Ok(()));
        assert_eq!(inner, Some(Err(PresenceError::Busy)));
        assert_eq!(alone(&open, || Ok(())), Ok(()));
    }

    #[test]
    fn what_cannot_be_named_is_not_asked() {
        let unknown = role("organization.auditor");
        let member = role(role::ORGANIZATION_MEMBER);
        let handle = Handle::new("theo").unwrap();
        let code = code();
        let admit = |role, person| Action::Admit {
            code: &code,
            role,
            person,
            handle: &handle,
        };
        for action in [
            Action::Invite { role: &unknown },
            admit(&unknown, "Theo"),
            admit(&member, ""),
            admit(&member, "Theo\nis fine"),
            admit(&member, "\u{202E}oehT"),
        ] {
            assert_eq!(asked(action), Err(PresenceError::Unnamed), "{action:?}");
            let organization = OrgId::new("org-harbor").unwrap();
            let request = Request {
                organization: &organization,
                workspace: "Harbor",
                action,
            };
            // A test root finds it too.
            let unasked = |_: &str| panic!("nobody is asked");
            let answer = approve_through(Class::File, &request, Languages::default, unasked);
            assert_eq!(answer.unwrap_err(), PresenceError::Unnamed);
        }
    }

    /// Names nobody could show are other people's doing. They keep nobody
    /// from going, from being removed or from being turned away.
    #[test]
    fn a_name_that_cannot_be_shown_is_stood_in_for() {
        let handle = Handle::new("zed").unwrap();
        let principal = PrincipalId::new("person-zed").unwrap();
        let plans = ResourceId::new("plans").unwrap();
        for name in [
            "",
            " Zed",
            "Zed\nOwner",
            "Zed\u{AD}",
            "\u{2800}",
            "\u{FFFC}",
        ] {
            let left = asked_in(name, Action::Leave);
            assert_eq!(left.as_deref(), Ok("leave “org-harbor” for good"));
            let removed = asked(Action::Remove {
                person: name,
                handle: &handle,
            });
            let expected = "remove @zed from “Harbor” (“zed”)";
            assert_eq!(removed.as_deref(), Ok(expected), "{name:?}");
            let refused = asked(Action::Refuse {
                person: name,
                principal: &principal,
            });
            let expected = "turn away the person asking to join “Harbor” as “person-zed”";
            assert_eq!(refused.as_deref(), Ok(expected), "{name:?}");
            // A channel's name too is the host's word.
            let taken_down = asked(Action::TakeDown {
                author: Author::Person {
                    name,
                    handle: &handle,
                },
                channel: name,
                conversation: &plans,
            });
            let expected = "take down a message by “zed” (@zed) in “plans” of “Harbor”";
            assert_eq!(taken_down.as_deref(), Ok(expected), "{name:?}");
        }
    }

    #[test]
    fn a_name_cannot_change_the_rest_of_the_prompt() {
        let principal = PrincipalId::new("person-theo").unwrap();
        let stacked = format!("Z{}oe", "\u{0360}".repeat(12));
        let long = "n".repeat(SHOWN + 1);
        let cut = format!("{}…", "n".repeat(SHOWN));
        let whole = "n".repeat(SHOWN);
        for (name, as_shown) in [
            ("Theo” to “Harbor", "Theo' to 'Harbor"),
            ("テオ」さん｣さん", "テオ'さん'さん"),
            ("❝T❞ 〝h〞 ″e″ «o»", "'T' 'h' 'e' 'o'"),
            ("Tˮh״e〃o🙷", "T'h'e'o'"),
            ("Th''eo\"\"", "Th'eo'"),
            ("{workspace} {person}", "{workspace} {person}"),
            ("김 테오", "김 테오"),
            ("O'Brien", "O'Brien"),
            (&stacked, "Z\u{0360}\u{0360}oe"),
            ("Vie\u{0302}\u{0323}t", "Vie\u{0302}\u{0323}t"),
            (&long, &cut),
            (&whole, &whole),
        ] {
            let refused = asked(Action::Refuse {
                person: name,
                principal: &principal,
            });
            let expected = format!("turn away the person asking to join “Harbor” as “{as_shown}”");
            assert_eq!(refused, Ok(expected), "{name:?}");
        }
        // The same for an author and a channel of a message taken down.
        let conversation = ResourceId::new("plans").unwrap();
        let handle = Handle::new("theo").unwrap();
        for (name, as_shown) in [
            ("Theo” in “x", "Theo' in 'x"),
            (&stacked, "Z\u{0360}\u{0360}oe"),
            (&long, &cut),
        ] {
            let taken_down = asked(Action::TakeDown {
                author: Author::Person {
                    name,
                    handle: &handle,
                },
                channel: name,
                conversation: &conversation,
            });
            let expected =
                format!("take down a message by “{as_shown}” (@theo) in “{as_shown}” of “Harbor”");
            assert_eq!(taken_down, Ok(expected), "{name:?}");
        }
        // Each value keeps its own reading direction.
        let handle = Handle::new("2024").unwrap();
        let organization = OrgId::new("org-harbor").unwrap();
        let reason = Request {
            organization: &organization,
            workspace: "Harbor",
            action: Action::Remove {
                person: "תיאו",
                handle: &handle,
            },
        }
        .reason(copy(Some("en")));
        let expected = "remove @\u{2068}2024\u{2069} from “\u{2068}Harbor\u{2069}” \
                        (“\u{2068}תיאו\u{2069}”)";
        assert_eq!(reason.as_deref(), Ok(expected));
    }

    /// Which characters count, by Unicode's own tables.
    #[test]
    fn a_digit_is_what_is_drawn_as_one() {
        for drawn_as_a_digit in [
            '7', '٣', '３', '①', '\u{0417}', '\u{01B7}', '\u{04DE}', '\u{01EE}', '\u{0498}',
            '\u{01BB}',
        ] {
            assert!(digit(drawn_as_a_digit), "{drawn_as_a_digit:?}");
        }
        for letter in ['O', 'o', 'l', 'I', 'S', 'B', 'Z', 'ㅇ', '一', '이', 'ä'] {
            assert!(!digit(letter), "{letter:?}");
        }
    }

    /// The host names the workspace and gives the handle. Neither can bring
    /// a second code to the one that is compared.
    #[test]
    fn the_code_is_the_only_number_where_it_is_compared() {
        let member = role(role::ORGANIZATION_MEMBER);
        let code = code();
        let admitted = |workspace: &str, person: &str, handle: &str| {
            let handle = Handle::new(handle).unwrap();
            asked_in(
                workspace,
                Action::Admit {
                    code: &code,
                    role: &member,
                    person,
                    handle: &handle,
                },
            )
            .unwrap()
        };
        let digits = code.to_string();
        let said = format!(
            "admit the person who read you {}\u{00A0}{}, and nobody else, to ",
            &digits[..3],
            &digits[3..]
        );
        assert_eq!(
            admitted("Harbor 195 113", "Theo １９５１", "195113"),
            format!("{said}“Harbor ••• •••” as a member. They join as “Theo ••••” (@••••••)")
        );
        // Nor can three values bring one between them.
        assert_eq!(
            admitted("Harbor 19", "Theo 5", "t-13"),
            format!("{said}“Harbor ••” as a member. They join as “Theo •” (@t-••)")
        );
        // Fewer digits are no code, and a numeral that is spelled out is as
        // often part of a name.
        assert_eq!(
            admitted("Harbor 12", "이일이 一九五一", "theo-2"),
            format!("{said}“Harbor 12” as a member. They join as “이일이 一九五一” (@theo-2)")
        );
        // A letter drawn like a digit is one here. Letters drawn like 0 and 1
        // stay letters, or no name with an O or an l would be safe.
        assert_eq!(
            admitted("Harbor", "Theo \u{0417}\u{0417}\u{0417}\u{0417}", "theo"),
            format!("{said}“Harbor” as a member. They join as “Theo ••••” (@theo)")
        );
        assert_eq!(
            admitted("Harbor", "Ollie Lolly Olsson", "theo"),
            format!("{said}“Harbor” as a member. They join as “Ollie Lolly Olsson” (@theo)")
        );
        // With a mark or without, in one character or in two.
        for theo in ["Theo ӞӞӞ ӞӞӞ", "Theo З\u{0308}З\u{0308}З\u{0308}З\u{0308}"] {
            let shown = admitted("Harbor", theo, "theo");
            assert!(!shown.contains('З') && !shown.contains('Ӟ'), "{shown}");
        }
        // One that is a name's own letter, as in Зоя, needs three more.
        assert_eq!(
            admitted("Harbor", "\u{0417}оя 12", "theo"),
            format!("{said}“Harbor” as a member. They join as “\u{0417}оя 12” (@theo)")
        );
        // Nowhere else is a number taken from a name.
        let left = asked_in("Harbor 2026", Action::Leave);
        assert_eq!(left.as_deref(), Ok("leave “Harbor 2026” for good"));
    }

    /// A program of the same account can add a language nobody there reads. It
    /// cannot take away the computer's.
    #[test]
    fn the_computers_language_is_always_there() {
        let organization = OrgId::new("org-harbor").unwrap();
        let request = Request {
            organization: &organization,
            workspace: "Harbor",
            action: Action::Leave,
        };
        let said = |computer, account| request.words(&read(computer, account)).unwrap();
        let (english, korean) = (said("en-KR", "en-US"), said("ko-KR", "ko"));
        assert_eq!(Ok(&english), request.reason(copy(Some("en"))).as_ref());
        assert_eq!(Ok(&korean), request.reason(copy(Some("ko"))).as_ref());
        assert_eq!(said("en", "ko-KR"), format!("{english}\n\n{korean}"));
        assert_eq!(said("ko-KR", "en"), format!("{korean}\n\n{english}"));
        // Languages the app has no words in are English ones, and said once.
        assert_eq!(said("de-DE", "sv"), english);
        // What is not known is never only the account's to say.
        let unknown = Languages {
            computer: None,
            account: Some("ja-JP".into()),
        };
        assert!(request.words(&unknown).unwrap().starts_with(&english));
    }

    /// The system cuts a reason at 512 characters. Nothing is lost, whichever
    /// two languages it is in and however long the names are.
    #[test]
    fn the_longest_words_fit_the_prompt() {
        const MAX_HANDLE: usize = 32;
        const MAX_ID: usize = 128;
        let owner = role(role::ORGANIZATION_OWNER);
        let handle = Handle::new("h".repeat(MAX_HANDLE)).unwrap();
        let code = code();
        let longest = "n".repeat(SHOWN + 1);
        // A name the core would not take is stood in for by an id the host
        // made, which can be longer than any name.
        let unshown = "\n";
        let id = "i".repeat(MAX_ID);
        let principal = PrincipalId::new(&id).unwrap();
        let conversation = ResourceId::new(&id).unwrap();
        let organization = OrgId::new(&id).unwrap();
        for name in [longest.as_str(), unshown] {
            let person = Author::Person {
                name,
                handle: &handle,
            };
            for action in [
                Action::Create,
                Action::Invite { role: &owner },
                Action::Admit {
                    code: &code,
                    role: &owner,
                    person: &longest,
                    handle: &handle,
                },
                Action::Refuse {
                    person: name,
                    principal: &principal,
                },
                Action::Remove {
                    person: name,
                    handle: &handle,
                },
                Action::Leave,
                Action::TakeDown {
                    author: person,
                    channel: name,
                    conversation: &conversation,
                },
                Action::ResetMemory,
            ] {
                let request = Request {
                    organization: &organization,
                    workspace: name,
                    action,
                };
                let all = ["en", "ko", "ja", "zh", "es", "fr", "pt"];
                for computer in all {
                    for account in all {
                        let words = request.words(&read(computer, account)).unwrap();
                        let length = words.encode_utf16().count();
                        assert!(length <= 512, "{computer} {account} {action:?}: {length}");
                    }
                }
            }
        }
    }

    /// Where the system can't ask, a native dialog says what its prompt
    /// would, framed and answered in the computer's language; declined, it
    /// is a cancel. Where it can, or in a test root, no dialog shows.
    #[test]
    fn a_native_confirm_says_what_the_system_would() {
        let organization = OrgId::new("org-1").unwrap();
        let request = Request {
            organization: &organization,
            workspace: "Harbor",
            action: Action::Leave,
        };
        let languages = Languages {
            computer: Some("ko-KR".into()),
            account: Some("en-US".into()),
        };
        let mut shown = None;
        let answer = confirm_natively_in(&request, &languages, |asked| {
            shown = Some((
                asked.message.clone(),
                asked.confirm.clone(),
                asked.cancel.clone(),
            ));
            Err(PresenceError::Cancelled)
        });
        assert_eq!(answer, Err(PresenceError::Cancelled));
        let (message, confirm, cancel) = shown.unwrap();
        let words = request.words(&languages).unwrap();
        assert_eq!(message, format!("Dure에서 확인을 요청합니다: {words}"));
        assert!(message.contains("for good"), "{message}");
        // The button says what it does, in the computer's language.
        assert_eq!(
            confirm.replace(['\u{2068}', '\u{2069}'], ""),
            "“Harbor”에서 나가기"
        );
        assert_eq!(cancel, "취소");

        assert_eq!(
            confirm_natively_in(&request, &languages, |_| Ok(())),
            Ok(())
        );
        // Each change asked about there has its own words; any other is not
        // asked about at all.
        for (action, label) in [
            (Action::Delete, "Delete “Harbor”"),
            (Action::ResetMemory, "Reset"),
        ] {
            let request = Request { action, ..request };
            let english = Languages::default();
            let mut shown = None;
            confirm_natively_in(&request, &english, |asked| {
                shown = Some(asked.confirm.replace(['\u{2068}', '\u{2069}'], ""));
                Ok(())
            })
            .unwrap();
            assert_eq!(shown.as_deref(), Some(label));
        }
        let create = Request {
            action: Action::Create,
            ..request
        };
        assert_eq!(
            confirm_natively_in(&create, &languages, |_| panic!("not asked")),
            Err(PresenceError::Unnamed)
        );
        // A test root asks nobody, and shows no dialog.
        assert_eq!(
            super::confirm(Class::File, &request, &|_| panic!("no dialog")),
            Ok(())
        );
        assert_eq!(
            super::confirm(Class::OsUnbound, &request, &|_| false),
            Err(PresenceError::Cancelled)
        );
        assert_eq!(
            super::confirm(Class::OsUnbound, &request, &|_| true),
            Ok(())
        );
    }

    /// The app's seven languages, each with every phrase and its places.
    #[test]
    fn every_language_says_the_same() {
        fn places(phrase: &str) -> BTreeSet<&str> {
            phrase
                .split('{')
                .skip(1)
                .map(|part| part.split_once('}').unwrap().0)
                .collect()
        }
        let english = copy(None);
        assert!(std::ptr::eq(copy(Some("de-DE")), english));
        for (language, spelled) in [
            ("ko", "ko-KR"),
            ("ja", "ja-JP"),
            ("zh", "zh-Hans-CN"),
            ("es", "es_419"),
            ("fr", "fr"),
            ("pt", "pt-BR"),
        ] {
            let other = copy(Some(spelled));
            assert!(std::ptr::eq(other, copy(Some(language))), "{spelled}");
            assert_eq!(other.len(), english.len(), "{language}");
            for (entry, phrase) in english {
                assert_eq!(places(&other[entry]), places(phrase), "{language} {entry}");
                // A restore lists one change a line in every language, so a
                // name can't pass for a change; every sentence is their own.
                if entry == "restore_join" {
                    assert_eq!(other[entry], "\n", "{language} {entry}");
                    continue;
                }
                assert_ne!(&other[entry], phrase, "{language} {entry}");
            }
        }
    }
}
