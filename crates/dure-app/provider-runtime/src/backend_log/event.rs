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
//! one in `log_codes!`. One of Dure's own IDs needs a type of its own in
//! `own_ids!`, with every shape Dure gives that kind of ID. Why something
//! failed is an error code from this program's source ([`Reason`]) or the
//! system's number ([`SystemRefusal`]), never a text.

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

impl Count {
    pub fn of(count: usize) -> Self {
        Self(u64::try_from(count).unwrap_or(u64::MAX))
    }
}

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

/// Time left for each interrupted wait, in milliseconds.
pub struct WaitTimes(pub Vec<Duration>);
impl sealed::Sealed for WaitTimes {}
impl LogField for WaitTimes {
    const MEASURE: bool = true;
    fn value(&self) -> Value {
        Value::Array(self.0.iter().map(LogField::value).collect())
    }
}

/// The steps of a backend's start and how long each took, in milliseconds.
pub struct StepTimes(pub Vec<(StartStep, Duration)>);
impl sealed::Sealed for StepTimes {}
impl LogField for StepTimes {
    const MEASURE: bool = true;
    fn value(&self) -> Value {
        let named = |(step, took): &(StartStep, Duration)| (step.name().into(), took.value());
        Value::Object(self.0.iter().map(named).collect())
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

/// Why the system refused something, without its words for it: they can name a
/// path. None for a refusal of Dure's own.
pub trait SystemRefusal {
    fn system_code(&self) -> Option<SystemCode>;

    /// What kind of failure it is, for an error that has a code for it.
    fn reason(&self) -> Option<Reason> {
        None
    }
}

impl SystemRefusal for std::io::Error {
    fn system_code(&self) -> Option<SystemCode> {
        self.raw_os_error().map(SystemCode)
    }
}

impl SystemRefusal for crate::ControlPlaneError {
    fn system_code(&self) -> Option<SystemCode> {
        match self {
            Self::Io(error) => error.system_code(),
            _ => None,
        }
    }
}

/// Yes or no.
impl sealed::Sealed for bool {}
impl LogField for bool {
    fn value(&self) -> Value {
        (*self).into()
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
    pub fn text(&self) -> &str {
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

    pub fn text(self) -> &'static str {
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
pub(crate) struct Generation(String);

impl Generation {
    pub(crate) fn of(id: &str) -> Option<Self> {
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
    pub fn of(id: &str) -> Option<Self> {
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
    pub fn of(id: &str) -> Option<Self> {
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

/// How one of Dure's own IDs ends.
enum Ending {
    /// This many hexadecimal digits.
    Hex(usize),
    /// This many random characters, as the app draws them.
    Random(usize),
    /// A count.
    Number,
}

impl Ending {
    fn fits(&self, ending: &str) -> bool {
        match *self {
            Self::Hex(length) => lower_hex(ending, length),
            Self::Number => {
                (1..=20).contains(&ending.len()) && ending.bytes().all(|byte| byte.is_ascii_digit())
            }
            Self::Random(length) => {
                let is_drawn =
                    |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
                ending.len() == length && ending.bytes().all(is_drawn)
            }
        }
    }
}

/// Dure's own IDs, a type for each kind, with every beginning and ending Dure
/// gives that kind. An ID of another shape is left out, and so is any other
/// text: a capability is a word and hexadecimal digits too, and is a key.
macro_rules! own_ids {
    ($($(#[$doc:meta])* $name:ident($id:ident: $kind:ty => $text:expr) { $($beginning:literal => $ending:expr),* $(,)? })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub struct $name(String);

        impl $name {
            /// The only way to one.
            pub fn of($id: &$kind) -> Option<Self> {
                let id: &str = $text;
                [$(($beginning, $ending)),*]
                    .iter()
                    .any(|(beginning, ending)| {
                        id.strip_prefix(beginning).is_some_and(|rest| ending.fits(rest))
                    })
                    .then(|| Self(id.into()))
            }
        }

        impl sealed::Sealed for $name {}
        impl LogField for $name {
            fn value(&self) -> Value {
                self.0.as_str().into()
            }
        }
    )*};
}

own_ids! {
    AgentId(id: dure_app::AgentIdV1 => id.as_str()) {
        "agent-" => Ending::Hex(32),
        "agent-" => Ending::Random(8),
        "agent-workflow-" => Ending::Hex(64),
    }

    ConversationId(id: dure_app::AgentInteractionSessionIdV1 => id.as_str()) {
        "claude-chat-" => Ending::Hex(24),
        "codex-chat-" => Ending::Hex(24),
        "opencode-chat-" => Ending::Hex(24),
        "pi-chat-" => Ending::Hex(24),
    }

    /// A phone paired with this computer.
    PhoneId(id: str => id) {
        "device_" => Ending::Hex(16),
    }

    /// A terminal session.
    SessionId(id: str => id) {
        "session-" => Ending::Hex(32),
        "session_" => Ending::Hex(32),
        "runtime-native-" => Ending::Hex(32),
        "managed_shell_" => Ending::Hex(32),
        "managed_rehost_" => Ending::Hex(32),
        "term-" => Ending::Random(8),
        "agent-" => Ending::Random(8),
    }

    /// One thing an Agent asked for in one run of its terminal.
    AskId(id: str => id) {
        "attention-" => Ending::Number,
    }

    /// A change of an Agent's runtime.
    ChangeId(id: dure_app::OperationIdV1 => id.as_str()) {
        "runtime-transition-" => Ending::Hex(64),
    }
}

/// An error code from the program's own source, such as
/// `agent_queue_store_failed`. It takes only a text that was written there:
/// nothing else is a `&'static str`, since the one way to make such a text at
/// run time, `leak`, is forbidden in these crates (`clippy.toml`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reason(&'static str);

impl Reason {
    /// The only way to one. None for a text that isn't shaped like a code.
    pub fn of(code: &'static str) -> Option<Self> {
        let is_shaped =
            |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
        ((1..=64).contains(&code.len()) && code.bytes().all(is_shaped)).then_some(Self(code))
    }
}

impl sealed::Sealed for Reason {}
impl LogField for Reason {
    fn value(&self) -> Value {
        self.0.into()
    }
}

/// Closed sets of codes. The log has the name written here.
macro_rules! log_codes {
    ($($(#[$doc:meta])* $set:ident { $($(#[$code_doc:meta])* $code:ident => $name:literal),* $(,)? })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $set { $($(#[$code_doc])* $code),* }

        impl $set {
            pub(crate) fn name(self) -> &'static str {
                match self { $(Self::$code => $name),* }
            }
        }

        impl sealed::Sealed for $set {}
        impl LogField for $set {
            fn value(&self) -> Value {
                self.name().into()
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
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub(crate) fn fields(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.fields.iter().map(|field| (field.name, &field.value))
    }

    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    pub fn field_count(&self) -> usize {
        self.fields.len()
    }

    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| &field.value)
    }

    /// Whether `other` is the same thing again, whatever it measured.
    pub fn repeats(&self, other: &Self) -> bool {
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
    /// What stands directly in Dure's folder.
    HomeEntry {
        /// The folder itself.
        Home => "home",
        Accounts => "accounts",
        Backend => "backend",
        BackendSsh => "backend-ssh",
        Browser => "browser",
        Cache => "cache",
        Channels => "channels",
        ChatAttachments => "chat-attachments",
        HostLinks => "backend-hosts.json",
        Projects => "backend-projects.json",
        RemovedServers => "backend-profile-removals.d",
        Runtimes => "runtimes",
        Servers => "backend-profiles.json",
        SshReferences => "backend-ssh-references.json",
        SshRoutes => "backend-ssh-routes.json",
        State => "state",
        Team => "team",
        Usage => "usage-scan-cache-v6.json",
    }
}

#[cfg(windows)]
impl HomeEntry {
    /// `name` is an entry's, or the path of the folder itself.
    pub fn of(name: &std::ffi::OsStr) -> Option<Self> {
        if std::path::Path::new(name).is_absolute() {
            return Some(Self::Home);
        }
        [
            Self::Accounts,
            Self::Backend,
            Self::BackendSsh,
            Self::Browser,
            Self::Cache,
            Self::Channels,
            Self::ChatAttachments,
            Self::HostLinks,
            Self::Projects,
            Self::RemovedServers,
            Self::Runtimes,
            Self::Servers,
            Self::SshReferences,
            Self::SshRoutes,
            Self::State,
            Self::Team,
            Self::Usage,
        ]
        .into_iter()
        .find(|entry| name == entry.name())
    }
}

log_codes! {
    /// Whose account it is.
    AccountProvider {
        Codex => "codex",
        Claude => "claude",
    }

    /// What an account shares with the person's others.
    SharedByAccounts {
        ClaudeSettings => "claude_settings",
        /// The person's conversations, for a new account, which keeps its own.
        NewAccountConversations => "new_account_conversations",
        /// Its conversations, once sharing them was interrupted.
        Conversations => "conversations",
        /// The folder that holds them.
        ConversationFolder => "conversation_folder",
        /// Which projects they belong to.
        ConversationProjects => "conversation_projects",
    }

    /// A copy of its own that a provider left in an account's folder, where
    /// Dure links the shared one (#3866).
    ProviderCopy {
        /// Codex's system skills.
        CodexSystemSkills => "codex_system_skills",
        /// The account's session index before it rejoined the shared one.
        CodexSessionIndex => "codex_session_index",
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
        AgentSpawnDiscard => "agent_spawn.discard",
        AgentSpawnList => "agent_spawn.list",
        SessionsShow => "sessions.show",
        StorageInspect => "storage.inspect",
        StorageReclaim => "storage.reclaim",
        StorageConversationsInspect => "storage.conversations.inspect",
        StorageConversationsRemove => "storage.conversations.remove",
        OrchestrationMessageSubmit => "orchestration.message.submit",
        Other => "other",
    }

    /// Fixed refusal code reported when a request passed its deadline (#3099).
    RequestDeadlineCode {
        BackendRequestDeadlineExceeded => "backend_request_deadline_exceeded",
    }

    /// A file of Dure's own.
    OwnFile {
        /// What a run of the backend leaves about itself.
        RunRecord => "run_record",
        SlowStatementLog => "slow_statement_log",
        WorkspaceEnvironment => "workspace_environment",
        AccountUsage => "account_usage",
        /// Whether a phone is paired here.
        PhoneNote => "phone_note",
        PairedPhones => "paired_phones",
        /// The servers' keys the person accepted in Dure.
        KeptHostKeys => "kept_host_keys",
        /// The sidebar as phones are shown it.
        Sidebar => "sidebar",
        /// How phones reach the person's servers.
        ServerRoutes => "server_routes",
        /// Which alerts phones were sent.
        PhoneAlerts => "phone_alerts",
        /// The phone identities that were replaced here.
        RetiredIdentity => "retired_identity",
        /// How many notices agents sent today.
        NoticeCount => "notice_count",
        /// Whether team chat is on.
        TeamSwitch => "team_switch",
        /// The folder of all teams hosted here.
        TeamFolder => "team_folder",
        /// What a deleted team left.
        RemovedTeam => "removed_team",
        /// The key that seals where a watcher of a team or of Work is.
        WatchKey => "watch_key",
        /// What was done to the teams and the workspace kept here.
        TeamAudit => "team_audit",
    }

    /// What was being done with it.
    FileStep {
        Create => "create",
        Read => "read",
        Write => "write",
        Remove => "remove",
        /// Moving one that can't be read out of the way.
        SetAside => "set_aside",
    }

    /// What kept this backend from hosting the phones.
    HostingStep {
        /// Taking the lock that one backend holds.
        Lock => "lock",
        /// Reading which Agents are muted.
        ReadMutes => "read_mutes",
    }

    /// How far a phone's terminal had come when it failed.
    PhoneTerminalStep {
        /// Reaching the other Host it runs on.
        OtherHost => "other_host",
        /// Checking that the terminal program is the expected one.
        Verify => "verify",
        /// Asking the program what it can do.
        Capabilities => "capabilities",
        Start => "start",
    }

    /// Why an alert did not reach a phone.
    AlertUnsent {
        /// One phone or more did not get it.
        NotEveryPhone => "not_every_phone",
        NameTooLong => "name_too_long",
        UnsupportedKind => "unsupported_kind",
    }

    /// What a phone answered.
    PhoneAnswerKind {
        Approval => "approval",
        Question => "question",
    }

    /// What became of a phone's answer.
    PhoneAnswerOutcome {
        /// It was typed into the Agent's terminal.
        Written => "written",
        /// Nothing was typed.
        Refused => "refused",
        /// It may have been typed.
        Unknown => "unknown",
    }

    /// What a team's store was asked for.
    TeamStep {
        /// Letting a member in.
        Admit => "admit",
        /// Answering one.
        Serve => "serve",
        Open => "open",
        Close => "close",
    }

    /// Which step of the messages between the person and their Agents (Work).
    WorkStep {
        /// Going through what waits for the Agents.
        Route => "route",
        /// Deciding what an Agent gets.
        Decide => "decide",
        /// Handing an Agent its message.
        HandOn => "hand_on",
        /// Putting a message's file where its Agent opens it.
        PutFile => "put_file",
        /// Removing files that no message came for.
        SweepFiles => "sweep_files",
        KeepNotice => "keep_notice",
        ReadOrders => "read_orders",
        /// Taking back what a removed Agent asks.
        WithdrawQuestions => "withdraw_questions",
        /// Passing a question whose time came.
        PassQuestion => "pass_question",
        /// Telling its Agent so.
        TellPassed => "tell_passed",
        Close => "close",
    }

    /// Which step of a Chat's own work.
    ChatStep {
        /// Reading which Agents have work.
        ReadWork => "read_work",
        /// Going on with one Agent's.
        Continue => "continue",
        PublishGoal => "publish_goal",
        /// Telling a relaunched Chat that its previous turn was cut off.
        TellCutTurn => "tell_cut_turn",
    }

    /// What a moved Agent's new target is.
    SuccessorTarget {
        Session => "session",
        Conversation => "conversation",
    }

    /// What a Host held as an agent's first prompt.
    HeldText {
        /// A Message typed into a terminal without an inbox.
        Message => "message",
    }

    /// What a project move could not establish about the provider.
    MoveProbe {
        Version => "version",
        SessionList => "session_list",
        ProcessTable => "process_table",
        ProcessStart => "process_start",
        ProcessArguments => "process_arguments",
        WorkerRecord => "worker_record",
        BackgroundCheck => "background_check",
    }

    ProbeFailure {
        Lookup => "lookup",
        Spawn => "spawn",
        TimedOut => "timed_out",
        Exited => "exited",
        Signaled => "signaled",
        OutputLimit => "output_limit",
        Unreadable => "unreadable",
        MissingSession => "missing_session",
        MissingFolder => "missing_folder",
        Join => "join",
    }

    /// Which auxiliary store read fell back during an Agent runtime move.
    MoveReadStep {
        StoppedTurn => "stopped_turn",
        StillStopped => "still_stopped",
        RecoveryOwner => "recovery_owner",
    }

    /// Why an unfinished managed rehost was retired.
    MoveEnd {
        Refused => "refused",
        ConversationWentOn => "conversation_went_on",
        AgentStopped => "agent_stopped",
    }

    /// Why a completed managed rehost was not published to an Agent.
    MoveUnpublished {
        NoAgent => "no_agent",
        Failed => "failed",
        CompletedFailed => "completed_failed",
        ConversationWentOn => "conversation_went_on",
    }

    /// Which auxiliary lookup failed while sweeping unfinished managed rehosts.
    MoveCheckStep {
        Edges => "edges",
        Conversation => "conversation",
        AgentStop => "agent_stop",
    }

    /// When a browser wasn't closed for sure.
    BrowserMoment {
        /// Starting it had failed.
        Start => "start",
        /// The backend was ending.
        End => "end",
    }

    /// What pull requests were read for.
    PullRequestStep {
        /// To see what is new.
        Look => "look",
        /// To show them with their Runs.
        List => "list",
    }

    /// Whose integration or folder trust was left out.
    LeftOut {
        All => "all",
        /// Every provider whose hooks are scripts.
        Scripts => "scripts",
        Claude => "claude",
        Codex => "codex",
        Pi => "pi",
        Gemini => "gemini",
        QwenCode => "qwen-code",
        Antigravity => "antigravity",
        OpenClaude => "openclaude",
        OpenCode => "opencode",
        Other => "other",
    }
}

impl LeftOut {
    pub(crate) fn named(provider: &str) -> Self {
        match provider {
            "claude" => Self::Claude,
            "codex" => Self::Codex,
            "pi" => Self::Pi,
            "gemini" => Self::Gemini,
            "qwen-code" => Self::QwenCode,
            "antigravity" => Self::Antigravity,
            "openclaude" => Self::OpenClaude,
            "opencode" => Self::OpenCode,
            _ => Self::Other,
        }
    }
}

impl BackendOperation {
    pub fn of(operation: &str) -> Self {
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
            "agent_spawn.discard" => Self::AgentSpawnDiscard,
            "agent_spawn.list" => Self::AgentSpawnList,
            "sessions.show" => Self::SessionsShow,
            "storage.inspect" => Self::StorageInspect,
            "storage.reclaim" => Self::StorageReclaim,
            "storage.conversations.inspect" => Self::StorageConversationsInspect,
            "storage.conversations.remove" => Self::StorageConversationsRemove,
            "orchestration.message.submit" => Self::OrchestrationMessageSubmit,
            _ => Self::Other,
        }
    }
}

impl ChatProvider {
    pub fn of(provider_id: &str) -> Option<Self> {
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

log_codes! {
    /// How far moving the local backend under Dure's macOS session starter had
    /// come before falling back to running in place (#4060).
    StarterStep {
        StarterNotInstalled => "starter_not_installed",
        // Not a refusal: starter_bundle_invalid
        StarterBundleInvalid => "starter_bundle_invalid",
        OrderBuild => "order_build",
        OrderEncode => "order_encode",
        DeskOpen => "desk_open",
        PlistRender => "plist_render",
        Pipe => "pipe",
        StdioDevNull => "stdio_devnull",
        StdioStderr => "stdio_stderr",
        PlistCreate => "plist_create",
        LaunchctlBootstrap => "launchctl_bootstrap",
        DeskGive => "desk_give",
        DeskHear => "desk_hear",
        NotStarted => "not_started",
        EndedBeforeStarted => "ended_before_started",
        CommitWrite => "commit_write",
    }

    /// A step of a backend's start, in the order they come.
    StartStep {
        /// Opening this log and that of slow statements.
        OpenLogs => "open_logs",
        /// The backend's own folder and what the last one published there.
        PrepareFolder => "prepare_folder",
        /// Hashing the backend's own program and Hmux's.
        HashPrograms => "hash_programs",
        /// Taking the locks and the socket of this backend's generation.
        TakeGeneration => "take_generation",
        /// Asking the backend this one replaces who it is.
        IdentifyPrevious => "identify_previous",
        InspectStore => "inspect_store",
        /// Creating or upgrading the store, with the copy an upgrade takes.
        MigrateStore => "migrate_store",
        ConnectStore => "connect_store",
        RebuildOperations => "rebuild_operations",
        RebuildAgentStarts => "rebuild_agent_starts",
        RebuildPluginChanges => "rebuild_plugin_changes",
        RebuildPluginTargets => "rebuild_plugin_targets",
        RebuildPluginOwnership => "rebuild_plugin_ownership",
        /// Preparing what runs the Chats of each provider.
        PrepareChats => "prepare_chats",
        /// Writing what Dure adds to the providers' settings.
        ProviderIntegrations => "provider_integrations",
        /// Putting the backend's services together.
        AssembleServices => "assemble_services",
        /// This run's record, and those of runs that ended without a word.
        RecordRun => "record_run",
        PublishDescriptor => "publish_descriptor",
    }
}

log_events! {
    /// This backend panicked at a place in its code. `message` is there only
    /// when it is a text of the program's own.
    backend_panicked(place: Option<CodePlace>, message: Option<FixedMessage>);

    /// An earlier backend ended without a word, as after a kill, a crash
    /// below its own code or a power loss. `ran_for` is up to its last sign.
    earlier_backend_lost(ran_for: Duration);

    /// This backend took long from its start until it could answer first:
    /// `total`, by its `steps`. `unnamed` is what no step accounts for, and
    /// `schema_from` is none for a new store (#4458).
    backend_start_slow(
        total: Duration,
        slowest: Option<StartStep>,
        steps: StepTimes,
        unnamed: Duration,
        schema_from: Option<Count>,
        schema_to: Option<Count>,
    );

    /// A backend's start failed or was stopped in `step`, after `total`,
    /// before it could answer. Both schemas are none until the store's was
    /// read (#4458).
    backend_start_unfinished(
        step: Option<StartStep>,
        total: Duration,
        slowest: Option<StartStep>,
        steps: StepTimes,
        unnamed: Duration,
        schema_from: Option<Count>,
        schema_to: Option<Count>,
    );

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

    /// A file of Dure's own could not be read, written or removed.
    own_file_failed(file: OwnFile, step: FileStep, errno: Option<SystemCode>);

    /// A backend ended with this many messages of a Chat not stored. An answer
    /// they were part of has a hole until it ends: a next backend that goes on
    /// with the same provider then stores it as the provider recorded it.
    messages_not_stored(conversation: Option<ConversationId>, count: Count);

    /// An answer stays as it was shown, though the provider's record of it
    /// differs. The lengths are in bytes.
    answer_kept_as_shown(conversation: Option<ConversationId>, shown: Count, recorded: Count);

    /// An attach to a running Codex was given up: more than `limit` bytes came
    /// before its replies.
    codex_attach_given_up(conversation: Option<ConversationId>, limit: Count);

    /// A step of a Chat's own work failed, such as sending what is queued.
    chat_step_failed(agent: Option<AgentId>, step: ChatStep, reason: Option<Reason>, retries: bool);

    /// Nothing goes on with the Chats' work any more until the backend starts
    /// again.
    chat_work_stopped(reason: Option<Reason>);

    /// A notice a conversation had dropped was not queued again.
    notice_not_requeued(conversation: Option<ConversationId>);

    /// A Host did not take the ID of the conversation its provider runs, so it
    /// files the session's end without it.
    conversation_not_filed();

    /// A round over all Hosts failed. Tried again later.
    host_round_failed(reason: Option<Reason>);

    /// An Agent whose runtime changed was not told its successor notice
    /// (such as carried-over scheduled prompts or a continued turn).
    successor_not_told(
        target: SuccessorTarget,
        change: Option<ChangeId>,
        conversation: Option<ConversationId>,
        may_have_read_it: bool,
    );

    /// A Message its agent's Host held for the agent's start never reached
    /// the agent, or nobody knows whether it did, and it is not sent again.
    first_prompt_not_given(held: HeldText, may_have_read_it: bool);

    /// The system error number, exit status or signal when there is one.
    project_move_probe_failed(step: MoveProbe, reason: ProbeFailure, code: Option<SystemCode>);

    /// An auxiliary store read failed during an Agent runtime move, so the
    /// move fell back safely.
    move_context_not_read(
        step: MoveReadStep,
        agent: Option<AgentId>,
        conversation: Option<ConversationId>,
        change: Option<ChangeId>,
    );

    /// A Chat stayed on an older build's Host after a quiet move attempt
    /// failed for a reason other than being busy.
    chat_host_move_failed(conversation: Option<ConversationId>);

    /// A Chat's withheld stopped-session row could not be written, so the Chat
    /// may still read as running.
    chat_move_session_unclosed(agent: Option<AgentId>);

    /// A stop left an Agent's session running as it was, for a cause the
    /// refusal of the change that asked for it doesn't tell the person.
    source_kept(agent: Option<AgentId>, change: Option<ChangeId>, cause: Option<Reason>);

    /// A round over all Hosts went on without this Agent: the store did not
    /// say which Host it has.
    host_round_skipped(agent: Option<AgentId>);

    /// The list of resting Agents went on without this one: the store did not
    /// say what its runtime is.
    resting_agent_skipped(agent: Option<AgentId>);

    /// An Agent's move to another Host that nobody had finished was completed
    /// by the backend. Whoever asks for a move makes its ID, in a shape of
    /// their own, so these events have none.
    move_completed_late();

    /// A completed move was published to its Agent by a later recovery sweep.
    move_published_late();

    /// A completed move could not be published to its Agent.
    move_not_published(why: MoveUnpublished);

    /// Such a move was given up before it stopped anything, or retired because
    /// its conversation moved on in another session.
    move_given_up(why: MoveEnd);

    /// An auxiliary lookup failed during managed rehost recovery.
    move_check_failed(step: MoveCheckStep);

    /// Unfinished moves could not be gone through. Tried again later.
    moves_not_recovered();

    /// A browser may still run.
    browser_not_closed(when: BrowserMoment);

    /// Observed pull requests could not be read.
    pull_requests_not_read(step: PullRequestStep);

    /// Agents of this provider can't start in a terminal here: what Dure adds
    /// to its settings could not be written.
    provider_left_out(provider: LeftOut, errno: Option<SystemCode>);

    /// What an account shares with the others could not be brought up to date.
    account_sharing_left(what: SharedByAccounts);

    /// A provider's own copy in an account's folder was set aside, under a
    /// new name beside it, to make the folder's link to the shared one. The
    /// account could not start before (#3866).
    account_copy_set_aside(what: ProviderCopy);

    /// A folder could not take on the provider trust the person gave its
    /// repository, or gave it on another account.
    worktree_trust_not_carried(provider: LeftOut);

    /// Folder trust Dure added could not be removed after its worktree went or
    /// the person took back the trust it came from.
    worktree_trust_not_removed();

    /// What Dure adds to the providers' settings stays as it was.
    integrations_kept(requirement: Option<Reason>);

    /// Cards still awaiting recovery at the next workspace opening.
    secret_wait_recovery_failed(count: Count);

    /// A waiting answer ended on a backend stop, with this much time left.
    secret_wait_interrupted(count: Count, remaining_ms: WaitTimes);

    /// An entry of Dure's folder on Windows could not be closed to other
    /// accounts, or not be made closed. `home` is the folder itself, in which
    /// nothing was closed then. Unnamed where this list doesn't know its name.
    home_entry_left_open(entry: Option<HomeEntry>, errno: Option<SystemCode>);

    /// Temporary SSH folders that earlier runs left were removed.
    ssh_folders_removed(count: Count);

    /// The backend runs in the systemd scope it was started from, and the
    /// system may end it together with what else runs there.
    shares_its_callers_scope(errno: Option<SystemCode>);

    /// The backend could not move under Dure's macOS session starter and runs
    /// in its caller's process tree instead (#4060).
    ran_without_starter(step: StarterStep, code: Option<SystemCode>, elapsed: Duration);

    /// This backend can't host the phones yet. Tried again.
    phones_not_hosted(step: HostingStep, errno: Option<SystemCode>);

    /// Another backend is the current one, so this one let go of the phones.
    phones_let_go();

    /// What is saved of this computer's phone identity can't be used, so
    /// nobody reaches it over the relay.
    phone_home_broken();

    /// The app can't reach the part of the backend that hosts the phones.
    screen_socket_failed(reason: Option<Reason>, errno: Option<SystemCode>);

    /// An alert did not reach a phone.
    phone_alert_not_sent(why: AlertUnsent);

    /// A paired phone answered what an Agent asked in its terminal. `ask`
    /// tells two answers to one session apart, so each has its own line.
    phone_answered(
        phone: Option<PhoneId>,
        session: Option<SessionId>,
        ask: Option<AskId>,
        kind: PhoneAnswerKind,
        outcome: PhoneAnswerOutcome,
    );

    /// A phone's terminal did not open.
    phone_terminal_failed(
        step: PhoneTerminalStep,
        reason: Option<Reason>,
        errno: Option<SystemCode>,
    );

    /// An answer to a phone or a team's member was too large to send. `what` is
    /// the library's code for it.
    phone_frame_not_sent(what: Option<Reason>);

    /// The push service refused a message that names a notice and no agent,
    /// as one from before such messages does, so it went once more as the
    /// service's own sentence. The phone then shows no words: the service
    /// needs its update.
    phone_notice_sent_plain();

    /// The hub set aside a damaged terminal reply record after all reservations expired.
    phone_terminal_replies_set_aside();

    /// This process may hold fewer files open than the phones can need, so
    /// their connections may fail. No limit when the system did not tell it.
    open_files_low(limit: Option<Count>, needed: Count, errno: Option<SystemCode>);

    /// An Agent's notice took long, by its parts.
    notice_slow(
        resolve: Duration,
        keep: Duration,
        admit: Duration,
        alert: Duration,
        total: Duration,
    );

    /// A team hosted here could not be opened, read, written or closed.
    team_store_failed(step: TeamStep, reason: Option<Reason>, errno: Option<SystemCode>);

    /// A team's store that had failed answers its members again.
    team_store_recovered();

    /// A development build takes a device that keeps its keys in a plain file.
    team_test_keys_on();

    /// A step of the messages between the person and their Agents failed.
    work_step_failed(
        step: WorkStep,
        agent: Option<AgentId>,
        reason: Option<Reason>,
        errno: Option<SystemCode>,
    );

    /// This many events were not written: too many at once, or the disk
    /// refused them.
    events_not_written(count: Count);
}
