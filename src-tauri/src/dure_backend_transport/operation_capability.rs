use std::collections::BTreeMap;
use std::sync::LazyLock;

/// A request whose body asks for more than its operation's capability.
struct BodyCapability {
    operations: &'static [&'static str],
    applies: fn(&serde_json::Value) -> bool,
    capability: &'static str,
}

/// What only the backend on this computer is asked: what it alone knows of a
/// server's agents (#2823). No backend over SSH is checked for it.
const ONLY_HERE: &str = "agent_manager.servers.v1";
const CLOUD_ENVIRONMENTS: &str = "agent_spawn.cloud_environments.v1";
const CLOUD: &str = "agent_spawn.cloud.v1";
const REMOTE_CLOUD: &str = "agent_spawn.cloud_antigravity.v1";
/// The questions about folders (#3460). A server is asked for them only once it
/// can take the person's answer, so one that can't isn't missing them.
const FOLDER_QUESTIONS: &str = "agent_spawn.folder_questions.v1";
/// Which projects a server's providers trust (#4448). One that can't say is only
/// not asked about those added before.
const PROJECT_TRUST: &str = "folder_trust.projects.v1";
/// Tells before a project move is offered that none can work. Without it the
/// move is offered and its preview says so (#3893).
const MOVE_AVAILABILITY: &str = "agent_runtime.project_move.availability.v1";
pub(super) const WORK_LEVELS: &str = "work_levels.v1";
/// Older hosts keep the manual list and the existing launch path.
pub(super) const SUGGEST_PROVIDER: &str = "agent_spawn.suggest_provider.v1";
const AGENT_LOAD: &str = "agent_runtime.load.v1";
/// Starts a handover, and keeps a message sent during one (#4422). Without it
/// the message goes as before.
const REDUCE_CONTEXT: &str = "agent_runtime.reduce_context.v1";
/// Which agent holds a conversation chosen from a history (#4193). Without it
/// the choice goes by the app's own records, as before.
const CONVERSATION_HOLDER: &str = "agent_runtime.conversation.resolve.v1";
/// What a person chose for an agent that goes on by itself (#4529). Asked only
/// of a backend that lists such agents, so one that lists none isn't missing it.
const FAULT_CHOICE: &str = "account_recovery.fault.v1";
/// Heavy command turn queue (#4860). A backend that predates it simply reports
/// no waiting heavy commands.
const HEAVY_TURN: &str = "heavy_turn.v1";
/// Older hosts still start Gemini. They have no install offer.
const GEMINI_EXTENSION: &str = "provider_extension.gemini.v1";
/// New-agent start queue and working-agent limit (#4858). A backend that
/// predates it stays on the immediate launch path and hides the queue UI.
const AGENT_START_QUEUE: &str = "agent_spawn.queue.v1";
/// Per-project allowed account sets (#4643, #3734). Older backends ignore them.
const PROJECT_ACCOUNTS: &str = "project_accounts.v1";
/// Person-confirmed manual-move overrides outside a project's account set.
const PROJECT_ACCOUNTS_MANUAL_MOVE: &str = "project_accounts.manual_move.v1";
/// Per-agent usage detail (#5199, #5223, #5249). Older backends omit the breakdown.
pub(super) const ACCOUNT_USAGE_BY_AGENT_OPERATION: &str = "account_usage.by_agent";
pub(super) const ACCOUNT_USAGE_BY_AGENT: &str = "account_usage.by_agent.v1";
const ACCOUNT_USAGE_BY_AGENT_COMPARE: &str = "account_usage.by_agent.compare.v1";
const ACCOUNT_USAGE_BY_AGENT_MODELS: &str = "account_usage.by_agent.models.v1";

// A newer backend alone must not enable an unshipped writer. Keep the same
// rule in the request gate and the list used to describe a profile's fit.
fn enabled_in_build(capability: &str) -> bool {
    static REMOTE_WRITER: LazyLock<bool> = LazyLock::new(|| {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../cli/lib/control-plane-build-identity.json"
        ))
        .expect("control-plane identity");
        manifest["identity"]["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|cap| cap == REMOTE_CLOUD))
    });
    capability != REMOTE_CLOUD || *REMOTE_WRITER
}

/// Whether a policy names a Claude account in `list`.
fn names_claude(body: &serde_json::Value, list: &str) -> bool {
    let accounts = body.get(list).and_then(serde_json::Value::as_array);
    accounts.is_some_and(|accounts| {
        accounts.iter().any(|account| {
            let provider = account.pointer("/profile/providerId");
            provider.and_then(serde_json::Value::as_str) == Some("claude")
        })
    })
}

