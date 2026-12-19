//! What the backend's log can say.
//!
//! Every event is in the catalogue at the end of this file. Its name and the
//! names of its fields are written there, and a field's type is one of the
//! [`LogField`]s below. No text is among them: not a `String`, a `&str`, a
//! path or an error. So a call that passes text from anywhere does not
//! compile, and no prompt, answer, token, path, host or account name reaches
//! the log. The trait is sealed, so whoever wants another type has to change
//! this file, and a review of this file decides what the log can hold.
//!
//! To add an event, add it to the catalogue. To add a set of codes, name each
//! one in `log_codes!`. One of Dure's own IDs needs a type of its own that
//! only takes the shape Dure gives that ID.

use std::panic::Location;
use std::path::{Component, Path};
use std::time::Duration;

use dure_provider_profile::WriteStep;
use serde_json::Value;

/// A value an event may hold. Sealed: this file alone says what counts.
pub trait LogField: sealed::Sealed {
    /// Whether the value only measures. Two events that differ in nothing
    /// else are the same one again.
    #[doc(hidden)]
    const MEASURE: bool = false;

    #[doc(hidden)]
    fn value(&self) -> Value;
}

mod sealed {
    pub trait Sealed {}
}

/// How many.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Count(pub u64);

impl sealed::Sealed for Count {}
impl LogField for Count {
    const MEASURE: bool = true;

    fn value(&self) -> Value {
        self.0.into()
    }
}

/// A time span, in milliseconds.
impl sealed::Sealed for Duration {}
impl LogField for Duration {
    const MEASURE: bool = true;

    fn value(&self) -> Value {
        u64::try_from(self.as_millis()).unwrap_or(u64::MAX).into()
    }
}

/// A number the operating system gave: an exit code, a signal, an `errno`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SystemCode(pub i32);

impl sealed::Sealed for SystemCode {}
impl LogField for SystemCode {
    fn value(&self) -> Value {
        self.0.into()
    }
}

impl<T: LogField> sealed::Sealed for Option<T> {}
impl<T: LogField> LogField for Option<T> {
    const MEASURE: bool = T::MEASURE;

    fn value(&self) -> Value {
        self.as_ref().map_or(Value::Null, LogField::value)
    }
}

/// A place in the source, as the compiler wrote it into the program.
#[derive(Clone, Debug)]
pub struct CodePlace {
    file: String,
    line: u32,
}

/// The only way to a place. A [`Location`] comes from the compiler alone.
impl From<&Location<'_>> for CodePlace {
    fn from(location: &Location<'_>) -> Self {
        Self {
            file: source_file(location.file()),
            line: location.line(),
        }
    }
}

/// A source file by its place in this repository, in a dependency or in the
/// standard library. The compiler knows many by their whole path, and the
/// folder a program was built in can name a person. A file from anywhere else
/// keeps its name alone.
fn source_file(path: &str) -> String {
    /// `crates/dure-app/control-plane` is three folders deep in it.
    const THIS_CRATE: &str = env!("CARGO_MANIFEST_DIR");
    let path = Path::new(path);
    let repository = Path::new(THIS_CRATE).ancestors().nth(3);
    let within = match repository.and_then(|repository| path.strip_prefix(repository).ok()) {
        Some(within) => within,
        None => path,
    };
    let names: Vec<_> = within
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let after = |folders: &[&str], then: usize| {
        // The last one: a person's own folders can have the same names.
        let at = names.windows(folders.len()).rposition(|at| at == folders)?;
        names
            .get(at + folders.len() + then..)
            .filter(|rest| !rest.is_empty())
    };
    let known = if within.is_relative() {
        Some(&names[..])
    } else if path.starts_with("/rustc") {
        names.get(2..)
    } else {
        // `registry/src/<index>/<crate>` and `git/checkouts/<name>/<commit>`.
        after(&["registry", "src"], 1).or_else(|| after(&["git", "checkouts"], 2))
    };
    known
        .unwrap_or_else(|| &names[names.len().saturating_sub(1)..])
        .join("/")
}

impl sealed::Sealed for CodePlace {}
impl LogField for CodePlace {
    fn value(&self) -> Value {
        format!("{}:{}", self.file, self.line).into()
    }
}

/// The ID of one run of a backend, as Dure makes it: `local-v1-` and 32
/// hexadecimal digits. Anything else is no such ID and is left out.
#[derive(Clone, Debug)]
pub(super) struct Generation(String);

