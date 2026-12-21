//! What the backend's log can say.
//!
//! Every event is in the catalogue at the end of this file. Its name and the
//! names of its fields are written there, and a field's type is one of the
//! [`LogField`]s below. No text from run time is among them: not a `String`, a
//! `&str`, a path or an error. So a call that passes text from anywhere does
//! not compile, and no prompt, answer, token, path, host or account name
//! reaches the log. The trait is sealed, so whoever wants another type has to
//! change this file, and a review of this file decides what the log can hold.
//!
//! To add an event, add it to the catalogue. To add a set of codes, name each
//! one in `log_codes!`. One of Dure's own IDs needs a type of its own that
//! only takes the shape Dure gives that ID.

use std::panic::{Location, PanicHookInfo};
use std::time::Duration;

use dure_provider_profile::WriteStep;

use crate::structured_provider_runtime::StructuredProviderRuntimeErrorKindV1;
use hmux_local_platform::panic_evidence;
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
pub struct CodePlace(String);

/// The only way to a place. A [`Location`] comes from the compiler alone.
impl From<&Location<'_>> for CodePlace {
    fn from(location: &Location<'_>) -> Self {
        Self(panic_evidence::place(location))
    }
}

impl CodePlace {
    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

impl sealed::Sealed for CodePlace {}
impl LogField for CodePlace {
    fn value(&self) -> Value {
        self.0.as_str().into()
    }
}

/// What a panic said, when that is a text written in the program's source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedMessage(&'static str);

impl FixedMessage {
    /// The only way to one.
    pub fn of(panic: &PanicHookInfo<'_>) -> Option<Self> {
        panic_evidence::fixed_message(panic).map(Self)
    }

    pub(crate) fn text(self) -> &'static str {
        self.0
    }
}

impl sealed::Sealed for FixedMessage {}
impl LogField for FixedMessage {
    fn value(&self) -> Value {
        self.0.into()
    }
}

/// The ID of one run of a backend, as Dure makes it: `local-v1-` and 32
/// hexadecimal digits. Anything else is no such ID and is left out.
#[derive(Clone, Debug)]
pub(super) struct Generation(String);

impl Generation {
    pub(super) fn of(id: &str) -> Option<Self> {
        let digits = id.strip_prefix("local-v1-")?;
        lower_hex(digits, 32).then(|| Self(id.into()))
    }
}

/// Whether `digits` are `length` lowercase hexadecimal digits, as Dure writes
/// the digest part of its own IDs.
fn lower_hex(digits: &str, length: usize) -> bool {
    let is_digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    digits.len() == length && digits.bytes().all(is_digit)
}

/// An Agent's ID as Dure makes it: `agent-` and 32 hexadecimal digits.
/// Anything else is no such ID and is left out.
#[derive(Clone, Debug)]
pub struct AgentRef(String);

impl AgentRef {
    pub(crate) fn of(id: &str) -> Option<Self> {
        let digits = id.strip_prefix("agent-")?;
        lower_hex(digits, 32).then(|| Self(id.into()))
    }
}

impl sealed::Sealed for AgentRef {}
impl LogField for AgentRef {
    fn value(&self) -> Value {
        self.0.as_str().into()
    }
}

/// A Chat runtime's generation as Dure makes it: a Chat provider of
/// [`ChatProvider`], `-runtime-` and 24 hexadecimal digits, the ID the store's
/// provider streams and runtime transitions name it by. Anything else is no
/// such ID and is left out.
#[derive(Clone, Debug)]
pub struct RuntimeRef(String);

impl RuntimeRef {
    pub(crate) fn of(id: &str) -> Option<Self> {
        let (provider, digits) = id.split_once("-runtime-")?;
        (ChatProvider::of(provider).is_some() && lower_hex(digits, 24)).then(|| Self(id.into()))
    }
}