/// In order: the first that applies wins.
const BODY_CAPABILITIES: &[BodyCapability] = &[
    BodyCapability {
        operations: &["agent_spawn.choose_place"],
        applies: |body| body.get("note").is_some(),
        capability: "agent_spawn.cloud_task_private.v1",
    },
    BodyCapability {
        operations: &["agent_spawn.preview"],
        applies: |body| body.get("providerConversationFork").is_some(),
        capability: "agent_spawn.conversation_fork.v1",
    },
    BodyCapability {
        operations: &[
            "agent_spawn.start",
            "agent_spawn.preview",
            "agent_spawn.queue.enqueue",
        ],
        applies: |body| {
            body.get("notifyBatchMs").is_some() || body.pointer("/start/notifyBatchMs").is_some()
        },
        capability: "agent_runtime.inbox_wake_policy.v1",
    },
    BodyCapability {
        operations: &["orchestration.invoke"],
        applies: |body| {
            body.pointer("/body/wakeUrgency").is_some()
                || body.pointer("/body/restingAgentId").is_some()
        },
        capability: "agent_runtime.inbox_wake_policy.v1",
    },
    // Only the app's native side sends these (#4625).
    BodyCapability {
        operations: &["team.personal_secret"],
        applies: |body| body.get("kept").is_some() || body.get("endKept").is_some(),
        capability: "agent_secret.kept.v1",
    },
    BodyCapability {
        operations: &["team.personal_secret"],
        applies: |body| {
            body.pointer("/sendFirst/deadlineMs").is_some()
                || body.pointer("/offer/until").is_some()
        },
        capability: "agent_secret.send_first_until.v1",
    },
    BodyCapability {
        operations: &["team.personal_secret"],
        applies: |body| {
            body.pointer("/give/deadlineMs").is_some()
                || body.pointer("/held/until").is_some()
                || body.get("notices").is_some()
                || body.get("told").is_some()
        },
        capability: "agent_secret.until.v1",
    },
    BodyCapability {
        operations: &["team.personal_secret"],
        applies: |body| {
            ["preview", "sendFirst", "offer"]
                .iter()
                .any(|key| body.get(*key).is_some())
        },
        capability: "agent_secret.send_first.v1",
    },
    BodyCapability {
        operations: &["team.personal_secret"],
        applies: |body| body.pointer("/held/seq").is_some(),
        capability: "agent_secret.release_once.v1",
    },
    BodyCapability {
        operations: &["agent_runtime.native.input"],
        applies: |body| body.get("keepDuringHandover").is_some(),
        capability: REDUCE_CONTEXT,
    },
    BodyCapability {
        operations: &["agent_spawn.cloud_environments"],
        applies: |body| body.get("place").is_some(),
        capability: CLOUD_ENVIRONMENTS,
    },
    BodyCapability {
        operations: &["agent_spawn.start", "agent_spawn.preview"],
        applies: |body| body["providerId"] == "antigravity" && body["worktree"]["kind"] == "cloud",
        capability: REMOTE_CLOUD,
    },
    BodyCapability {
        operations: &["agent_spawn.start", "agent_spawn.preview"],
        applies: |body| body["providerId"] == "claude" && body["worktree"]["kind"] == "cloud",
        capability: "agent_spawn.cloud_claude.v1",
    },
    BodyCapability {
        operations: &["agent_spawn.start", "agent_spawn.preview"],
        applies: |body| {
            body.pointer("/worktree/kind")
                .and_then(serde_json::Value::as_str)
                == Some("cloud")
        },
        capability: CLOUD,
    },
    BodyCapability {
        operations: &["agent_spawn.status"],
        applies: |body| {
            body.get("includeStart")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        },
        capability: "agent_spawn.start.v1",
    },
    BodyCapability {
        operations: &["agent_manager.choose"],
        applies: |body| body.get("caller").is_some(),
        capability: "agent_manager.notices.v1",
    },
    BodyCapability {
        operations: &["agent_manager.links", "agent_manager.choose"],
        applies: |body| body.get("profileId").is_some(),
        capability: ONLY_HERE,
    },
    BodyCapability {
        operations: &["browser.resource"],
        applies: |body| {
            matches!(
                body.get("kind").and_then(serde_json::Value::as_str),
                Some("profile_recover" | "profile_recovery_status")
            )
        },
        capability: "browser.profile_recovery.v1",
    },
    // Accounts of other providers an agent goes on with at a limit (#2857):
    // terminals back to Claude, Chats back there, then terminal agents, then
    // Chats. A backend with one of these also has those below it. The first
    // match wins.
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| names_claude(body, "terminalsGoOnWith"),
        capability: "account_recovery.terminals_go_on_with.to_claude.v1",
    },
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| names_claude(body, "goOnWith"),
        capability: "account_recovery.go_on_with.to_claude.v1",
    },
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| body.get("terminalsGoOnWith").is_some(),
        capability: "account_recovery.terminals_go_on_with.v1",
    },
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| body.get("goOnWith").is_some(),
        capability: "account_recovery.go_on_with.v1",
    },
    // The terminal a start replaces, whose Agent may have come to Claude by
    // itself.
    BodyCapability {
        operations: &["agent_runtime.conversation_account.inspect"],
        applies: |body| body.get("session").is_some(),
        capability: "account_recovery.terminals_go_on_with.to_claude.v1",
    },
    // A backend with recovery groups also has account recovery and
    // continuing after a reset.
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| body.get("groups").is_some(),
        capability: "account_recovery.boundary.v1",
    },
    // A backend with this switch also has account recovery.
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| body.get("continueAfterReset").is_some(),
        capability: "account_recovery.continue_after_reset.v1",
    },
    // A backend that observes its logins on its host also has account
    // recovery; an older one refuses the field (#1432).
    BodyCapability {
        operations: &["provider_recovery.get"],
        applies: |body| body.get("observeLogins").is_some(),
        capability: "account_recovery.login_observation.v1",
    },
    // A backend that names the other provider a wait ends at also lists the
    // waits; an older one refuses the field (#2857).
    BodyCapability {
        operations: &["agent_recovery.waits"],
        applies: |body| body.get("resumeOn").is_some(),
        capability: "account_recovery.waits.resume_on.v1",
    },
    // A backend that suggests an account also has account recovery; an older
    // one refuses the field (#4509).
    BodyCapability {
        operations: &["agent_recovery.read"],
        applies: |body| body.get("suggest").is_some(),
        capability: "account_recovery.suggestion.v1",
    },
    // A restart of an agent whose session already ended, on the conversation
    // the app recorded or on a new one (#4047); an older backend refuses the
    // field. Before `wakeAfterStop`: the first match wins.
    BodyCapability {
        operations: &["agent_runtime.hibernate"],
        applies: |body| body.get("endedConversation").is_some(),
        capability: "agent_runtime.hibernate.wake_after_stop.ended_conversation.v1",
    },
    // A restart that waits for an agent's scheduled tasks, as the automatic
    // "Update agents" run asks; an older backend refuses the field. Before
    // `wakeAfterStop`, which the same body carries: the first match wins.
    BodyCapability {
        operations: &["agent_runtime.hibernate"],
        applies: |body| body.get("scheduledWorkHolds").is_some(),
        capability: "agent_runtime.hibernate.wake_after_stop.scheduled_holds.v1",
    },
    // A restart that explicitly stops running background work left after an
    // ended turn, as "Restart anyway" in Update agents asks; an older backend
    // refuses the field. Before `wakeAfterStop`: the first match wins.
    BodyCapability {
        operations: &["agent_runtime.hibernate"],
        applies: |body| body.get("stopBackgroundWork").is_some(),
        capability: "agent_runtime.hibernate.wake_after_stop.stop_background.v1",
    },
    // The agent that ordered a stop or removal, so delivery does not wake it
    // when the child rested (#4626); an older backend refuses the field.
    BodyCapability {
        operations: &[
            "agent_runtime.stop",
            "agent_runtime.remove",
            "dispatch.stop.apply",
        ],
        applies: |body| body.get("caller").is_some() || body.get("callerClient").is_some(),
        capability: "agent_runtime.stop.caller.v1",
    },
    // A restart once the stop is recorded, the one request "Update agents"
    // sends per agent (#2694); an older backend would only stop the agent.
    BodyCapability {
        operations: &["agent_runtime.hibernate"],
        applies: |body| body.get("wakeAfterStop").is_some(),
        capability: "agent_runtime.hibernate.wake_after_stop.v1",
    },
    // A list that asks for some sessions first, as Update agents asks a
    // backend for its agents' sessions (#2694); an older backend refuses the
    // field.
    BodyCapability {
        operations: &["sessions.list"],
        applies: |body| body.get("prioritized").is_some(),
        capability: "sessions.list.bounded_catalog_v1",
    },
    // Person-confirmed manual move outside a project's allowed account set
    // (#4643, #3734); older backends reject `projectAccountsOverride`. Placed
    // before older `agent_runtime.transition` body rules so first-match-wins
    // always requires `project_accounts.manual_move.v1` whenever present.
    BodyCapability {
        operations: &[
            "agent_runtime.transition",
            "agent_runtime.project_move.preview.v1",
            "agent_runtime.project_move.apply.v1",
        ],
        applies: |body| body.get("projectAccountsOverride").is_some(),
        capability: PROJECT_ACCOUNTS_MANUAL_MOVE,
    },
    // A waiting change that tells its agent to go on once it applied (#4621).
    // A backend that takes the field also keeps a change for its agent's
    // rest. Before `atRest`, which holds it: the first match wins.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| body.pointer("/atRest/goesOn").is_some(),
        capability: "agent_runtime.transition.at_rest.goes_on.v1",
    },
    // A move to another provider that waits for its agent's rest (#2857): a
    // backend with only the entry below never makes it. The first match wins.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| body.get("atRest").is_some() && body.get("targetProviderId").is_some(),
        capability: "agent_runtime.transition.provider_move.when_idle.v1",
    },
    // A change that waits for its agent's rest instead of being refused
    // while the agent is busy (#3902); an older backend refuses the field.
    // Before the two entries below, whose fields the same body may carry:
    // the first match wins.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| body.get("atRest").is_some(),
        capability: "agent_runtime.transition.at_rest.v1",
    },
    // The login an agent still runs on, chosen while a switch to another
    // waits, keeps it and ends that switch (#3836); an older backend refuses
    // the field.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| body.get("expectedJournalRevision").is_some(),
        capability: "agent_runtime.transition.keep_current_login.v1",
    },
    // Per-project allowed account sets on provider Auto suggestions (#4643):
    // released backends reject unknown `projectId` on `suggest_provider`.
    BodyCapability {
        operations: &["agent_spawn.suggest_provider"],
        applies: |body| body.get("projectId").is_some(),
        capability: PROJECT_ACCOUNTS,
    },
    // Back to Claude's terminal: a backend with only the entry below moves
    // terminals to Codex alone. The first match wins.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| {
            let field = |name| body.get(name).and_then(serde_json::Value::as_str);
            field("targetProviderId") == Some("claude")
                && field("targetInteractionProfile") == Some("native_cli")
        },
        capability: "agent_runtime.transition.provider_move.terminal.to_claude.v1",
    },
    // The same from a terminal to the other provider's terminal: a backend
    // with only the entry below refuses it.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| {
            body.get("targetProviderId").is_some()
                && body
                    .get("targetInteractionProfile")
                    .and_then(serde_json::Value::as_str)
                    == Some("native_cli")
        },
        capability: "agent_runtime.transition.provider_move.terminal.v1",
    },
    // Back to Claude's Chat: a backend with only the entry below moves Chats
    // to Codex alone.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| {
            body.get("targetProviderId")
                .and_then(serde_json::Value::as_str)
                == Some("claude")
        },
        capability: "agent_runtime.transition.provider_move.to_claude.v1",
    },
    // A move to another provider's Chat, which stays the same agent (#2857);
    // an older backend refuses the field.
    BodyCapability {
        operations: &["agent_runtime.transition"],
        applies: |body| body.get("targetProviderId").is_some(),
        capability: "agent_runtime.transition.provider_move.v1",
    },
    // A backend that reads a gap's history also reads older history.
    BodyCapability {
        operations: &["agent_conversation.read_provider_history"],
        applies: |body| body.get("after").is_some(),
        capability: "agent_conversation.read_provider_history.after.v1",
    },
    // A backend with a recorded interface also has project-root runs.
    BodyCapability {
        operations: &["schedule.put"],
        applies: |body| body.pointer("/runTemplate/interactionPreference").is_some(),
        capability: "schedule.interaction_preference_v1",
    },
    BodyCapability {
        operations: &["schedule.put"],
        applies: |body| {
            body.pointer("/runTemplate/worktree/kind")
                .and_then(serde_json::Value::as_str)
                == Some("project_root")
        },
        capability: "schedule.worktree_project_root_v1",
    },
    // Version 2 of the launch defaults carries launch features; an older
    // backend refuses it.
    BodyCapability {
        operations: &[
            "provider_launch_defaults.get",
            "provider_launch_defaults.put",
        ],
        applies: |body| {
            body.get("schemaVersion")
                .and_then(serde_json::Value::as_u64)
                == Some(2)
        },
        capability: "provider_launch_defaults.features.v1",
    },
    BodyCapability {
        operations: &[ACCOUNT_USAGE_BY_AGENT_OPERATION],
        applies: |body| body.get("compare").is_some(),
        capability: ACCOUNT_USAGE_BY_AGENT_COMPARE,
    },
    BodyCapability {
        operations: &["schedule.occurrences", "schedule.inspect"],
        applies: |body| {
            body.get("includeRuntime")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        },
        capability: "schedule.runtime_observation_v1",
    },
];

pub(super) fn operation_body_capability(
    operation: &str,
    body: &serde_json::Value,
) -> Option<&'static str> {
    BODY_CAPABILITIES
        .iter()
        .find(|variant| variant.operations.contains(&operation) && (variant.applies)(body))
        .map(|variant| variant.capability)
        .or_else(|| operation_capability(operation))
        .filter(|capability| enabled_in_build(capability))
}

/// The backend operations this app sends (`operations.json`), each with the
/// capability the backend has to declare for it. The backend's own tests send
/// it every one of them, and the frontend takes the type of an operation's
/// name from the same file (`src/lib/ipc/dureBackend.ts`).
///
/// Two ask for a capability that is not theirs. A backend that predates
/// `agent_runtime.conversation_account.inspect` refuses it, and a launch then
/// starts without the answer. One that predates
/// `provider_credential_profile.select` refuses it too, which costs only Runs
/// started while the app is closed.
#[derive(serde::Deserialize)]
struct Operations {
    /// Sent by a window. A screen that sends one missing here doesn't compile.
    screens: BTreeMap<String, String>,
    /// Sent by a window to the backend on this computer alone, such as what
    /// it records of the remote backends this computer uses (#1799). A
    /// backend over SSH isn't checked for their capabilities.
    local: BTreeMap<String, String>,
    /// Sent by QA pages as well, in a development build alone.
    qa: BTreeMap<String, String>,
    /// Sent by the app itself: for the phone hub and the phone's chat, and
    /// the usage refresh its usage check asks of the backend on this
    /// computer (#3202). No window may send one that is only here.
    app: BTreeMap<String, String>,
}

static OPERATIONS: LazyLock<Operations> = LazyLock::new(|| {
    serde_json::from_str(include_str!("operations.json"))
        .expect("operations.json is four objects of names")
});

/// The capability of an operation a window may send.
pub(super) fn window_operation_capability(
    operation: &str,
    development: bool,
) -> Option<&'static str> {
    let listed = &*OPERATIONS;
    listed
        .screens
        .get(operation)
        .or_else(|| listed.local.get(operation))
        .or_else(|| listed.qa.get(operation).filter(|_| development))
        .map(String::as_str)
}

