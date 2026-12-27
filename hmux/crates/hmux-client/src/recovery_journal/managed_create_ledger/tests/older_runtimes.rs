//! Shipped Hmux runtimes on the same computer meet what this build records for
//! a session created without a conversation (#2958): the create record's
//! `observedConversationIdentity`, and the observed writer claim in its own
//! file beside the writer shard that every runtime reads. Each older runtime
//! runs its own create broker and Host; this build's ledger records the
//! observation as its Host would.
//!
//! - An older runtime decodes a create shard holding such a record and
//!   rewrites it without the field, and the session keeps its claim.
//! - An older runtime resumes conversations in a writer shard whose observed
//!   file is present, the observed conversation itself included: it never
//!   opens that file, and this build follows the writer it admits.
//! - An older Host whose provider continues into an observed conversation
//!   keeps running and answering `/clear`. Releases from 0.2.99 on claim the
//!   continuation in the writer shard, and this build follows that claim.
//!
//! It needs shipped builds for this platform, so it is ignored by default.
//! For Linux x86_64, take
//! `usr/lib/Dure/resources/hmux-remote/x86_64-unknown-linux-musl/bin/hmux-runtime`
//! from a release's `Dure_<version>_amd64.deb` (v0.2.63 is the oldest release
//! with a Linux build). Either list those files in `HMUX_OLDER_RUNTIMES`,
//! separated by `:`, or put each at
//! `artifacts/qa/older-hmux/<version>/hmux-runtime`, then run
//! `cargo test -p hmux-client --lib -- older_runtimes --ignored`.
//!
//! It drives runtimes on this computer, so a build without `local-runtime`,
//! as the phone's is, leaves it out.
#![cfg(all(unix, feature = "local-runtime"))]

use super::*;
use crate::state_wait::STATE_WAIT;
use crate::{
    AgentRuntimeActivity, AgentStateReport, AgentStateReportCausality, AgentStateReportOutcome,
    DISCOVERY_ROOT_ENV, LocalSessionCatalog, ManagedAgentStateReporter, ManagedAttachRequest,
    PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY, ProviderConversationIdentity, ReportWait,
    SessionDescriptor, SessionLifecycle, SessionSelector,
};
use hmux_runtime_contract::{
    MANAGED_CREATE_BROKER_SUBCOMMAND, ManagedCreateRequest, PermissionMode, read_json_frame,
    write_json_frame,
};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const OLDER_RUNTIMES_ENV: &str = "HMUX_OLDER_RUNTIMES";
const PROVIDER: &str = "codex";
const WORKSPACE: &str = "older-runtime-workspace";

/// The shipped runtimes to check, in path order.
fn older_runtimes() -> Vec<PathBuf> {
    let mut runtimes: Vec<PathBuf> = match std::env::var_os(OLDER_RUNTIMES_ENV) {
        Some(listed) => std::env::split_paths(&listed).collect(),
        None => {
            let shelf =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../artifacts/qa/older-hmux");
            fs::read_dir(&shelf)
                .map(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .map(|entry| entry.path().join("hmux-runtime"))
                        .filter(|runtime| runtime.is_file())
                        .collect()
                })
                .unwrap_or_default()
        }
    };
    runtimes.sort();
    assert!(
        !runtimes.is_empty(),
        "set {OLDER_RUNTIMES_ENV} or put shipped runtimes under artifacts/qa/older-hmux/<version>/hmux-runtime"
    );
    runtimes
}

struct Computer {
    root: tempfile::TempDir,
    cwd: PathBuf,
    older: PathBuf,
}

impl Computer {
    fn new(older: &Path) -> Self {
        Self {
            root: secure_root(),
            cwd: std::env::current_dir().unwrap().canonicalize().unwrap(),
            older: older.to_path_buf(),
        }
    }

    fn discovery_root(&self) -> &Path {
        self.root.path()
    }

    fn hold(&self, session: &str) -> PathBuf {
        self.root.path().join(format!("{session}.hold"))
    }

    /// A create whose provider runs until its hold file is removed.
    fn request(&self, session: &str, conversation: Option<&str>) -> ManagedCreateRequest {
        let hold = self.hold(session);
        fs::write(&hold, b"1").unwrap();
        let request = ManagedCreateRequest::new(
            format!("{session}-create"),
            session,
            WORKSPACE,
            PROVIDER,
            PermissionMode::BypassApprovals,
            &self.cwd,
            vec![
                "/bin/sh".into(),
                "-c".into(),
                "while [ -e \"$1\" ]; do sleep 0.05; done".into(),
                "--".into(),
                hold.to_string_lossy().into_owned(),
            ],
            24,
            80,
        )
        .unwrap();
        match conversation {
            Some(conversation) => request
                .with_conversation_identity(seed(conversation))
                .unwrap(),
            None => request,
        }
    }