impl sealed::Sealed for RuntimeRef {}
impl LogField for RuntimeRef {
    fn value(&self) -> Value {
        self.0.as_str().into()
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

log_codes! {
    /// The provider a Chat runs on.
    ChatProvider {
        Codex => "codex",
        Claude => "claude",
        OpenCode => "opencode",
        Pi => "pi",
    }

    /// What an attach went to: the provider that was already running, which
    /// keeps the Chat's turn, or one started for it.
    AttachTarget {
        Running => "running",
        New => "new",
    }

    /// How far an attach had come when it failed. `attach` is the provider's
    /// own steps, for one that doesn't name them.
    AttachStep {
        /// Waiting for the provider's socket.
        Socket => "socket",
        Attach => "attach",
        Connect => "connect",
        Initialize => "initialize",
        /// Checking the login the provider runs on.
        Login => "login",
        Config => "config",
        /// Opening the Chat's thread, which reads it again from a provider
        /// that runs it.
        Thread => "thread",
        /// Reading the thread's history the timeline lacks.
        History => "history",
        /// Taking up the turn the provider is in.
        ActiveTurn => "active_turn",
        /// Recording that the Chat is ready.
        Ready => "ready",
        /// Making the attached runtime the Chat's.
        Register => "register",
    }

    /// The kind of a failure, as the backend sorts it. These name a failure
    /// in the log; none refuses anything.
    FailureKind {
        RequestInvalid => "request_invalid",
        // Not a refusal: runtime_unavailable
        RuntimeUnavailable => "runtime_unavailable",
        // Not a refusal: credential_unavailable
        CredentialUnavailable => "credential_unavailable",
        // Not a refusal: credential_stale
        CredentialStale => "credential_stale",
        SourceBusy => "source_busy",
        // Not a refusal: runtime_conflict
        RuntimeConflict => "runtime_conflict",
        LaunchFailed => "launch_failed",
        ExplicitRecoveryRequired => "explicit_recovery_required",
        StopFailed => "stop_failed",
    }

    /// What a Chat's driver refused for its size.
    RefusedMessage {
        Reply => "reply",
        Request => "request",
        Notification => "notification",
    }

    /// The method of a refused message, of those a Chat reads; any other is
    /// `other`.
    CodexMethod {
        ItemStarted => "item/started",
        ItemCompleted => "item/completed",
        AgentMessageDelta => "item/agentMessage/delta",
        CommandOutputDelta => "item/commandExecution/outputDelta",
        TurnCompleted => "turn/completed",
        CommandApproval => "item/commandExecution/requestApproval",
        FileChangeApproval => "item/fileChange/requestApproval",
        UserInput => "item/tool/requestUserInput",
        ToolCall => "item/tool/call",
        Other => "other",
    }

    /// Why a Chat's runtime was replaced by a new one.
    ReplaceCause {
        /// The backend's connection to the provider was gone.
        ConnectionLost => "connection_lost",
        /// The provider that ran the Chat was gone or had ended.
        DriverGone => "driver_gone",
        /// The provider was there, but an attach to it failed.
        AttachFailed => "attach_failed",
        /// A provider started for the Chat could not be attached.
        NewRuntimeFailed => "new_runtime_failed",
    }

    /// What became of a Chat's provider when the backend's connection to it
    /// ended.
    LostProvider {
        /// It still ran, and the backend stopped it.
        Stopped => "stopped",
        /// It had ended already.
        Ended => "ended",
        /// The backend's stop of it failed: it may still run.
        StopFailed => "stop_failed",
    }

    /// Which backend operation passed its request deadline (#3099).
    BackendOperation {
        AgentConversationDeliverInput => "agent_conversation.deliver_input",
        AgentConversationInspect => "agent_conversation.inspect",
        AgentConversationInspectInput => "agent_conversation.inspect_input",
        AgentConversationRead => "agent_conversation.read",
        AgentConversationSubscribe => "agent_conversation.subscribe",
        AgentConversationStartTurn => "agent_conversation.start_turn",
        AgentConversationSteerTurn => "agent_conversation.steer_turn",
        AgentConversationEnqueueTurn => "agent_conversation.enqueue_turn",
        AgentConversationRecover => "agent_conversation.recover",
        AgentConversationInterruptTurn => "agent_conversation.interrupt_turn",
        AgentConversationAnswerPending => "agent_conversation.answer_pending",
        AgentConversationActivitySubscribe => "agent_conversation.activity.subscribe",
        AgentRuntimeProjectionInspect => "agent_runtime.projection.inspect",
        AgentRuntimeTransition => "agent_runtime.transition",
        AgentRuntimeWake => "agent_runtime.wake",
        AgentRuntimeHibernate => "agent_runtime.hibernate",
        AgentRuntimeStop => "agent_runtime.stop",
        AgentRuntimeRemove => "agent_runtime.remove",
        AgentRuntimeRepair => "agent_runtime.repair",
        AgentSpawnStart => "agent_spawn.start",
        AgentSpawnApply => "agent_spawn.apply",
        AgentSpawnList => "agent_spawn.list",
        SessionsShow => "sessions.show",
        StorageInspect => "storage.inspect",
        StorageReclaim => "storage.reclaim",
        OrchestrationMessageSubmit => "orchestration.message.submit",
        Other => "other",
    }

    /// Fixed refusal code reported when a request passed its deadline (#3099).
    RequestDeadlineCode {
        BackendRequestDeadlineExceeded => "backend_request_deadline_exceeded",
    }
}

impl BackendOperation {
    pub(crate) fn of(operation: &str) -> Self {
        match operation {
            "agent_conversation.deliver_input" => Self::AgentConversationDeliverInput,
            "agent_conversation.inspect" => Self::AgentConversationInspect,
            "agent_conversation.inspect_input" => Self::AgentConversationInspectInput,
            "agent_conversation.read" => Self::AgentConversationRead,
            "agent_conversation.subscribe" => Self::AgentConversationSubscribe,
            "agent_conversation.start_turn" => Self::AgentConversationStartTurn,
            "agent_conversation.steer_turn" => Self::AgentConversationSteerTurn,
            "agent_conversation.enqueue_turn" => Self::AgentConversationEnqueueTurn,
            "agent_conversation.recover" => Self::AgentConversationRecover,
            "agent_conversation.interrupt_turn" => Self::AgentConversationInterruptTurn,
            "agent_conversation.answer_pending" => Self::AgentConversationAnswerPending,
            "agent_conversation.activity.subscribe" => Self::AgentConversationActivitySubscribe,
            "agent_runtime.projection.inspect" => Self::AgentRuntimeProjectionInspect,
            "agent_runtime.transition" => Self::AgentRuntimeTransition,
            "agent_runtime.wake" => Self::AgentRuntimeWake,
            "agent_runtime.hibernate" => Self::AgentRuntimeHibernate,
            "agent_runtime.stop" => Self::AgentRuntimeStop,
            "agent_runtime.remove" => Self::AgentRuntimeRemove,
            "agent_runtime.repair" => Self::AgentRuntimeRepair,
            "agent_spawn.start" => Self::AgentSpawnStart,
            "agent_spawn.apply" => Self::AgentSpawnApply,
            "agent_spawn.list" => Self::AgentSpawnList,
            "sessions.show" => Self::SessionsShow,
            "storage.inspect" => Self::StorageInspect,
            "storage.reclaim" => Self::StorageReclaim,
            "orchestration.message.submit" => Self::OrchestrationMessageSubmit,
            _ => Self::Other,
        }
    }
}

impl ChatProvider {
    pub(crate) fn of(provider_id: &str) -> Option<Self> {
        match provider_id {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "opencode" => Some(Self::OpenCode),
            "pi" => Some(Self::Pi),
            _ => None,
        }
    }
}

impl RefusedMessage {
    pub(crate) fn of(kind: &str) -> Option<Self> {
        match kind {
            "reply" => Some(Self::Reply),
            "request" => Some(Self::Request),
            "notification" => Some(Self::Notification),
            _ => None,
        }
    }
}

impl CodexMethod {
    pub(crate) fn of(method: &str) -> Self {
        match method {
            "item/started" => Self::ItemStarted,
            "item/completed" => Self::ItemCompleted,
            "item/agentMessage/delta" => Self::AgentMessageDelta,
            "item/commandExecution/outputDelta" => Self::CommandOutputDelta,
            "turn/completed" => Self::TurnCompleted,
            "item/commandExecution/requestApproval" => Self::CommandApproval,
            "item/fileChange/requestApproval" => Self::FileChangeApproval,
            "item/tool/requestUserInput" => Self::UserInput,
            "item/tool/call" => Self::ToolCall,
            _ => Self::Other,
        }
    }
}

impl From<StructuredProviderRuntimeErrorKindV1> for FailureKind {
    fn from(kind: StructuredProviderRuntimeErrorKindV1) -> Self {
        use StructuredProviderRuntimeErrorKindV1 as Kind;
        match kind {
            Kind::RequestInvalid => Self::RequestInvalid,
            Kind::RuntimeUnavailable => Self::RuntimeUnavailable,
            Kind::CredentialUnavailable => Self::CredentialUnavailable,
            Kind::CredentialStale => Self::CredentialStale,
            Kind::SourceBusy => Self::SourceBusy,
            Kind::RuntimeConflict => Self::RuntimeConflict,
            Kind::LaunchFailed => Self::LaunchFailed,
            Kind::ExplicitRecoveryRequired => Self::ExplicitRecoveryRequired,
            Kind::StopFailed => Self::StopFailed,
        }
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
    /// This backend panicked at a place in its code. `message` is there only
    /// when it is a text of the program's own.
    backend_panicked(place: Option<CodePlace>, message: Option<FixedMessage>);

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

    /// A Chat's runtime could not be attached, to the provider that was
    /// running it or to one started for it, after `waited`. `step` is how far
    /// the attach came (#3099).
    chat_attach_failed(
        agent: Option<AgentRef>,
        runtime: Option<RuntimeRef>,
        provider: Option<ChatProvider>,
        target: AttachTarget,
        step: AttachStep,
        kind: FailureKind,
        waited: Duration,
    );

    /// A Chat's runtime `runtime` was replaced by a new one, which ends the
    /// commands its provider ran and fails the turn it was in (#3099).
    chat_runtime_replaced(
        agent: Option<AgentRef>,
        runtime: Option<RuntimeRef>,
        provider: Option<ChatProvider>,
        cause: ReplaceCause,
    );

    /// The backend's connection to a Chat's provider ended while the backend
    /// ran, and wasn't handed to a next backend: its side of the connection
    /// closed or a send on it failed. `outcome` says whether the provider
    /// still ran, and the backend stopped it, which ended its turn and the
    /// commands it started, had ended already, or may still run because the
    /// stop failed (#3099). The next attach replaces the runtime
    /// (`chat_runtime_replaced`).
    chat_connection_lost(
        agent: Option<AgentRef>,
        runtime: Option<RuntimeRef>,
        provider: Option<ChatProvider>,
        outcome: LostProvider,
    );

    /// A Chat's driver refused a message from its Codex too large to pass
    /// on (#3099): a reply became an error answer to its request, a request
    /// of Codex's was refused to Codex, a notification was dropped. `id` is
    /// the message's JSON-RPC id when it is a number, `size` its bytes.
    chat_message_refused(
        agent: Option<AgentRef>,
        runtime: Option<RuntimeRef>,
        kind: RefusedMessage,
        method: Option<CodexMethod>,
        id: Option<Count>,
        size: Count,
    );

    /// A backend request passed its deadline (#3099): which operation, how
    /// long it waited, and its fixed refusal code.
    request_deadline_exceeded(
        operation: BackendOperation,
        elapsed: Duration,
        code: RequestDeadlineCode,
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
    fn only_ids_of_dures_own_shape_are_an_agent_or_a_runtime() {
        let digits = "0123456789abcdef0123456789abcdef";
        assert!(AgentRef::of(&format!("agent-{digits}")).is_some());
        assert!(RuntimeRef::of(&format!("codex-runtime-{}", &digits[..24])).is_some());
        assert!(RuntimeRef::of(&format!("opencode-runtime-{}", &digits[..24])).is_some());
        for other in [
            format!("agent-{}", digits.to_uppercase()),
            format!("agent-{digits}0"),
            "agent-my-secret-name".into(),
            digits.to_string(),
        ] {
            assert!(AgentRef::of(&other).is_none(), "{other}");
        }
        for other in [
            format!("codex-runtime-{digits}"),
            format!("someone-runtime-{}", &digits[..24]),
            format!("codex-runtime-{}", &digits.to_uppercase()[..24]),
            "codex-runtime-/home/someone/.ssh".into(),
        ] {
            assert!(RuntimeRef::of(&other).is_none(), "{other}");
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

    #[test]
    fn request_deadline_exceeded_logs_known_operation_elapsed_and_fixed_code() {
        assert_eq!(
            BackendOperation::of("agent_conversation.deliver_input"),
            BackendOperation::AgentConversationDeliverInput
        );
        assert_eq!(
            BackendOperation::of("unknown.secret.path"),
            BackendOperation::Other
        );
        let first = request_deadline_exceeded(
            BackendOperation::AgentConversationDeliverInput,
            Duration::from_millis(20_005),
            RequestDeadlineCode::BackendRequestDeadlineExceeded,
        );
        let second = request_deadline_exceeded(
            BackendOperation::AgentConversationDeliverInput,
            Duration::from_millis(20_500),
            RequestDeadlineCode::BackendRequestDeadlineExceeded,
        );
        assert!(first.repeats(&second));
        let other_op = request_deadline_exceeded(
            BackendOperation::AgentConversationRead,
            Duration::from_millis(20_005),
            RequestDeadlineCode::BackendRequestDeadlineExceeded,
        );
        assert!(!first.repeats(&other_op));
    }
}