/// The profile of the backend on this computer: the one route what `local`
/// lists may go on.
const LOCAL_PROFILE: &str = "local";

/// What only a page in one of the app's full windows may send: asking the
/// person for consent, a profile's or a relay's (#1799), removing old
/// provider conversations after confirmation (#4898), or answering a pull
/// request for the person (#4940). Settings opens in a full window, the main
/// one or one torn out.
const FULL_WINDOWS_ONLY: [&str; 10] = [
    "agent_runtime.resume_choice.answer",
    "agent_runtime.resume_choice.set",
    "agent_runtime.pr_review.person_answer.v1",
    "client_link.consent.ask",
    "client_link.consent.wait",
    "client_link.consent.put",
    "client_link.relay.ask",
    "client_link.relay.put",
    "macos_local_network.request",
    "storage.conversations.remove",
];

/// Why a window's page may not send an operation.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WindowRefusal {
    /// `operations.json` doesn't list it for windows of this build.
    NotListed,
    /// It goes to the backend on this computer alone, and the route names
    /// another profile, or none.
    LocalOnly,
    /// It asks the person for consent, and the page isn't a full window's.
    FullWindowOnly,
}

/// Whether a window's page may send `operation` on a route to `profile_id`
/// (`None`: whichever profile is selected), from one of the app's full
/// windows or not.
pub(super) fn window_may_send(
    operation: &str,
    profile_id: Option<&str>,
    full_window: bool,
    development: bool,
) -> Result<(), WindowRefusal> {
    if window_operation_capability(operation, development).is_none() {
        return Err(WindowRefusal::NotListed);
    }
    if OPERATIONS.local.contains_key(operation) && profile_id != Some(LOCAL_PROFILE) {
        return Err(WindowRefusal::LocalOnly);
    }
    if FULL_WINDOWS_ONLY.contains(&operation) && !full_window {
        return Err(WindowRefusal::FullWindowOnly);
    }
    Ok(())
}

/// Every capability a window's request can need in a release: what screens
/// send, and what their bodies can ask for beyond it. A configured backend
/// that lacks one of them can't serve all of this app (#1751). What windows
/// send to the backend on this computer alone, and what the app sends
/// itself, go to that backend, which is this app's own release.
pub(super) fn requestable_capabilities() -> impl Iterator<Item = &'static str> {
    OPERATIONS
        .screens
        .values()
        .map(String::as_str)
        .chain(
            BODY_CAPABILITIES
                .iter()
                .filter(|variant| {
                    variant
                        .operations
                        .iter()
                        .any(|name| OPERATIONS.screens.contains_key(*name))
                })
                .map(|variant| variant.capability),
        )
        .filter(|capability| {
            !matches!(
                *capability,
                ONLY_HERE
                    | CLOUD
                    | FOLDER_QUESTIONS
                    | PROJECT_TRUST
                    | MOVE_AVAILABILITY
                    | SUGGEST_PROVIDER
                    | WORK_LEVELS
                    | "agent_runtime.inbox_wake_policy.v1"
                    | AGENT_LOAD
                    | REDUCE_CONTEXT
                    | CONVERSATION_HOLDER
                    | FAULT_CHOICE
                    | HEAVY_TURN
                    | GEMINI_EXTENSION
                    | AGENT_START_QUEUE
                    | PROJECT_ACCOUNTS
                    | PROJECT_ACCOUNTS_MANUAL_MOVE
                    | ACCOUNT_USAGE_BY_AGENT
                    | ACCOUNT_USAGE_BY_AGENT_COMPARE
                    | ACCOUNT_USAGE_BY_AGENT_MODELS
            ) && enabled_in_build(capability)
        })
}

/// A schedule that sends its prompt to an agent that exists.
const AGENT_TARGETS: &str = "schedule.agent_target_v1";

/// Progress is independent of the target and runtime forms of these reads.
pub(super) fn schedule_progress(operation: &str, declared: &[String]) -> Option<&'static str> {
    const PROGRESS: &str = "schedule.progress_v1";
    (matches!(
        operation,
        "schedule.list" | "schedule.occurrences" | "schedule.inspect"
    ) && declared.iter().any(|name| name == PROGRESS))
    .then_some(PROGRESS)
}

/// Which account keep stopped a scheduled run (#3734), beside the other forms
/// of these reads. An older backend omits it.
pub(super) fn schedule_account_keep(operation: &str, declared: &[String]) -> Option<&'static str> {
    const KEEPS: &str = "account_keeps.v1";
    (matches!(operation, "schedule.occurrences" | "schedule.inspect")
        && declared.iter().any(|name| name == KEEPS))
    .then_some(KEEPS)
}

/// Removal-paused state is independent of the target and runtime forms of
/// `schedule.list` (#5213). Older backends omit it.
pub(super) fn schedule_removal_pause(operation: &str, declared: &[String]) -> Option<&'static str> {
    const REMOVAL_PAUSE: &str = "schedule.removal_pause_v1";
    (operation == "schedule.list" && declared.iter().any(|name| name == REMOVAL_PAUSE))
        .then_some(REMOVAL_PAUSE)
}

/// Extra `account_usage.by_agent` capabilities declared by the backend (#5199, #5223, #5249).
/// `compare.v1` enables the own/fork/unknown split even without `compare: true`;
/// `models.v1` adds cross-login per-model aggregation only when `compare.v1` is also
/// declared and no `accountId` filter is set.
pub(super) fn account_usage_by_agent_optional(
    body: &serde_json::Value,
    declared: &[String],
) -> Vec<&'static str> {
    let mut extras = Vec::new();
    let has_compare = declared
        .iter()
        .any(|name| name == ACCOUNT_USAGE_BY_AGENT_COMPARE);
    if has_compare {
        extras.push(ACCOUNT_USAGE_BY_AGENT_COMPARE);
        if body.get("accountId").is_none()
            && declared
                .iter()
                .any(|name| name == ACCOUNT_USAGE_BY_AGENT_MODELS)
        {
            extras.push(ACCOUNT_USAGE_BY_AGENT_MODELS);
        }
    }
    extras
}

/// The missed word to continue a stopped turn (#4621), in every answer that
/// carries a runtime's receipt. A backend without it says nothing of it.
pub(super) fn turn_notice(operation: &str, declared: &[String]) -> Option<&'static str> {
    const NOTICE: &str = "agent_runtime.turn_notice.v1";
    (matches!(
        operation,
        "agent_runtime.transition"
            | "agent_runtime.projection.inspect"
            | "agent_runtime.native_rehost.reconcile"
            | "agent_runtime.native_resume.publish"
            | "agent_runtime.hibernate"
            | "agent_runtime.wake"
    ) && declared.iter().any(|name| name == NOTICE))
    .then_some(NOTICE)
}

/// Capabilities whose newer forms the app asks for wherever the backend
/// declares one, the newest first. A backend that predates a newer form
/// answers an older one, which the app still reads: a conversation read
/// without typed notices (#1795), without a remote agent's message as a
/// notice (#1799), or without notices' summaries (#2790). A read of the
/// conversation's queue has no capability of its own for them; it asks for
/// the read's, which only a backend with typed queued notices declares.
const NEWER_FORMS: &[(&str, &str)] = &[
    // The activity feed's records say what a prompt waiting on a person
    // waits on (#3475), when an open request began (#4149), when the
    // current compaction began (#4421), why a turn failed (#4550),
    // and when a quiet hour began (#5640). Each
    // form includes the earlier ones.
    (
        "agent_conversation.activity.v1",
        "agent_conversation.activity.quiet.v1",
    ),
    (
        "agent_conversation.activity.v1",
        "agent_conversation.activity.failure.v1",
    ),
    (
        "agent_conversation.activity.v1",
        "agent_conversation.activity.compaction.v1",
    ),
    (
        "agent_conversation.activity.v1",
        "agent_conversation.activity.since.v1",
    ),
    (
        "agent_conversation.activity.v1",
        "agent_conversation.activity.wait.v1",
    ),
    ("agent_conversation.read.v7", "agent_conversation.read.v10"),
    ("agent_conversation.read.v7", "agent_conversation.read.v9"),
    ("agent_conversation.read.v7", "agent_conversation.read.v8"),
    (
        "agent_conversation.subscribe.v7",
        "agent_conversation.subscribe.v10",
    ),
    (
        "agent_conversation.subscribe.v7",
        "agent_conversation.subscribe.v9",
    ),
    (
        "agent_conversation.subscribe.v7",
        "agent_conversation.subscribe.v8",
    ),
    (
        "agent_conversation.read_queue",
        "agent_conversation.read.v10",
    ),
    (
        "agent_conversation.read_queue",
        "agent_conversation.read.v9",
    ),
    (
        "agent_conversation.read_queue",
        "agent_conversation.read.v8",
    ),
    // A backend that sends a schedule's prompt to an agent that exists is
    // asked for such schedules and their runs with every schedule request,
    // whatever else its body asks for (#3508): the app reads both kinds. One
    // that predates them answers the schedules that start agents.
    ("schedule.list", AGENT_TARGETS),
    ("schedule.put", AGENT_TARGETS),
    ("schedule.run_once", AGENT_TARGETS),
    ("schedule.occurrences", AGENT_TARGETS),
    ("schedule.inspect", AGENT_TARGETS),
    ("schedule.runtime_observation_v1", AGENT_TARGETS),
    ("schedule.interaction_preference_v1", AGENT_TARGETS),
    ("schedule.worktree_project_root_v1", AGENT_TARGETS),
];