    /// The older runtime's own create broker answers `request`.
    fn create(&self, request: &ManagedCreateRequest) -> serde_json::Value {
        let mut child = Command::new(&self.older)
            .arg("--no-autostart")
            .arg(MANAGED_CREATE_BROKER_SUBCOMMAND)
            .current_dir(&self.cwd)
            .env(DISCOVERY_ROOT_ENV, self.discovery_root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        write_json_frame(child.stdin.as_mut().unwrap(), request).unwrap();
        drop(child.stdin.take());
        let response: serde_json::Value = read_json_frame(child.stdout.as_mut().unwrap()).unwrap();
        child.wait().unwrap();
        response
    }

    fn created(&self, session: &str, conversation: Option<&str>) -> SessionDescriptor {
        let response = self.create(&self.request(session, conversation));
        assert_eq!(
            response["state"],
            "completed",
            "{} creates {session}: {response}",
            self.older.display()
        );
        self.session(session)
    }

    fn session(&self, session: &str) -> SessionDescriptor {
        LocalSessionCatalog::new(self.discovery_root())
            .find(&SessionSelector::new(session, Some(WORKSPACE.into())))
            .unwrap()
    }

    /// What this build's Host records when it accepts the first conversation
    /// its provider names.
    fn observe_first(&self, session: &str, conversation: &str) -> ConversationContinuationClaim {
        claim_first_observed_conversation(
            self.discovery_root(),
            WORKSPACE,
            session,
            &seed(conversation),
        )
        .unwrap()
    }

    /// A continuation the older Host verifies, sent through its own attach
    /// broker. `None` when the Host answered with a receipt this build's
    /// client can't match to the fence, as an older Host's receipt shape is:
    /// the Host took the report all the same, and the claim it writes shows
    /// whether it accepted the continuation.
    fn report_continuation(
        &self,
        source: &SessionDescriptor,
        conversation: &str,
        previous: &str,
        sequence: u64,
    ) -> Option<AgentStateReportOutcome> {
        let fence = source.fence().unwrap();
        let identity = ProviderConversationIdentity {
            provider_id: PROVIDER.into(),
            conversation_id: conversation.into(),
            previous_conversation_id: Some(previous.into()),
            expected_fence: Some(fence.clone()),
        };
        match ManagedAgentStateReporter::new(&self.older, &self.cwd, ReportWait::Patient)
            .with_discovery_root(self.discovery_root())
            .report_agent_state_for_fence(
                ManagedAttachRequest::new(&source.session_id, &source.workspace_id).unwrap(),
                AgentStateReport {
                    identity_only: false,
                    // A Host takes one idle sequenced report before any work
                    // is known; later idle ones are dropped unread, the
                    // conversation with them. A provider that starts another
                    // conversation is working.
                    activity: AgentRuntimeActivity::Working,
                    causality: Some(AgentStateReportCausality {
                        sequence,
                        work_id: None,
                    }),
                    ..AgentStateReport::identity_only(identity)
                },
                fence,
            ) {
            Ok(outcome) => Some(outcome),
            Err(crate::ClientError::InconsistentStream { reason })
                if reason.contains("receipt does not match") =>
            {
                eprintln!(
                    "{}: {previous} -> {conversation} answered with an older receipt",
                    self.older.display()
                );
                None
            }
            Err(error) => panic!(
                "{}: reporting {previous} -> {conversation}: {error}",
                self.older.display()
            ),
        }
    }

    /// The conversation the Host of `session` projects, when it projects one.
    fn projected(&self, session: &str) -> Option<String> {
        let observer = crate::LocalSessionObserver::connect(
            &LocalSessionCatalog::new(self.discovery_root()),
            &SessionSelector::new(session, Some(WORKSPACE.into())),
            crate::ObserverAttachOptions::default(),
        )
        .unwrap_or_else(|error| panic!("{}: observe {session}: {error}", self.older.display()));
        let projected = observer
            .attachment()
            .initial_snapshot
            .provider_conversation_identity
            .as_ref()
            .map(|identity| identity.conversation_id.clone());
        observer.detach().unwrap();
        projected
    }

    fn holder(&self, conversation: &str) -> Option<String> {
        conversation_writer_holder(self.discovery_root(), &seed(conversation), &[])
            .unwrap()
            .map(|holder| holder.session_id().to_string())
    }

    /// Whether the create record of `session` keeps an observation, read as
    /// raw JSON as any reader would.
    fn record_keeps_observation(&self, session: &str) -> bool {
        fs::read_dir(self.discovery_root().join(LEDGER_DIRECTORY))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.starts_with("shard_") && name.ends_with(".json")
            })
            .filter_map(|entry| fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .filter_map(|shard| shard["records"].as_object().cloned())
            .flat_map(|records| records.into_values())
            .any(|record| {
                record["sessionId"] == session
                    && record.get("observedConversationIdentity").is_some()
            })
    }