impl Generation {
    pub(super) fn of(id: &str) -> Option<Self> {
        let digits = id.strip_prefix("local-v1-")?;
        let is_digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        (digits.len() == 32 && digits.bytes().all(is_digit)).then(|| Self(id.into()))
    }
}

impl sealed::Sealed for Generation {}
impl LogField for Generation {
    fn value(&self) -> Value {
        self.0.as_str().into()
    }
}

/// Closed sets of codes. The log has the name written here.
macro_rules! log_codes {
    ($($(#[$doc:meta])* $set:ident { $($(#[$code_doc:meta])* $code:ident => $name:literal),* $(,)? })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $set { $($(#[$code_doc])* $code),* }

        impl sealed::Sealed for $set {}
        impl LogField for $set {
            fn value(&self) -> Value {
                match self { $(Self::$code => $name.into()),* }
            }
        }
    )*};
}

/// The catalogue: a function for each event, which takes its fields.
macro_rules! log_events {
    ($($(#[$doc:meta])* $event:ident($($field:ident: $kind:ty),* $(,)?);)*) => {$(
        $(#[$doc])*
        pub fn $event($($field: $kind),*) -> Event {
            Event {
                name: stringify!($event),
                fields: vec![$(Field::of(stringify!($field), &$field)),*],
            }
        }
    )*};
}

/// One thing that happened. Only the catalogue makes one.
#[derive(Clone, Debug)]
pub struct Event {
    name: &'static str,
    fields: Vec<Field>,
}

#[derive(Clone, Debug)]
struct Field {
    name: &'static str,
    value: Value,
    measure: bool,
}

impl Field {
    fn of<T: LogField>(name: &'static str, value: &T) -> Self {
        Self {
            name,
            value: value.value(),
            measure: T::MEASURE,
        }
    }
}

impl Event {
    pub(super) fn name(&self) -> &'static str {
        self.name
    }

    pub(super) fn fields(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.fields.iter().map(|field| (field.name, &field.value))
    }

    /// Whether `other` is the same thing again, whatever it measured.
    pub(crate) fn repeats(&self, other: &Self) -> bool {
        let what = |event: &Self| -> Vec<(&'static str, Value)> {
            event
                .fields
                .iter()
                .filter(|field| !field.measure)
                .map(|field| (field.name, field.value.clone()))
                .collect()
        };
        self.name == other.name && what(self) == what(other)
    }
}

log_codes! {
    /// How far the Claude Chat helper had come when it was found gone.
    HelperStage {
        /// It had not answered yet.
        Starting => "starting",
        Running => "running",
    }

    /// What is known of how the helper ended.
    HelperEnd {
        /// It left with the exit code in `code`. 0 means that something asked
        /// it to end.
        Exited => "exited",
        /// The signal in `code` ended it.
        Signaled => "signaled",
        /// It was still there but did not get ready in time.
        NotReady => "not_ready",
        /// No backend saw it end. A later one found it gone, with its folder
        /// left behind, which one that ends as it should removes.
        Unseen => "unseen",
    }
}

log_codes! {
    /// Whose account it is.
    AccountProvider {
        Codex => "codex",
        Claude => "claude",
    }

    /// The step of writing an account's settings files that the disk or the
    /// folder refused.
    SettingsStep {
        Stage => "write_new",
        Backup => "back_up_old",
        Keep => "keep_old",
        Publish => "replace_old",
        Sync => "sync_folder",
    }
}

impl AccountProvider {
    pub(crate) fn of(provider_id: &str) -> Option<Self> {
        match provider_id {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            _ => None,
        }
    }
}

impl From<WriteStep> for SettingsStep {
    fn from(step: WriteStep) -> Self {
        match step {
            WriteStep::Stage => Self::Stage,
            WriteStep::Backup => Self::Backup,
            WriteStep::Keep => Self::Keep,
            WriteStep::Publish => Self::Publish,
            WriteStep::Sync => Self::Sync,
        }
    }
}

log_events! {
    /// This backend panicked at a place in its code.
    backend_panicked(place: Option<CodePlace>);

    /// An earlier backend ended without a word, as after a kill, a crash
    /// below its own code or a power loss. `ran_for` is up to its last sign.
    earlier_backend_lost(ran_for: Duration);

    /// A Claude Chat helper is gone that should still run.
    chat_helper_gone(stage: HelperStage, end: HelperEnd, code: Option<SystemCode>);

    /// An account's settings files could not be written again from the
    /// provider's home, or an old one could not be kept. The agent started
    /// with the files the account had, as the home's had not changed since
    /// they were written. With a changed home it is refused, and the person
    /// told, without a line here.
    account_settings_not_written(
        provider: Option<AccountProvider>,
        step: SettingsStep,
        code: Option<SystemCode>,
    );

    /// This many events were not written: too many at once, or the disk
    /// refused them.
    events_not_written(count: Count);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compiles only while none of these is a [`LogField`]: with one, `probe`
    /// would be there twice, and the call could not choose. A new type made
    /// for text would pass, so the seal and a review of this file stay the
    /// guard against that.
    #[test]
    fn the_types_text_usually_comes_in_are_no_fields() {
        trait OnlyOnce<Which> {
            fn probe() {}
        }
        struct AsField;
        impl<T: ?Sized> OnlyOnce<()> for T {}
        impl<T: ?Sized + LogField> OnlyOnce<AsField> for T {}

        macro_rules! not_a_field {
            ($($kind:ty),* $(,)?) => { $(<$kind as OnlyOnce<_>>::probe();)* };
        }
        not_a_field!(
            str,
            &'static str,
            String,
            Box<str>,
            std::borrow::Cow<'static, str>,
            std::path::Path,
            std::path::PathBuf,
            std::ffi::OsString,
            [u8],
            Vec<u8>,
            char,
            std::io::Error,
            Value,
            std::panic::Location<'static>,
            crate::ControlPlaneError,
        );
    }

    #[test]
    fn a_place_leaves_out_the_folder_the_program_was_built_in() {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3);
        let here = |file: &str| repository.unwrap().join(file).display().to_string();
        for (path, kept) in [
            // A crate of this workspace, as Cargo names it to the compiler.
            ("control-plane/src/lib.rs", "control-plane/src/lib.rs"),
            // One outside it, and code generated into this repository.
            (&here("hmux/crates/a/src/b.rs"), "hmux/crates/a/src/b.rs"),
            (&here("target/out/gen.rs"), "target/out/gen.rs"),
            (
                "/home/jane/.cargo/registry/src/index-1/tokio-1.2.3/src/task.rs",
                "tokio-1.2.3/src/task.rs",
            ),
            (
                "/home/jane/.cargo/git/checkouts/fork-1/abc/src/lib.rs",
                "src/lib.rs",
            ),
            (
                "/rustc/abc/library/core/src/option.rs",
                "library/core/src/option.rs",
            ),
            (
                "/srv/registry/src/acme/jane/.cargo/registry/src/index-1/a-1.0.0/src/b.rs",
                "a-1.0.0/src/b.rs",
            ),
            // Anywhere else, such as a build folder of its own.
            ("/home/jane/src/dure-2/target/out/gen.rs", "gen.rs"),
            ("/home/jane/src/secret-project/src/lib.rs", "lib.rs"),
            ("/", ""),
        ] {
            assert_eq!(source_file(path), kept, "{path}");
        }
    }

    #[test]
    fn only_an_id_of_dures_own_shape_is_a_generation() {
        let digits = "0123456789abcdef0123456789abcdef";
        assert!(Generation::of(&format!("local-v1-{digits}")).is_some());
        for other in [
            digits.to_string(),
            format!("local-v1-{digits}0"),
            format!("local-v1-{}", digits.to_uppercase()),
            "local-v1-a-token-someone-passed".into(),
            "sk-0123456789abcdef0123456789abcdef".into(),
        ] {
            assert!(Generation::of(&other).is_none(), "{other}");
        }
    }

    #[test]
    fn an_event_that_differs_only_in_what_it_measured_is_the_same_again() {
        let lost = |seconds| earlier_backend_lost(Duration::from_secs(seconds));
        assert!(lost(1).repeats(&lost(2)));
        let gone = |code| {
            chat_helper_gone(
                HelperStage::Running,
                HelperEnd::Exited,
                Some(SystemCode(code)),
            )
        };
        assert!(gone(1).repeats(&gone(1)));
        assert!(!gone(1).repeats(&gone(2)));
        assert!(!gone(1).repeats(&lost(1)));
    }
}