/// The form of `capability` to ask a backend that declares `declared`.
pub(super) fn declared_form(capability: &'static str, declared: &[String]) -> &'static str {
    NEWER_FORMS
        .iter()
        .find(|(older, newer)| {
            *older == capability && declared.iter().any(|capability| capability == newer)
        })
        .map_or(capability, |(_, newer)| newer)
}

/// The capability of an operation the transport carries, for a window or for
/// the app itself.
pub(crate) fn operation_capability(operation: &str) -> Option<&'static str> {
    window_operation_capability(operation, cfg!(debug_assertions))
        .or_else(|| OPERATIONS.app.get(operation).map(String::as_str))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_single_card_read_requires_release_once() {
        let operation = "team.personal_secret";
        // A backend from before kept values is never sent one, nor asked to end it.
        for body in [
            serde_json::json!({"preview":{},"kept":{}}),
            serde_json::json!({"give":{"deadlineMs":7},"kept":{"project":"p"}}),
            serde_json::json!({"sendFirst":{},"kept":{"project":"p"}}),
            serde_json::json!({"endKept":"e"}),
        ] {
            assert_eq!(
                super::operation_body_capability(operation, &body),
                Some("agent_secret.kept.v1")
            );
        }
        for body in [
            serde_json::json!({"sendFirst":{"deadlineMs":7}}),
            serde_json::json!({"offer":{"seq":1,"until":true}}),
        ] {
            assert_eq!(
                super::operation_body_capability(operation, &body),
                Some("agent_secret.send_first_until.v1")
            );
        }
        for key in ["preview", "sendFirst", "offer"] {
            assert_eq!(
                super::operation_body_capability(operation, &serde_json::json!({(key):{}})),
                Some("agent_secret.send_first.v1")
            );
        }
        for body in [
            serde_json::json!({"give":{"deadlineMs":7}}),
            serde_json::json!({"held":{"seq":1,"until":true}}),
            serde_json::json!({"notices":true}),
            serde_json::json!({"told":{"seq":1}}),
        ] {
            assert_eq!(
                super::operation_body_capability(operation, &body),
                Some("agent_secret.until.v1")
            );
        }
        let mut body = serde_json::json!({"held": {"conversation": "dm"}});
        assert_eq!(
            super::operation_body_capability(operation, &body),
            Some("team.personal_secret.v1")
        );
        body["held"]["seq"] = serde_json::json!(2);
        assert_eq!(
            super::operation_body_capability(operation, &body),
            Some("agent_secret.release_once.v1")
        );
    }

    /// A backend that declares a conversation read's newer forms is asked for
    /// the newest it has; an older one keeps answering the form it has.
    #[test]
    fn a_conversation_read_asks_for_the_newest_form_the_backend_has() {
        let declared = |names: &[&str]| {
            names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        let v9 = [
            "agent_conversation.read.v7",
            "agent_conversation.read.v8",
            "agent_conversation.read.v9",
            "agent_conversation.subscribe.v7",
            "agent_conversation.subscribe.v8",
            "agent_conversation.subscribe.v9",
        ];
        let newest = declared(
            &[
                &v9[..],
                &[
                    "agent_conversation.read.v10",
                    "agent_conversation.subscribe.v10",
                ],
            ]
            .concat(),
        );
        for (capability, typed) in [
            ("agent_conversation.read.v7", "agent_conversation.read.v10"),
            (
                "agent_conversation.subscribe.v7",
                "agent_conversation.subscribe.v10",
            ),
            (
                "agent_conversation.read_queue",
                "agent_conversation.read.v10",
            ),
        ] {
            assert_eq!(super::declared_form(capability, &newest), typed);
        }
        for (capability, typed) in [
            ("agent_conversation.read.v7", "agent_conversation.read.v9"),
            (
                "agent_conversation.subscribe.v7",
                "agent_conversation.subscribe.v9",
            ),
            (
                "agent_conversation.read_queue",
                "agent_conversation.read.v9",
            ),
        ] {
            assert_eq!(super::declared_form(capability, &declared(&v9)), typed);
        }
    }

    /// A backend that declares a conversation read's newer form is asked for
    /// it; an older one keeps answering the form it has.
    #[test]
    fn a_conversation_read_asks_for_typed_notices_only_where_the_backend_has_them() {
        let declared = |names: &[&str]| {
            names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        let newer = declared(&[
            "agent_conversation.read.v7",
            "agent_conversation.read.v8",
            "agent_conversation.subscribe.v7",
            "agent_conversation.subscribe.v8",
        ]);
        let older = declared(&[
            "agent_conversation.read.v7",
            "agent_conversation.subscribe.v7",
        ]);
        for (capability, typed) in [
            ("agent_conversation.read.v7", "agent_conversation.read.v8"),
            (
                "agent_conversation.subscribe.v7",
                "agent_conversation.subscribe.v8",
            ),
            (
                "agent_conversation.read_queue",
                "agent_conversation.read.v8",
            ),
        ] {
            assert_eq!(super::declared_form(capability, &newer), typed);
            assert_eq!(super::declared_form(capability, &older), capability);
        }
        assert_eq!(
            super::declared_form("agent_conversation.inspect_input", &newer),
            "agent_conversation.inspect_input"
        );
    }

    /// A backend that sends a schedule's prompt to an agent that exists is
    /// asked for such schedules with every schedule request a window sends,
    /// whatever its body asks for; an older one is asked as before.
    #[test]
    fn a_schedule_request_asks_for_agent_targets_where_the_backend_has_them() {
        let newer = [super::AGENT_TARGETS.to_owned()];
        let bodies = [
            serde_json::json!({}),
            serde_json::json!({"includeRuntime": true}),
            serde_json::json!({"runTemplate": {"interactionPreference": "native_cli"}}),
            serde_json::json!({"runTemplate": {"worktree": {"kind": "project_root"}}}),
        ];
        let schedule_operations: Vec<&String> = super::OPERATIONS
            .screens
            .keys()
            .filter(|name| name.starts_with("schedule."))
            .collect();
        assert_eq!(schedule_operations.len(), 5);
        for operation in schedule_operations {
            for body in &bodies {
                let capability = super::operation_body_capability(operation, body)
                    .unwrap_or_else(|| panic!("{operation} has a capability"));
                assert_eq!(
                    super::declared_form(capability, &newer),
                    super::AGENT_TARGETS,
                    "{operation} {body}"
                );
                assert_eq!(super::declared_form(capability, &[]), capability);
            }
        }
        // Every capability a schedule request can be sent under has that
        // form, so one added later is not sent without it.
        let of_schedules = |variant: &&super::BodyCapability| {
            variant
                .operations
                .iter()
                .any(|name| name.starts_with("schedule."))
        };
        for variant in super::BODY_CAPABILITIES.iter().filter(of_schedules) {
            assert_eq!(
                super::declared_form(variant.capability, &newer),
                super::AGENT_TARGETS,
                "{}",
                variant.capability
            );
        }
    }

    #[test]
    fn inbox_wake_settings_are_optional_for_existing_backends() {
        assert_eq!(
            super::operation_body_capability(
                "agent_spawn.start",
                &serde_json::json!({ "notifyBatchMs": 600_000 })
            ),
            Some("agent_runtime.inbox_wake_policy.v1")
        );
        assert_eq!(
            super::operation_body_capability(
                "orchestration.invoke",
                &serde_json::json!({ "body": { "wakeUrgency": "quiet" } })
            ),
            Some("agent_runtime.inbox_wake_policy.v1")
        );
        assert!(
            !super::requestable_capabilities().any(|c| c == "agent_runtime.inbox_wake_policy.v1")
        );
    }

    #[test]
    fn follow_checks_has_the_same_window_routes_as_keep_awake() {
        use super::{window_may_send, window_operation_capability};
        for verb in ["get", "set"] {
            let operation = format!("agent_runtime.follow_checks.{verb}");
            let awake = format!("agent_runtime.keep_awake.{verb}");
            assert_eq!(
                window_operation_capability(&operation, false),
                Some("agent_runtime.follow_checks.v1")
            );
            for profile in [None, Some("local"), Some("server")] {
                for full in [true, false] {
                    let allowed = window_may_send(&awake, profile, full, false);
                    assert_eq!(allowed, Ok(()));
                    assert_eq!(window_may_send(&operation, profile, full, false), allowed);
                }
            }
        }
    }

    #[test]
    fn a_window_showing_an_outside_page_cannot_read_or_set_follow_checks() {
        use crate::dure_backend_transport::DureBackendTransportState;
        use crate::full_window::test_support::{self, invoke_from, window};
        use serde_json::json;

        let app = test_support::app(
            tauri::test::mock_builder()
                .manage(DureBackendTransportState::default())
                .invoke_handler(tauri::generate_handler![
                    crate::dure_backend_transport::dure_backend_request
                ]),
        );
        let popout = window(&app, "win-popout-agent-1");
        for verb in ["get", "set"] {
            let mut body = json!({"schemaVersion": 1, "agentId": "agent-1"});
            if verb == "set" {
                body["followChecks"] = json!(true);
            }
            let refused = invoke_from(
                &popout,
                "https://example.com/",
                "dure_backend_request",
                json!({
                    "route": { "kind": "selected", "profileId": "local" },
                    "operation": format!("agent_runtime.follow_checks.{verb}"),
                    "body": body,
                }),
            )
            .unwrap_err();
            assert!(refused.contains("not allowed"), "{verb}: {refused}");
        }
    }

    /// A QA page's operation is refused in a release, as any other name is.
    #[test]
    fn a_release_passes_what_screens_send_and_nothing_of_the_qa_pages() {
        let listed = &*super::OPERATIONS;
        for (operation, capability) in listed.screens.iter().chain(&listed.local) {
            let passed = super::window_operation_capability(operation, false);
            assert_eq!(passed, Some(capability.as_str()), "{operation}");
        }
        for (operation, capability) in &listed.qa {
            assert_eq!(super::window_operation_capability(operation, false), None);
            let passed = super::window_operation_capability(operation, true);
            assert_eq!(passed, Some(capability.as_str()), "{operation}");
        }
    }

    /// What windows send to the backend on this computer alone asks nothing
    /// of a backend over SSH: an older one there still has only an update
    /// available, not a missing feature (#1751).
    #[test]
    fn what_windows_send_only_here_asks_nothing_of_a_backend_over_ssh() {
        let listed = &*super::OPERATIONS;
        let local: Vec<&str> = listed.local.keys().map(String::as_str).collect();
        assert_eq!(
            local,
            [
                "agent_runtime.native_session.resolve.v1",
                "agent_runtime.pr_review.person_answer.v1",
                "agent_runtime.pr_review.waiting.v1",
                "agent_runtime.reduce_context.v1",
                "agent_runtime.resume_choice.answer",
                "agent_runtime.resume_choice.get",
                "agent_runtime.resume_choice.set",
                "agent_spawn.child_result_policy.put",
                "agent_spawn.choose_place",
                "agent_spawn.cloud_choice",
                "agent_spawn.cloud_environments",
                "agent_spawn.cloud_offer",
                "client_link.consent.ask",
                "client_link.consent.put",
                "client_link.consent.remove",
                "client_link.consent.wait",
                "client_link.consents",
                "client_link.relay.ask",
                "client_link.relay.put",
                "client_link.relay.remove",
                "macos_local_network.request",
                "macos_local_network.status",
                "projects.reader",
                "projects.resolve",
                "provider_credential_profile.clear_name",
                "provider_credential_profile.forget",
                "provider_credential_profile.rename",
                "storage.conversations.inspect",
                "storage.conversations.remove",
            ]
        );
        for operation in &local {
            assert!(!listed.screens.contains_key(*operation), "{operation}");
        }
        assert_eq!(
            super::window_operation_capability("agent_runtime.load.v1", false),
            Some(super::AGENT_LOAD)
        );
        assert_eq!(
            super::window_operation_capability("agent_runtime.reduce_context.v1", false),
            Some(super::REDUCE_CONTEXT)
        );
        let asked: std::collections::BTreeSet<&str> = super::requestable_capabilities().collect();
        for capability in [
            super::ONLY_HERE,
            "agent_secret.kept.v1",
            "agent_secret.release_once.v1",
            "agent_secret.send_first.v1",
            "agent_secret.until.v1",
            "agent_secret.send_first_until.v1",
            super::CLOUD,
            super::CLOUD_ENVIRONMENTS,
            super::REMOTE_CLOUD,
            super::FOLDER_QUESTIONS,
            super::PROJECT_TRUST,
            super::MOVE_AVAILABILITY,
            super::SUGGEST_PROVIDER,
            super::WORK_LEVELS,
            super::AGENT_LOAD,
            super::REDUCE_CONTEXT,
            super::CONVERSATION_HOLDER,
            super::FAULT_CHOICE,
            super::HEAVY_TURN,
            "macos_local_network.v1",
            super::GEMINI_EXTENSION,
            "agent_runtime.native_session.resolve.v1",
            "agent_runtime.pr_review.person_answer.v1",
            "agent_runtime.pr_review.waiting.v1",
            "agent_spawn.choose_place.v1",
            "agent_spawn.cloud_choice.v1",
            "agent_spawn.cloud_offer.v1",
            "client_link.v1",
            "client_link.relay.v1",
            "projects.reader",
            "projects.resolve",
            "provider_credential_profile.clear_name.v1",
            "provider_credential_profile.forget.v1",
            "provider_credential_profile.rename.v1",
            "storage.conversations.v1",
            "storage.conversations.remove.v1",
        ] {
            assert!(!asked.contains(capability), "{capability} {asked:?}");
        }
    }

    /// What `local` lists goes on the route to this computer's backend alone;
    /// what `screens` lists goes on any route.
    #[test]
    fn what_windows_send_only_here_goes_on_no_other_route() {
        use super::{window_may_send, WindowRefusal};
        for operation in super::OPERATIONS.local.keys() {
            assert_eq!(
                window_may_send(operation, Some("local"), true, false),
                Ok(()),
                "{operation}"
            );
            for elsewhere in [Some("remote-a"), Some("Local"), None] {
                assert_eq!(
                    window_may_send(operation, elsewhere, true, false),
                    Err(WindowRefusal::LocalOnly),
                    "{operation} {elsewhere:?}"
                );
            }
        }
        for profile in [Some("local"), Some("remote-a"), None] {
            assert_eq!(
                window_may_send("agent_conversation.read", profile, false, false),
                Ok(())
            );
        }
        assert_eq!(
            window_may_send("phone_hub.pair", Some("local"), true, false),
            Err(WindowRefusal::NotListed)
        );
    }

    /// Only a page in one of the app's full windows asks the person for
    /// consent; what reads or withdraws it may come from any window.
    #[test]
    fn only_a_full_window_asks_for_consent() {
        use super::{window_may_send, WindowRefusal, FULL_WINDOWS_ONLY};
        assert!(FULL_WINDOWS_ONLY.contains(&"agent_runtime.pr_review.person_answer.v1"));
        for operation in FULL_WINDOWS_ONLY {
            assert!(
                super::OPERATIONS.local.contains_key(operation),
                "{operation}"
            );
            assert_eq!(
                window_may_send(operation, Some("local"), true, false),
                Ok(())
            );
            assert_eq!(
                window_may_send(operation, Some("local"), false, false),
                Err(WindowRefusal::FullWindowOnly),
                "{operation}"
            );
        }
        for operation in [
            "client_link.consents",
            "client_link.consent.remove",
            "client_link.relay.remove",
        ] {
            assert_eq!(
                window_may_send(operation, Some("local"), false, false),
                Ok(()),
                "{operation}"
            );
        }
    }

    /// The phone's chat reaches the backend through the app. What it sends
    /// stays known when no screen sends it any more.
    #[test]
    fn the_phone_s_chat_does_not_depend_on_what_screens_send() {
        let chat = include_str!("../../../crates/dure-app/phone-hub/src/agent_chat.rs");
        let names: std::collections::BTreeSet<&str> = chat
            .split('"')
            .skip(1)
            .step_by(2)
            .filter(|text| text.starts_with("agent_conversation."))
            .collect();
        assert!(names.len() >= 8, "{names:?}");
        for operation in names {
            let own = super::OPERATIONS.app.get(operation).map(String::as_str);
            assert!(own.is_some(), "{operation}");
            assert_eq!(own, super::operation_capability(operation), "{operation}");
        }
    }

    #[test]
    fn the_phone_hub_operations_need_its_one_capability() {
        for operation in [
            "phone_hub.status",
            "phone_hub.enable",
            "phone_hub.pair",
            "phone_hub.draw_code",
            "phone_hub.withdraw_code",
            "phone_hub.devices",
            "phone_hub.revoke",
            "phone_hub.alert",
            "phone_hub.alert_rules",
            "phone_hub.alert_told",
            "phone_hub.phone_answers",
            "phone_hub.start_over",
            "phone_hub.team_create",
            "phone_hub.team_seal",
            "phone_hub.team_link",
            "phone_hub.team_list",
            "phone_hub.team_freeze",
            "phone_hub.team_unfreeze",
            "phone_hub.team_delete",
        ] {
            assert_eq!(super::operation_capability(operation), Some("phone_hub.v1"));
        }
        // The app never turns the backend's hub off: removing a device is
        // the only off switch it offers.
        assert_eq!(super::operation_capability("phone_hub.disable"), None);
        // A maintainer's, from the CLI: never the app's.
        assert_eq!(super::operation_capability("phone_hub.team_trial"), None);
    }

    #[test]
    fn a_change_that_waits_for_rest_needs_the_backend_that_keeps_it() {
        let operation = "agent_runtime.transition";
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({"agentId": "agent-1", "atRest": {"goesOn": true}})
            ),
            Some("agent_runtime.transition.at_rest.goes_on.v1")
        );
        // Whatever else the body carries: the first match decides.
        for (body, capability) in [
            (
                serde_json::json!({"agentId": "agent-1", "atRest": {}}),
                "agent_runtime.transition.at_rest.v1",
            ),
            (
                serde_json::json!({"agentId": "agent-1", "atRest": {}, "targetProviderId": "codex"}),
                "agent_runtime.transition.provider_move.when_idle.v1",
            ),
        ] {
            assert_eq!(
                super::operation_body_capability(operation, &body),
                Some(capability)
            );
        }
        assert_eq!(
            super::operation_body_capability(operation, &serde_json::json!({"agentId": "agent-1"})),
            super::operation_capability(operation)
        );
    }

    #[test]
    fn a_move_to_another_provider_needs_the_backend_that_makes_it() {
        let operation = "agent_runtime.transition";
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({"agentId": "agent-1", "targetProviderId": "codex"})
            ),
            Some("agent_runtime.transition.provider_move.v1")
        );
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({
                    "agentId": "agent-1",
                    "targetProviderId": "codex",
                    "targetInteractionProfile": "native_cli"
                })
            ),
            Some("agent_runtime.transition.provider_move.terminal.v1")
        );
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({
                    "agentId": "agent-1",
                    "targetProviderId": "claude",
                    "targetInteractionProfile": "native_cli"
                })
            ),
            Some("agent_runtime.transition.provider_move.terminal.to_claude.v1")
        );
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({
                    "agentId": "agent-1",
                    "targetProviderId": "claude",
                    "targetInteractionProfile": "structured_protocol"
                })
            ),
            Some("agent_runtime.transition.provider_move.to_claude.v1")
        );
        assert_eq!(
            super::operation_body_capability(operation, &serde_json::json!({"agentId": "agent-1"})),
            super::operation_capability(operation)
        );
    }

    #[test]
    fn keeping_the_current_login_needs_the_backend_that_keeps_it() {
        let operation = "agent_runtime.transition";
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({
                    "agentId": "agent-1",
                    "expectedOperationId": "operation-1",
                    "expectedJournalRevision": 2
                })
            ),
            Some("agent_runtime.transition.keep_current_login.v1")
        );
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({"agentId": "agent-1", "expectedOperationId": "operation-1"})
            ),
            super::operation_capability(operation)
        );
    }

    #[test]
    fn the_missed_word_to_continue_is_asked_for_only_where_the_backend_has_it() {
        let notice = "agent_runtime.turn_notice.v1";
        assert!(!super::requestable_capabilities().any(|name| name == notice));
        let declared = [notice.to_owned()];
        for operation in [
            "agent_runtime.transition",
            "agent_runtime.projection.inspect",
        ] {
            assert_eq!(super::turn_notice(operation, &declared), Some(notice));
            assert_eq!(super::turn_notice(operation, &[]), None);
        }
        assert_eq!(super::turn_notice("agent_runtime.stop", &declared), None);
    }

    #[cfg(unix)]
    #[test]
    fn schedule_progress_is_optional_and_adds_to_the_read_capabilities() {
        use super::super::{ProfileEndpoint, SupportedOperation};
        use dure_backend_client::test_support::ssh_selected;
        use serde_json::json;

        let progress = "schedule.progress_v1";
        assert!(!super::requestable_capabilities().any(|name| name == progress));
        for (name, body) in [
            ("schedule.list", json!({})),
            ("schedule.occurrences", json!({})),
            ("schedule.inspect", json!({})),
            ("schedule.occurrences", json!({"includeRuntime": true})),
            ("schedule.inspect", json!({"includeRuntime": true})),
            ("schedule.put", json!({})),
            ("schedule.run_once", json!({})),
        ] {
            let operation = SupportedOperation::parse(name, &body).unwrap();
            let mut selected = ssh_selected(ProfileEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port: 4681,
            });
            for primary in [operation.capability, super::AGENT_TARGETS] {
                selected.profile.expected.capabilities.push(primary.into());
                let mut expected = operation.required(&selected, &body).unwrap();
                assert!(expected.contains(&primary));
                assert!(!expected.contains(&progress));
                selected.profile.expected.capabilities.push(progress.into());
                if !matches!(name, "schedule.put" | "schedule.run_once") {
                    expected.push(progress);
                }
                assert_eq!(
                    operation.required(&selected, &body).unwrap(),
                    expected,
                    "{name} {body}"
                );
                selected.profile.expected.capabilities.pop();
            }
        }
    }

    #[test]
    fn a_run_names_its_account_keep_where_the_backend_knows_keeps() {
        let keeps = "account_keeps.v1";
        let declared = [keeps.to_owned()];
        for operation in ["schedule.occurrences", "schedule.inspect"] {
            let named = super::schedule_account_keep(operation, &declared);
            assert_eq!(named, Some(keeps));
            assert_eq!(super::schedule_account_keep(operation, &[]), None);
        }
        let listed = super::schedule_account_keep("schedule.list", &declared);
        assert_eq!(listed, None);
    }

    #[cfg(unix)]
    #[test]
    fn schedule_removal_pause_is_optional_and_adds_to_the_read_capabilities() {
        use super::super::{ProfileEndpoint, SupportedOperation};
        use dure_backend_client::test_support::ssh_selected;
        use serde_json::json;

        let removal_pause = "schedule.removal_pause_v1";
        assert!(!super::requestable_capabilities().any(|name| name == removal_pause));
        for (name, body) in [
            ("schedule.list", json!({})),
            ("schedule.inspect", json!({})),
            ("schedule.occurrences", json!({})),
            ("schedule.put", json!({})),
            ("schedule.run_once", json!({})),
        ] {
            let operation = SupportedOperation::parse(name, &body).unwrap();
            let mut selected = ssh_selected(ProfileEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port: 4681,
            });
            for primary in [operation.capability, super::AGENT_TARGETS] {
                selected.profile.expected.capabilities.push(primary.into());
                let mut expected = operation.required(&selected, &body).unwrap();
                assert!(expected.contains(&primary));
                assert!(!expected.contains(&removal_pause));
                selected
                    .profile
                    .expected
                    .capabilities
                    .push(removal_pause.into());
                if name == "schedule.list" {
                    expected.push(removal_pause);
                }
                assert_eq!(
                    operation.required(&selected, &body).unwrap(),
                    expected,
                    "{name} {body}"
                );
                selected.profile.expected.capabilities.pop();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_selection_is_asked_only_with_its_hint_and_only_of_a_backend_that_has_it() {
        use super::super::{ProfileEndpoint, SupportedOperation};
        use dure_backend_client::test_support::ssh_selected;
        use dure_phone_hub::agent_chat::{ChatHint, SELECTION_CAPABILITY};
        use serde_json::json;

        let body = json!({});
        for (name, hint, asks) in [
            ("agent_conversation.read", Some(ChatHint::Selection), true),
            ("agent_conversation.read", None, false),
            (
                "agent_conversation.inspect",
                Some(ChatHint::Selection),
                false,
            ),
        ] {
            let mut operation = SupportedOperation::parse(name, &body).unwrap();
            operation.hint = hint;
            let mut selected = ssh_selected(ProfileEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port: 4681,
            });
            let capabilities = &mut selected.profile.expected.capabilities;
            capabilities.push(operation.capability.into());
            let older = operation.required(&selected, &body).unwrap();
            assert!(!older.contains(&SELECTION_CAPABILITY), "{name}");
            selected
                .profile
                .expected
                .capabilities
                .push(SELECTION_CAPABILITY.into());
            let mut expected = older;
            if asks {
                expected.push(SELECTION_CAPABILITY);
            }
            assert_eq!(
                operation.required(&selected, &body).unwrap(),
                expected,
                "{name} {hint:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn work_levels_read_and_edit_require_only_the_storage_capability() {
        use super::super::{ProfileEndpoint, SupportedOperation};
        use dure_backend_client::test_support::ssh_selected;
        use serde_json::json;

        for name in ["work_levels.get", "work_levels.put"] {
            let mut selected = ssh_selected(ProfileEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port: 4681,
            });
            let body = json!({"schemaVersion":1});
            let operation = SupportedOperation::parse(name, &body).unwrap();
            assert!(operation.required(&selected, &body).is_err());
            selected
                .profile
                .expected
                .capabilities
                .push(super::WORK_LEVELS.into());
            assert!(operation
                .required(&selected, &body)
                .unwrap()
                .contains(&super::WORK_LEVELS));
        }
    }

    #[cfg(unix)]
    #[test]
    fn provider_suggestion_and_start_require_their_own_capabilities() {
        use super::super::{ProfileEndpoint, SupportedOperation};
        use dure_backend_client::test_support::ssh_selected;
        use serde_json::json;

        let mut selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let start = "agent_spawn.start.v1";
        let choice = "agent_spawn.provider_choice.v1";
        selected.profile.expected.capabilities.push(start.into());
        let query = json!({"schemaVersion":1});
        let read = SupportedOperation::parse("agent_spawn.suggest_provider", &query).unwrap();
        assert!(read.required(&selected, &query).is_err());
        selected
            .profile
            .expected
            .capabilities
            .push(super::SUGGEST_PROVIDER.into());
        assert!(read
            .required(&selected, &query)
            .unwrap()
            .contains(&super::SUGGEST_PROVIDER));
        let body = json!({"prepareOnly":true,"providerId":"auto"});
        let plan = SupportedOperation::parse("agent_spawn.start", &body).unwrap();
        let error = plan.required(&selected, &body).unwrap_err();
        assert_eq!(error.details, Some(json!({"capability":choice})));
        selected.profile.expected.capabilities.push(choice.into());
        let required = plan.required(&selected, &body).unwrap();
        assert!(required.contains(&start) && required.contains(&choice));
        let level = dure_backend_client::WORK_LEVEL_CAPABILITY;
        let body = json!({"providerId":"auto","workLevel":{"kind":"easy"}});
        for (name, capability) in [
            ("agent_spawn.start", start),
            ("agent_spawn.suggest_provider", super::SUGGEST_PROVIDER),
        ] {
            let operation = SupportedOperation::parse(name, &body).unwrap();
            assert!(operation.required(&selected, &body).is_err());
            selected.profile.expected.capabilities.push(level.into());
            let required = operation.required(&selected, &body).unwrap();
            assert!(required.contains(&capability) && required.contains(&level));
            assert_eq!(required.contains(&choice), name == "agent_spawn.start");
            selected.profile.expected.capabilities.pop();
        }
    }

    #[cfg(unix)]
    #[test]
    fn account_choice_adds_to_the_start_capability_on_the_wire() {
        use super::super::{serialize_request, ProfileEndpoint, SupportedOperation};
        use dure_backend_client::test_support::ssh_selected;
        use serde_json::{json, Value};

        let v1 = "agent_spawn.account_choice.v1";
        let v2 = "agent_spawn.account_choice.v2";
        assert!(!super::requestable_capabilities().any(|name| name == v1 || name == v2));
        let mut selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let start = "agent_spawn.start.v1";
        selected.profile.expected.capabilities.push(start.into());
        for choice in ["fixed", "app_selected"] {
            let body = json!({"prepareOnly":true,"accountChoice":choice,
                "executionProfile":{"kind":"credential_reference"}});
            let operation = SupportedOperation::parse("agent_spawn.start", &body).unwrap();
            let mut preview = selected.clone();
            let error = operation.required(&preview, &body).unwrap_err();
            assert_eq!(error.details, Some(json!({"capability":v1})));
            preview.profile.expected.capabilities.push(v1.into());
            let required = operation.required(&preview, &body).unwrap();
            let wire =
                serialize_request(&preview, "id", operation.name, &body, &required, None).unwrap();
            let request: Value = serde_json::from_slice(&wire).unwrap();
            let capabilities = request["expected"]["requiredCapabilities"]
                .as_array()
                .unwrap();
            assert!(capabilities.contains(&json!(start)));
            assert!(capabilities.contains(&json!(v1)));
        }
        let mut body = json!({"prepareOnly":true,"accountChoice":"app_selected",
            "executionProfile":{"kind":"provider_default"}});
        assert_eq!(dure_backend_client::launch_account_capability(&body), v2);
        body["executionProfile"]["kind"] = json!("credential_reference");
        body["worktree"] = json!({"kind":"cloud"});
        assert_eq!(dure_backend_client::launch_account_capability(&body), v2);
        body["accountChoice"] = json!("automatic");
        assert_eq!(
            dure_backend_client::launch_account_capability(&body),
            "agent_spawn.account_choice.v3"
        );
        let body = json!({"prepareOnly":true});
        let operation = SupportedOperation::parse("agent_spawn.start", &body).unwrap();
        assert!(operation
            .required(&selected, &body)
            .unwrap()
            .contains(&start));
    }

    #[test]
    fn cloud_environment_place_needs_the_project_reader() {
        let operation = "agent_spawn.cloud_environments";
        assert_eq!(
            super::operation_body_capability(operation, &serde_json::json!({})),
            Some(super::CLOUD)
        );
        assert_eq!(
            super::operation_body_capability(
                operation,
                &serde_json::json!({"place":{"kind":"no_project"}})
            ),
            Some("agent_spawn.cloud_environments.v1")
        );
    }

    #[test]
    fn fork_preview_requires_conversation_fork_support() {
        let body =
            serde_json::json!({"providerConversationFork":{"sourceConversationRef":"source"}});
        assert_eq!(
            super::operation_body_capability("agent_spawn.preview", &body),
            Some("agent_spawn.conversation_fork.v1")
        );
    }

    #[test]
    fn cloud_destinations_require_a_writer_at_launch() {
        use super::operation_body_capability;
        for operation in ["agent_spawn.start", "agent_spawn.preview"] {
            assert_eq!(
                operation_body_capability(
                    operation,
                    &serde_json::json!({"worktree":{"kind":"cloud"},"providerId":"claude"})
                ),
                Some("agent_spawn.cloud_claude.v1")
            );
            assert_eq!(
                operation_body_capability(
                    operation,
                    &serde_json::json!({"worktree":{"kind":"cloud"},"providerId":"antigravity"})
                ),
                None,
                "this build cannot send a remote terminal start or preview"
            );
            assert_eq!(
                operation_body_capability(
                    operation,
                    &serde_json::json!({"worktree":{"kind":"cloud"}})
                ),
                Some("agent_spawn.cloud.v1")
            );
            assert_eq!(
                operation_body_capability(operation, &serde_json::json!({})),
                super::operation_capability(operation)
            );
        }
    }

    #[test]
    fn moving_notices_requires_an_explicit_caller_and_capability() {
        for caller in [
            serde_json::Value::Null,
            serde_json::json!({"agentId":"parent"}),
        ] {
            assert_eq!(
                super::operation_body_capability(
                    "agent_manager.choose",
                    &serde_json::json!({"caller":caller})
                ),
                Some("agent_manager.notices.v1")
            );
        }
    }

    #[test]
    fn a_servers_agents_need_the_backend_that_knows_their_managers_here() {
        for operation in ["agent_manager.links", "agent_manager.choose"] {
            for (body, capability) in [
                (
                    serde_json::json!({"profileId": "remote-a"}),
                    super::ONLY_HERE,
                ),
                (serde_json::json!({}), "agent_manager.v1"),
            ] {
                assert_eq!(
                    super::operation_body_capability(operation, &body),
                    Some(capability)
                );
            }
        }
    }

    #[test]
    fn launch_defaults_with_features_need_the_backend_that_stores_them() {
        for operation in [
            "provider_launch_defaults.get",
            "provider_launch_defaults.put",
        ] {
            assert_eq!(
                super::operation_body_capability(
                    operation,
                    &serde_json::json!({"schemaVersion": 2})
                ),
                Some("provider_launch_defaults.features.v1")
            );
            assert_eq!(
                super::operation_body_capability(
                    operation,
                    &serde_json::json!({"schemaVersion": 1})
                ),
                Some(operation)
            );
        }
    }

    #[test]
    fn schedule_runtime_observation_requires_explicit_compatible_read() {
        for operation in ["schedule.occurrences", "schedule.inspect"] {
            assert_eq!(
                super::operation_body_capability(
                    operation,
                    &serde_json::json!({"includeRuntime": true})
                ),
                Some("schedule.runtime_observation_v1")
            );
            assert_eq!(
                super::operation_body_capability(operation, &serde_json::json!({})),
                Some(operation)
            );
        }
    }
    use super::operation_capability;

    #[test]
    fn profile_recovery_requires_capability_without_changing_existing_browser_requests() {
        for kind in ["profile_recover", "profile_recovery_status"] {
            assert_eq!(
                super::operation_body_capability(
                    "browser.resource",
                    &serde_json::json!({"kind":kind})
                ),
                Some("browser.profile_recovery.v1")
            );
        }
        assert_eq!(
            super::operation_body_capability(
                "browser.resource",
                &serde_json::json!({"kind":"profile_list"})
            ),
            Some("browser.resource.v1")
        );
    }

    #[test]
    fn project_root_schedules_require_new_capability_but_omission_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {"worktree": {"kind": "project_root"}}})
            ),
            Some("schedule.worktree_project_root_v1")
        );
        assert_eq!(
            operation_body_capability("schedule.put", &serde_json::json!({"runTemplate": {}})),
            Some("schedule.put")
        );
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {"worktree": {"kind": "dedicated"}}})
            ),
            Some("schedule.put")
        );
    }

    #[test]
    fn a_restart_after_the_stop_needs_the_backend_that_restarts() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "agent_runtime.hibernate",
                &serde_json::json!({"agentId": "a", "wakeAfterStop": true})
            ),
            Some("agent_runtime.hibernate.wake_after_stop.v1")
        );
        assert_eq!(
            operation_body_capability(
                "agent_runtime.hibernate",
                &serde_json::json!({"agentId": "a"})
            ),
            Some("agent_runtime.hibernate")
        );
        assert_eq!(
            operation_body_capability(
                "agent_runtime.hibernate",
                &serde_json::json!({
                    "agentId": "a", "wakeAfterStop": true, "scheduledWorkHolds": true
                })
            ),
            Some("agent_runtime.hibernate.wake_after_stop.scheduled_holds.v1")
        );
        assert_eq!(
            operation_body_capability(
                "agent_runtime.hibernate",
                &serde_json::json!({
                    "agentId": "a", "wakeAfterStop": true, "stopBackgroundWork": true
                })
            ),
            Some("agent_runtime.hibernate.wake_after_stop.stop_background.v1")
        );
        // Also with `null`, the choice to start a new conversation.
        for id in [serde_json::json!("conversation-1"), serde_json::Value::Null] {
            assert_eq!(
                operation_body_capability(
                    "agent_runtime.hibernate",
                    &serde_json::json!({
                        "agentId": "a", "wakeAfterStop": true, "endedConversation": {"id": id}
                    })
                ),
                Some("agent_runtime.hibernate.wake_after_stop.ended_conversation.v1")
            );
        }
    }

    #[test]
    fn a_list_that_asks_for_sessions_first_needs_the_bounded_catalog() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "sessions.list",
                &serde_json::json!({
                    "schemaVersion": 1, "maxItems": 128,
                    "prioritized": [{"sessionId": "s", "workspaceId": "w"}]
                })
            ),
            Some("sessions.list.bounded_catalog_v1")
        );
        assert_eq!(
            operation_body_capability(
                "sessions.list",
                &serde_json::json!({"schemaVersion": 1, "maxItems": 128})
            ),
            Some("sessions.list")
        );
    }

    #[test]
    fn continuing_after_a_reset_requires_its_capability_but_omission_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"enabled": false, "continueAfterReset": true})
            ),
            Some("account_recovery.continue_after_reset.v1")
        );
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"enabled": true})
            ),
            Some("account_recovery.v1")
        );
        // Groups need the backend that keeps to the organization boundary.
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"continueAfterReset": true, "groups": []})
            ),
            Some("account_recovery.boundary.v1")
        );
        // Going on with another provider is newer than both.
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"continueAfterReset": true, "groups": [], "goOnWith": []})
            ),
            Some("account_recovery.go_on_with.v1")
        );
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"groups": [], "goOnWith": [], "terminalsGoOnWith": []})
            ),
            Some("account_recovery.terminals_go_on_with.v1")
        );
        // Claude in either list asks for the backend that goes back there.
        for (list, to_claude) in [
            ("goOnWith", "account_recovery.go_on_with.to_claude.v1"),
            (
                "terminalsGoOnWith",
                "account_recovery.terminals_go_on_with.to_claude.v1",
            ),
        ] {
            let naming = |provider: &str| {
                let mut body = serde_json::json!({"goOnWith": [], "terminalsGoOnWith": []});
                body[list] = serde_json::json!([{"profile": {"providerId": provider}}]);
                operation_body_capability("provider_recovery.put", &body)
            };
            assert_eq!(naming("claude"), Some(to_claude));
            assert_eq!(
                naming("codex"),
                Some("account_recovery.terminals_go_on_with.v1")
            );
        }
        // Only that backend knows a start by the terminal it replaces.
        for (body, capability) in [
            (
                serde_json::json!({ "session": {} }),
                "account_recovery.terminals_go_on_with.to_claude.v1",
            ),
            (
                serde_json::json!({ "conversationId": "one" }),
                "agent_runtime.projection.inspect",
            ),
        ] {
            assert_eq!(
                operation_body_capability("agent_runtime.conversation_account.inspect", &body),
                Some(capability)
            );
        }
        // Keeping one agent on its account is part of the same boundary.
        for operation in ["agent_recovery.pin.get", "agent_recovery.pin.put"] {
            assert_eq!(
                operation_body_capability(operation, &serde_json::json!({})),
                Some("account_recovery.boundary.v1"),
                "{operation}"
            );
        }
    }

    #[test]
    fn a_suggested_account_requires_its_capability_but_a_plain_read_stays_compatible() {
        use super::operation_body_capability;
        for (body, capability) in [
            (serde_json::json!({"agentId": "a"}), "account_recovery.v1"),
            (
                serde_json::json!({"agentId": "a", "suggest": true}),
                "account_recovery.suggestion.v1",
            ),
        ] {
            assert_eq!(
                operation_body_capability("agent_recovery.read", &body),
                Some(capability)
            );
        }
    }

    #[test]
    fn asking_where_a_wait_ends_requires_its_capability_but_a_plain_list_stays_compatible() {
        use super::operation_body_capability;
        for (body, capability) in [
            (
                serde_json::json!({"schemaVersion": 1}),
                "account_recovery.waits.v1",
            ),
            (
                serde_json::json!({"schemaVersion": 1, "resumeOn": true}),
                "account_recovery.waits.resume_on.v1",
            ),
        ] {
            assert_eq!(
                operation_body_capability("agent_recovery.waits", &body),
                Some(capability)
            );
        }
    }

    #[test]
    fn observing_logins_requires_its_capability_but_a_plain_read_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "provider_recovery.get",
                &serde_json::json!({"providerId": "claude", "observeLogins": true})
            ),
            Some("account_recovery.login_observation.v1")
        );
        assert_eq!(
            operation_body_capability(
                "provider_recovery.get",
                &serde_json::json!({"providerId": "claude"})
            ),
            Some("account_recovery.v1")
        );
    }

    #[test]
    fn reading_a_gap_requires_its_capability_but_older_history_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "agent_conversation.read_provider_history",
                &serde_json::json!({"before": 9000, "after": 4000})
            ),
            Some("agent_conversation.read_provider_history.after.v1")
        );
        assert_eq!(
            operation_body_capability(
                "agent_conversation.read_provider_history",
                &serde_json::json!({"before": 9000})
            ),
            Some("agent_conversation.read_provider_history")
        );
    }

    #[test]
    fn a_recorded_schedule_interface_requires_its_capability() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {"interactionPreference": "native_cli"}})
            ),
            Some("schedule.interaction_preference_v1")
        );
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {
                    "interactionPreference": "native_cli",
                    "worktree": {"kind": "project_root"}
                }})
            ),
            Some("schedule.interaction_preference_v1")
        );
    }

    #[test]
    fn a_stop_with_a_caller_requires_its_capability_while_a_plain_stop_stays_compatible() {
        use super::operation_body_capability;
        for operation in [
            "agent_runtime.stop",
            "agent_runtime.remove",
            "dispatch.stop.apply",
        ] {
            assert_eq!(
                operation_body_capability(
                    operation,
                    &serde_json::json!({"schemaVersion": 1, "caller": {"agentId": "agent-lead"}})
                ),
                Some("agent_runtime.stop.caller.v1")
            );
            assert_eq!(
                operation_body_capability(
                    operation,
                    &serde_json::json!({
                        "schemaVersion": 1,
                        "callerClient": {"clientId": "client-1", "agentId": "agent-lead"}
                    })
                ),
                Some("agent_runtime.stop.caller.v1")
            );
            assert_eq!(
                operation_body_capability(operation, &serde_json::json!({"schemaVersion": 1})),
                Some(operation)
            );
        }
    }

    #[test]
    fn browser_resources_negotiate_the_existing_domain_capability() {
        assert_eq!(
            operation_capability("browser.resource"),
            Some("browser.resource.v1")
        );
        assert_eq!(operation_capability("browser.force"), None);
    }

    #[test]
    fn schedule_operations_negotiate_exact_capabilities() {
        for operation in [
            "schedule.list",
            "schedule.put",
            "schedule.run_once",
            "schedule.occurrences",
            "schedule.inspect",
        ] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(operation_capability("schedule.force"), None);
    }

    #[test]
    fn agent_start_queue_operations_negotiate_queue_capability_without_gating_older_hosts() {
        for operation in [
            "agent_spawn.queue.enqueue",
            "agent_spawn.queue.list",
            "agent_spawn.queue.get",
            "agent_spawn.queue.start_now",
            "agent_spawn.queue.reorder",
            "agent_spawn.queue.remove",
            "agent_spawn.queue.limit.get",
            "agent_spawn.queue.limit.set",
        ] {
            assert_eq!(
                operation_capability(operation),
                Some("agent_spawn.queue.v1"),
                "{operation}"
            );
            assert_eq!(
                super::window_may_send(operation, Some("server"), true, false),
                Ok(()),
                "{operation}"
            );
        }
        assert!(
            !super::requestable_capabilities().any(|cap| cap == "agent_spawn.queue.v1"),
            "older SSH backends remain usable without agent_spawn.queue.v1"
        );
    }

    #[test]
    fn project_accounts_operations_and_manual_move_override_negotiate_capabilities() {
        assert_eq!(
            operation_capability("project_accounts.get"),
            Some("project_accounts.v1")
        );
        assert_eq!(
            operation_capability("project_accounts.list"),
            Some("project_accounts.v1")
        );
        assert_eq!(
            operation_capability("project_accounts.set"),
            Some("project_accounts.signed.v1")
        );
        assert_eq!(
            operation_capability("project_accounts.clear"),
            Some("project_accounts.signed.v1")
        );
        // Reads are screen-callable; signed writes stay app-only.
        assert_eq!(
            super::window_may_send("project_accounts.get", Some("server"), true, false),
            Ok(())
        );
        assert_eq!(
            super::window_may_send("project_accounts.list", Some("server"), true, false),
            Ok(())
        );
        assert!(
            super::window_may_send("project_accounts.set", Some("server"), true, false).is_err()
        );
        assert!(
            super::window_may_send("project_accounts.clear", Some("server"), true, false).is_err()
        );
        assert_eq!(
            operation_capability("account_keeps.list"),
            Some("account_keeps.v1")
        );
        assert_eq!(
            operation_capability("account_keeps.set"),
            Some("account_keeps.signed.v1")
        );
        assert!(super::window_may_send("account_keeps.set", Some("server"), true, false).is_err());
        // suggest_provider only requires project_accounts.v1 when projectId is sent.
        assert_eq!(
            super::operation_body_capability(
                "agent_spawn.suggest_provider",
                &serde_json::json!({"schemaVersion": 1, "projectId": "proj-a"})
            ),
            Some("project_accounts.v1")
        );
        assert_eq!(
            super::operation_body_capability(
                "agent_spawn.suggest_provider",
                &serde_json::json!({"schemaVersion": 1})
            ),
            Some("agent_spawn.suggest_provider.v1")
        );
        // Manual move override requires project_accounts.manual_move.v1 only when present.
        for operation in [
            "agent_runtime.transition",
            "agent_runtime.project_move.preview.v1",
            "agent_runtime.project_move.apply.v1",
        ] {
            assert_eq!(
                super::operation_body_capability(
                    operation,
                    &serde_json::json!({
                        "schemaVersion": 1,
                        "projectAccountsOverride": {"kind": "local_permit", "token": "tok"}
                    })
                ),
                Some("project_accounts.manual_move.v1"),
                "{operation}"
            );
            assert_eq!(
                super::operation_body_capability(
                    operation,
                    &serde_json::json!({"schemaVersion": 1})
                ),
                Some(operation),
                "{operation}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn account_usage_by_agent_negotiates_v1_compare_and_models_independently() {
        use super::super::{
            required_capabilities, serialize_request, ProfileEndpoint, SupportedOperation,
        };
        use dure_backend_client::test_support::ssh_selected;
        use serde_json::{json, Value};

        for capability in [
            super::ACCOUNT_USAGE_BY_AGENT,
            super::ACCOUNT_USAGE_BY_AGENT_COMPARE,
            super::ACCOUNT_USAGE_BY_AGENT_MODELS,
        ] {
            assert!(
                !super::requestable_capabilities().any(|name| name == capability),
                "older hosts should not require {capability}"
            );
        }
        assert_eq!(
            super::window_may_send(
                super::ACCOUNT_USAGE_BY_AGENT_OPERATION,
                Some("server"),
                true,
                false
            ),
            Ok(())
        );
        let compare_body = json!({"schemaVersion": 1, "hours": 24, "compare": true});
        let plain_body = json!({"schemaVersion": 1, "hours": 24});
        let account_body =
            json!({"schemaVersion": 1, "hours": 24, "accountId": "work", "compare": true});

        // Host predating v1 fails immediately on v1 even when compare is requested.
        let mut selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let compare_op =
            SupportedOperation::parse(super::ACCOUNT_USAGE_BY_AGENT_OPERATION, &compare_body)
                .unwrap();
        let err = compare_op.required(&selected, &compare_body).unwrap_err();
        assert_eq!(err.code, "backend_transport_capability_missing");
        assert_eq!(
            err.details,
            Some(json!({"capability": super::ACCOUNT_USAGE_BY_AGENT}))
        );

        // Host with v1 only refuses compare.v1 and accepts plain body with base capabilities only.
        selected
            .profile
            .expected
            .capabilities
            .push(super::ACCOUNT_USAGE_BY_AGENT.into());
        let base = required_capabilities(&selected, super::ACCOUNT_USAGE_BY_AGENT).unwrap();
        let err = compare_op.required(&selected, &compare_body).unwrap_err();
        assert_eq!(err.code, "backend_transport_capability_missing");
        assert_eq!(
            err.details,
            Some(json!({"capability": super::ACCOUNT_USAGE_BY_AGENT_COMPARE}))
        );
        let plain_op =
            SupportedOperation::parse(super::ACCOUNT_USAGE_BY_AGENT_OPERATION, &plain_body)
                .unwrap();
        assert_eq!(plain_op.required(&selected, &plain_body).unwrap(), base);

        // Host with v1 + compare.v1 (without models.v1) sends base + compare.v1 on both bodies.
        selected
            .profile
            .expected
            .capabilities
            .push(super::ACCOUNT_USAGE_BY_AGENT_COMPARE.into());
        let mut with_compare = base.clone();
        with_compare.push(super::ACCOUNT_USAGE_BY_AGENT_COMPARE);
        assert_eq!(
            compare_op.required(&selected, &compare_body).unwrap(),
            with_compare
        );
        assert_eq!(
            plain_op.required(&selected, &plain_body).unwrap(),
            with_compare
        );

        // Host with v1 + compare.v1 + models.v1 appends models.v1 when unfiltered, omits for accountId.
        selected
            .profile
            .expected
            .capabilities
            .push(super::ACCOUNT_USAGE_BY_AGENT_MODELS.into());
        let mut with_models = with_compare.clone();
        with_models.push(super::ACCOUNT_USAGE_BY_AGENT_MODELS);
        let full = compare_op.required(&selected, &compare_body).unwrap();
        assert_eq!(full, with_models);
        let wire = serialize_request(
            &selected,
            "usage-1",
            compare_op.name,
            &compare_body,
            &full,
            None,
        )
        .unwrap();
        let request: Value = serde_json::from_slice(&wire).unwrap();
        assert_eq!(
            request["expected"]["requiredCapabilities"],
            json!(with_models)
        );
        let account_op =
            SupportedOperation::parse(super::ACCOUNT_USAGE_BY_AGENT_OPERATION, &account_body)
                .unwrap();
        assert_eq!(
            account_op.required(&selected, &account_body).unwrap(),
            with_compare
        );
    }
}