    /// The session the writer shard every runtime reads names for
    /// `conversation`, read as raw JSON.
    fn ordinary_claim_owner(&self, conversation: &str) -> Option<String> {
        let path = self.discovery_root().join(LEDGER_DIRECTORY).join(format!(
            "{CONVERSATION_WRITER_FILE}_{:02x}.json",
            writer_shard(conversation)
        ));
        let shard: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).unwrap();
        shard["claims"]
            .get(conversation_writer_key(&seed(conversation)))?
            .get("owner")?
            .get("sessionId")?
            .as_str()
            .map(str::to_string)
    }

    /// Whether the observed file of `conversation`'s writer shard claims it,
    /// read as raw JSON.
    fn observed_file_names(&self, conversation: &str) -> bool {
        let path = self.discovery_root().join(LEDGER_DIRECTORY).join(format!(
            "{OBSERVED_CONVERSATION_WRITER_FILE}_{:02x}.json",
            writer_shard(conversation)
        ));
        let shard: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        shard["claims"]
            .get(conversation_writer_key(&seed(conversation)))
            .is_some()
    }

    fn end(&self, session: &str) {
        let _ = fs::remove_file(self.hold(session));
        let catalog = LocalSessionCatalog::new(self.discovery_root());
        let selector = SessionSelector::new(session, Some(WORKSPACE.into()));
        let deadline = Instant::now() + STATE_WAIT;
        while !catalog
            .find(&selector)
            .is_ok_and(|descriptor| descriptor.lifecycle == SessionLifecycle::Exited)
        {
            assert!(Instant::now() < deadline, "{session} did not exit");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        // Every provider here waits on a hold file; ending them all ends their
        // Hosts too.
        for entry in fs::read_dir(self.root.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "hold")
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn seed(conversation: &str) -> ProviderConversationIdentitySeed {
    ProviderConversationIdentitySeed::new(PROVIDER, conversation).unwrap()
}

fn writer_shard(conversation: &str) -> usize {
    shard_index(&conversation_writer_key(&seed(conversation))).unwrap()
}

#[test]
#[ignore = "needs shipped runtimes: see the module documentation"]
fn every_shipped_runtime_decodes_and_rewrites_a_record_with_an_observed_conversation() {
    for older in older_runtimes() {
        let computer = Computer::new(&older);
        computer.created("observed-source", None);
        assert_eq!(
            computer.observe_first("observed-source", "conversation-observed"),
            ConversationContinuationClaim::Claimed
        );
        assert!(computer.record_keeps_observation("observed-source"));

        // The older runtime admits another session in the same create shard:
        // it decodes the shard, then writes it back without the field.
        let source = ManagedCreateReconcileRequest::new(
            "observed-source-create",
            "observed-source",
            WORKSPACE,
        )
        .unwrap();
        let neighbour = (0_u32..)
            .map(|n| format!("older-neighbour-{n}"))
            .find(|session| successor_session_shares_create_shard(&source, session).unwrap())
            .unwrap();
        computer.created(&neighbour, None);
        assert!(
            !computer.record_keeps_observation("observed-source"),
            "{} rewrote the shard without the field",
            older.display()
        );

        // The session still holds its conversation while it runs.
        assert_eq!(
            computer.holder("conversation-observed").as_deref(),
            Some("observed-source"),
            "{}",
            older.display()
        );
        assert_eq!(
            computer.observe_first("observed-source", "conversation-observed"),
            ConversationContinuationClaim::Held
        );
        computer.end(&neighbour);
        computer.end("observed-source");
        assert_eq!(computer.holder("conversation-observed"), None);
    }
}

#[test]
#[ignore = "needs shipped runtimes: see the module documentation"]
fn every_shipped_runtime_resumes_conversations_beside_an_observed_claim() {
    for older in older_runtimes() {
        let computer = Computer::new(&older);
        let older_writer = computer.created("older-writer", Some("conversation-older-own"));
        // This build observed a conversation in each of two fresh sessions.
        for (session, conversation) in [
            ("observer", "conversation-observed"),
            ("continued-observer", "conversation-observed-continued"),
        ] {
            computer.created(session, None);
            assert_eq!(
                computer.observe_first(session, conversation),
                ConversationContinuationClaim::Claimed
            );
            assert!(computer.observed_file_names(conversation));
        }

        // The older build resumes another conversation of that writer shard.
        let neighbour = (0_u32..)
            .map(|n| format!("conversation-neighbour-{n}"))
            .find(|conversation| {
                writer_shard(conversation) == writer_shard("conversation-observed")
            })
            .unwrap();
        computer.created("older-resume", Some(&neighbour));
        assert_eq!(
            computer.holder(&neighbour).as_deref(),
            Some("older-resume"),
            "{}",
            older.display()
        );
        assert_eq!(
            computer.holder("conversation-observed").as_deref(),
            Some("observer"),
            "{}",
            older.display()
        );

        // It resumes the observed conversation too, where it can't see the
        // observed claim; this build follows the writer it admitted.
        computer.created("older-second-writer", Some("conversation-observed"));
        assert_eq!(
            computer.holder("conversation-observed").as_deref(),
            Some("older-second-writer"),
            "{}",
            older.display()
        );
        assert_eq!(
            computer.observe_first("observer", "conversation-observed"),
            ConversationContinuationClaim::HeldByAnother {
                workspace_id: WORKSPACE.into(),
                session_id: "older-second-writer".into(),
            },
            "{}",
            older.display()
        );

        if older_writer
            .capabilities
            .iter()
            .any(|capability| capability == PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY)
        {
            // Its provider continues into the other observed conversation.
            let outcome = computer.report_continuation(
                &older_writer,
                "conversation-observed-continued",
                "conversation-older-own",
                1,
            );
            assert!(
                outcome.is_none_or(|outcome| outcome == AgentStateReportOutcome::Applied),
                "{}: {outcome:?}",
                older.display()
            );
            let projected = computer.projected("older-writer");
            eprintln!(
                "{}: projects {projected:?} after the continuation",
                older.display()
            );
            assert!(
                projected.is_none_or(|projected| projected == "conversation-observed-continued"),
                "{}",
                older.display()
            );
            // Releases from 0.2.99 on claim a continuation in the writer
            // shard; this build then follows that claim. An older one claims
            // nothing, and the observed claim still names its session.
            let continued_claim = computer.ordinary_claim_owner("conversation-observed-continued");
            eprintln!(
                "{}: its continuation claim names {continued_claim:?}",
                older.display()
            );
            assert!(
                continued_claim
                    .as_deref()
                    .is_none_or(|owner| owner == "older-writer"),
                "{}",
                older.display()
            );
            assert_eq!(
                computer.holder("conversation-observed-continued"),
                continued_claim.or_else(|| Some("continued-observer".into())),
                "{}",
                older.display()
            );
            // `/clear` still goes through.
            let outcome = computer.report_continuation(
                &older_writer,
                "conversation-older-cleared",
                "conversation-observed-continued",
                2,
            );
            assert!(
                outcome.is_none_or(|outcome| outcome == AgentStateReportOutcome::Applied),
                "{}: {outcome:?}",
                older.display()
            );
            assert_eq!(
                computer.holder("conversation-older-cleared"),
                computer.ordinary_claim_owner("conversation-older-cleared"),
                "{}",
                older.display()
            );
            let projected = computer.projected("older-writer");
            eprintln!("{}: projects {projected:?} after /clear", older.display());
            assert!(
                projected.is_none_or(|projected| projected == "conversation-older-cleared"),
                "{}",
                older.display()
            );
        } else {
            eprintln!(
                "{}: its Host takes no continuation, so a report writes no claim",
                older.display()
            );
        }
        for session in [
            "older-writer",
            "older-resume",
            "older-second-writer",
            "observer",
            "continued-observer",
        ] {
            assert_eq!(
                computer.session(session).lifecycle,
                SessionLifecycle::Ready,
                "{}: {session}",
                older.display()
            );
            computer.end(session);
        }
    }
}
