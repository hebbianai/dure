//! The person's approval of one management command (contract D0, section 7).
//!
//! An agent can drive this app's windows, so a click in them proves nobody's
//! presence. The system asks instead, and what it shows is written here, from
//! the command itself. A program that drives the windows can choose which
//! command the person is asked about, and cannot choose the words or their
//! language: the phrases of every language are part of the app, and the one
//! that is shown is the one the system's own sentence is in.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, OnceLock, TryLockError};

use dure_team::conversation::check_called;
use dure_team::id::{Handle, OrgId, RoleName};
use dure_team::identity::JoinCode;
use dure_team::names::role;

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

    pub(super) fn language() -> Option<String> {
        None
    }
}

/// The person approved one command. Only [`approve`] makes it, and it is
/// neither copied nor kept: attesting the command takes it. A command that
/// adds or removes a person carries a statement and an attestation, and one
/// prompt covers both and nothing after them.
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
    },
    /// Two members can have one display name. The handle is theirs alone.
    Remove {
        person: &'a str,
        handle: &'a Handle,
    },
    Leave,
}

/// Asks the person to approve `request`, where this build's keystore lets an
/// approval count. Blocks until they answer, so never call it on the main
/// thread.
pub(super) fn approve(class: Class, request: &Request<'_>) -> Result<Presence, PresenceError> {
    static OPEN: Mutex<()> = Mutex::new(());
    approve_through(class, request, system::language, |reason| {
        alone(&OPEN, || system::ask(reason))
    })
}

fn approve_through(
    class: Class,
    request: &Request<'_>,
    language: impl FnOnce() -> Option<String>,
    ask: impl FnOnce(&str) -> Result<(), PresenceError>,
) -> Result<Presence, PresenceError> {
    match class {
        Class::OsBound => {
            let reason = request.reason(copy(language().as_deref()))?;
            ask(&reason)?;
        }
        // A disposable test root. Its keys are in a plain file, and the host
        // takes them only where it was started for such a test too.
        Class::File => {}
        Class::OsUnbound => return Err(PresenceError::Unbound),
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
    /// What the system shows after the app's name, as the phrase its own
    /// sentence continues with.
    fn reason(&self, copy: &Copy) -> Result<String, PresenceError> {
        // The workspace's name is the host's word. One that can't be shown
        // must not keep anybody from leaving, so the id stands in for it.
        let workspace = shown(self.workspace).unwrap_or_else(|_| apart(self.organization.as_str()));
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
                values.push(("code", compared(code)));
                values.push(("person", shown(person)?));
                values.push(("handle", apart(handle.as_str())));
                named(role, ADMIT)?
            }
            Action::Refuse { person } => {
                values.push(("person", shown(person)?));
                "refuse"
            }
            Action::Remove { person, handle } => {
                values.push(("person", shown(person)?));
                values.push(("handle", apart(handle.as_str())));
                "remove"
            }
            Action::Leave => "leave",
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
    static COPY: OnceLock<HashMap<String, Copy>> = OnceLock::new();
    let languages = COPY.get_or_init(|| {
        serde_json::from_str(include_str!("presence_copy.json"))
            .expect("the prompt's phrases are a map of languages")
    });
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

/// A name somebody else chose, as it may stand between the prompt's quotes.
/// The core says what may be in a name. Here it also must not close the
/// quotes.
fn shown(name: &str) -> Result<String, PresenceError> {
    check_called(name).map_err(|_| PresenceError::Unnamed)?;
    let unquoted: String = name
        .chars()
        .map(|character| if quotes(character) { '\'' } else { character })
        .collect();
    Ok(apart(&unquoted))
}

/// What Unicode calls a quotation mark, and what is drawn like one.
fn quotes(character: char) -> bool {
    matches!(
        character,
        '"' | '«'
            | '»'
            | '\u{2018}'..='\u{201F}'
            | '\u{2033}'..='\u{2037}'
            | '\u{2039}'..='\u{203A}'
            | '\u{275B}'..='\u{2760}'
            | '\u{2E42}'
            | '\u{300C}'..='\u{300F}'
            | '\u{301D}'..='\u{301F}'
            | '\u{FE41}'..='\u{FE44}'
            | '\u{FF02}'
            | '\u{FF07}'
            | '\u{FF62}'..='\u{FF63}'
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

    #[test]
    fn the_prompt_names_the_action_and_its_subject() {
        let handle = Handle::new("theo").unwrap();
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
                Action::Refuse { person },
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
        let unbound = approve_through(Class::OsUnbound, &leave, || None, unasked);
        assert_eq!(unbound.unwrap_err(), PresenceError::Unbound);
        assert!(approve_through(Class::File, &leave, || None, unasked).is_ok());

        let mut reason = None;
        let korean = || Some("ko-KR".to_owned());
        let bound = approve_through(Class::OsBound, &leave, korean, |asked| {
            reason = Some(asked.to_owned());
            Ok(())
        });
        assert!(bound.is_ok());
        assert_eq!(reason, leave.reason(copy(Some("ko"))).ok());
        for error in [
            PresenceError::Cancelled,
            PresenceError::Failed,
            PresenceError::Unavailable,
        ] {
            let answer = approve_through(Class::OsBound, &leave, || None, |_| Err(error));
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
        let handle = Handle::new("theo").unwrap();
        let code = code();
        for action in [
            Action::Invite { role: &unknown },
            Action::Admit {
                code: &code,
                role: &unknown,
                person: "Theo",
                handle: &handle,
            },
            Action::Refuse { person: "" },
            Action::Refuse { person: "\u{2800}" },
            Action::Refuse { person: "\u{FFFC}" },
            Action::Refuse {
                person: "Theo\nis fine",
            },
            Action::Refuse {
                person: "\u{202E}oehT",
            },
        ] {
            assert_eq!(asked(action), Err(PresenceError::Unnamed), "{action:?}");
        }
        // Whoever wants to go can, whatever the host calls the workspace.
        for workspace in ["", "\u{3164}", "\u{200B}\u{200B}"] {
            let left = asked_in(workspace, Action::Leave);
            assert_eq!(left.as_deref(), Ok("leave “org-harbor” for good"));
        }
    }

    #[test]
    fn a_name_cannot_change_the_rest_of_the_prompt() {
        for (name, as_shown) in [
            ("Theo” to “Harbor", "Theo' to 'Harbor"),
            ("テオ」さん｣さん", "テオ'さん'さん"),
            ("❝T❞ 〝h〞 ″e″ «o»", "'T' 'h' 'e' 'o'"),
            ("{workspace} {person}", "{workspace} {person}"),
            ("김 테오", "김 테오"),
            ("O'Brien", "O'Brien"),
        ] {
            let refused = asked(Action::Refuse { person: name });
            let expected = format!("turn away the person asking to join “Harbor” as “{as_shown}”");
            assert_eq!(refused, Ok(expected), "{name:?}");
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
                assert_ne!(&other[entry], phrase, "{language} {entry}");
            }
        }
    }
}
