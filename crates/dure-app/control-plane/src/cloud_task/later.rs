use super::*;

use crate::{
    SqliteDomainStore,
    agent_conversation_api::{AgentConversationApi, AgentConversationApiErrorV1 as Error},
};
use dure_agent_transcripts::handover;
use dure_app::{
    AgentInputOriginV1, AgentInteractionBindingV1 as Binding, AgentSpawnJournalStore as _,
    AgentStartTurnIntentV1 as Intent, AgentTimelineStore as _,
};
use futures_util::future::BoxFuture;
use sha2::{Digest as _, Sha256};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(crate) struct Presses(VecDeque<Press>);
struct Press {
    session: String,
    id: String,
    digest: [u8; 32],
    when: Instant,
    /// The press that sent these words as they are. Its answer can be lost,
    /// so the same press goes again.
    confirmed_by: Option<String>,
    findings: Vec<Finding>,
}

impl Presses {
    /// Keep a consumed refusal until expiry as well. A lost refusal can
    /// still be retried after another press sent the same path.
    fn decide(
        &mut self,
        session: &str,
        id: &str,
        digest: [u8; 32],
        now: Instant,
        found: &[Finding],
    ) -> Vec<Finding> {
        self.0
            .retain(|p| now.duration_since(p.when) < Duration::from_secs(600));
        if let Some(previous) = self
            .0
            .iter()
            .find(|p| p.session == session && p.id == id && p.digest == digest)
        {
            return previous.findings.clone();
        }
        if found.is_empty() {
            return Vec::new();
        }
        let mut same: Vec<_> = self
            .0
            .iter_mut()
            .filter(|p| p.session == session && p.digest == digest)
            .collect();
        if same.iter().any(|p| p.confirmed_by.as_deref() == Some(id)) {
            return Vec::new();
        }
        if let Some(p) = same.iter_mut().find(|p| p.confirmed_by.is_none()) {
            p.confirmed_by = Some(id.into());
            p.when = now;
            return Vec::new();
        }
        if self.0.len() >= 256 {
            self.0.pop_front();
        }
        self.0.push_back(Press {
            session: session.into(),
            id: id.into(),
            digest,
            when: now,
            confirmed_by: None,
            findings: found.to_vec(),
        });
        found.to_vec()
    }

    #[cfg(test)]
    fn confirm(&mut self, session: &str, id: &str, digest: [u8; 32], now: Instant) -> bool {
        self.decide(
            session,
            id,
            digest,
            now,
            &[Finding {
                kind: Kind::Email,
                line: 1,
            }],
        )
        .is_empty()
    }
}

/// What a later message is checked against: what this computer knows, and the
/// rules of the agent's project.
#[derive(Default)]
struct Rules {
    facts: Facts,
    profile: Option<ProjectRedactionProfileV1>,
    /// No automatic text goes out past rules that can't be read.
    unreadable: bool,
}

async fn project_rules(
    store: &SqliteDomainStore,
    home: &Path,
    agent: &dure_app::AgentIdV1,
) -> Result<Option<ProjectRedactionProfileV1>, BackendDispatchError> {
    let receipt = store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(|_| {
            BackendDispatchError::retry_same(
                dure_app::PROJECT_REDACTION_UNREADABLE_CODE_V1,
                "Could not check this message against its project's redaction rules. Try again.",
            )
        })?;
    receipt.map_or(Ok(None), |receipt| {
        crate::project_redaction::read_profile(home, &receipt.plan.request.project_id)
    })
}

const UNREADABLE: &str = "[left out: this project's redaction rules can't be read]";

fn clean(text: &str, rules: &Rules, known: &HashSet<Search<'_>>) -> (String, i64) {
    if rules.unreadable && !text.trim().is_empty() {
        return (UNREADABLE.into(), 1);
    }
    let facts = &rules.facts;
    let profile = rules.profile.as_ref();
    let mut spans: Vec<(usize, usize, Cow<'static, str>)> = profile
        .map(|profile| find_all_pattern_spans(text, profile))
        .unwrap_or_default()
        .into_iter()
        .map(|span| (span.start, span.end, span.replacement.into()))
        .collect();
    let mut add = |value: &str, len: usize, label: &'static str| {
        let start = value.as_ptr() as usize - text.as_ptr() as usize;
        spans.push((start, start + len, label.into()));
    };
    for value in dure_team::redact::known_keys(text) {
        add(value, value.len(), "[key]");
    }
    for (finding, value) in candidates(text, facts, profile) {
        let Some(value) = value.filter(|v| !is_known(text, finding.kind, v, known)) else {
            continue;
        };
        let label = match finding.kind {
            Kind::HomePath => {
                let prefix = if value.starts_with("/Users/") {
                    7
                } else if value.starts_with("/home/") {
                    6
                } else {
                    9
                };
                // This computer's own home can hold more folders, and its drive can be written in other ways.
                let from = facts
                    .home
                    .as_deref()
                    .and_then(|home| crate::private_details::own_home(value, home))
                    .unwrap_or(prefix);
                let len = value
                    .get(from..)
                    .and_then(|rest| rest.find(['/', '\\']))
                    .map_or(value.len(), |i| from + i);
                add(value, len, "[home folder]");
                continue;
            }
            Kind::Email => "[email address]",
            Kind::Login => "[login]",
            Kind::PrivateHost => "[private host]",
            // Both have no value: they are in the list already.
            Kind::Key | Kind::ProjectRule => continue,
        };
        add(value, value.len(), label);
    }
    spans.sort_by_key(|(start, end, _)| (*start, std::cmp::Reverse(*end)));
    let mut out = String::new();
    let mut at = 0;
    let mut count = 0;
    for (start, end, label) in spans {
        if start >= at {
            out.push_str(&text[at..start]);
            out.push_str(&label);
            count += 1;
        }
        at = at.max(end);
    }
    out.push_str(&text[at..]);
    (out, count)
}

fn refusal_for(provider: &str, found: &[Finding], person: bool) -> BackendDispatchError {
    let mut error = BackendDispatchError::terminal(CODE);
    let mut kinds = Vec::new();
    for f in found {
        if !kinds.contains(&f.kind) {
            kinds.push(f.kind);
        }
    }
    let korean = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|v| !v.is_empty())
        .is_some_and(|v| v.starts_with("ko"));
    error.message = if person {
        let words = kinds
            .iter()
            .map(|k| match (k, korean) {
                (Kind::HomePath, true) => "홈 폴더 경로",
                (Kind::Email, true) => "이메일 주소",
                (Kind::Login, true) => "Dure 로그인",
                (Kind::PrivateHost, true) => "비공개 호스트",
                (Kind::Key, true) => "키 또는 토큰",
                (Kind::ProjectRule, true) => "프로젝트 비공개 규칙 일치 항목",
                (kind, false) => kind.words(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        if korean {
            let particle = if words.ends_with(['인', '큰', '목']) {
                "이"
            } else {
                "가"
            };
            format!(
                "메시지에 {words}{particle} 있어 클라우드로 보내지 않았습니다. 수정하거나 그대로 다시 보내세요."
            )
        } else {
            format!(
                "The message has {words}, so it wasn't sent to the cloud. Change it, or send it again as it is."
            )
        }
    } else {
        format!(
            "{} Change it and send it again. Only a person can send it as it is, in Dure.",
            explain("message", provider, found)
        )
    };
    error.details = Some(json!({"findings":found,"private_kinds":kinds}));
    error
}

struct Guard {
    store: Arc<SqliteDomainStore>,
    providers: Arc<dure_app::AgentProviderRegistry>,
    home: PathBuf,
    state: Weak<ServiceState>,
    presses: Mutex<Presses>,
}

pub(crate) fn install(
    api: &AgentConversationApi<SqliteDomainStore>,
    store: &Arc<SqliteDomainStore>,
    providers: &Arc<dure_app::AgentProviderRegistry>,
    home: PathBuf,
    state: Weak<ServiceState>,
) {
    api.service().install_cloud_messages(Arc::new(Guard {
        store: store.clone(),
        providers: providers.clone(),
        home,
        state,
        presses: Default::default(),
    }));
}

async fn repository(
    store: &SqliteDomainStore,
    state: Option<&ServiceState>,
    binding: &Binding,
) -> Option<std::path::PathBuf> {
    let state = state?;
    let receipt = store
        .agent_spawn_receipt_by_agent_id(&binding.agent_id)
        .await
        .ok()??;
    let catalog = crate::projects_catalog_before_effects(state).await.ok()?;
    let project = crate::agent_start::execution_project(state, &catalog, &receipt).ok()?;
    crate::agent_spawn_apply::validate_project_authority(&receipt, &project).ok()?;
    Some(project.root().to_owned())
}

fn all_searches<'a>(text: &'a str, rules: &Rules) -> HashSet<Search<'a>> {
    candidates(text, &rules.facts, rules.profile.as_ref())
        .into_iter()
        .filter_map(|(finding, value)| Some(searches(text, finding.kind, value?)))
        .flatten()
        .collect()
}

async fn known_by<'a>(
    store: &SqliteDomainStore,
    state: Option<&ServiceState>,
    binding: &Binding,
    text: &'a str,
    rules: &Rules,
) -> HashSet<Search<'a>> {
    let mut known = HashSet::new();
    let values = all_searches(text, rules);
    if values.is_empty() {
        return known;
    }
    let repo = async {
        let sha = store
            .cloud_base(binding.interaction_session_id.as_str())
            .await
            .ok()??;
        if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some((repository(store, state, binding).await?, sha))
    };
    let _ = tokio::time::timeout(LIMIT, async {
        let repo = repo.await;
        for search in values {
            let seen = match search {
                Search::Contents(value) => store
                    .cloud_already_saw(binding, value)
                    .await
                    .unwrap_or(false),
                Search::Path(_) => false,
            };
            if seen
                || if let Some((root, sha)) = &repo {
                    contains(root, sha, search).await
                } else {
                    false
                }
            {
                known.insert(search);
            }
        }
    })
    .await;
    known
}
impl Guard {
    async fn known<'a>(
        &self,
        binding: &Binding,
        text: &'a str,
        rules: &Rules,
    ) -> HashSet<Search<'a>> {
        known_by(
            &self.store,
            self.state.upgrade().as_deref(),
            binding,
            text,
            rules,
        )
        .await
    }
    async fn check(
        &self,
        intent: &Intent,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<(), Error> {
        let Some(binding) = self
            .store
            .agent_interaction(&intent.interaction_session_id)
            .await
            .map_err(|_| Error::StoreFailed)?
        else {
            return Err(Error::NotFound);
        };
        if !self
            .store
            .agent_runs_in_cloud(&binding.agent_id)
            .await
            .map_err(|_| Error::StoreFailed)?
        {
            return Ok(());
        }
        let session = intent.interaction_session_id.as_str();
        let id = intent.client_message_id.as_str();
        let digest: [u8; 32] = Sha256::digest(intent.input.as_bytes()).into();
        let person = origin == Some(AgentInputOriginV1::Person);
        if person
            && self
                .store
                .cloud_input_mark(session, id)
                .await
                .map_err(|_| Error::StoreFailed)?
                .as_deref()
                == Some(&digest)
        {
            return Ok(());
        }
        let rules = Rules {
            facts: Facts::read(&self.store, &self.providers).await,
            profile: project_rules(&self.store, &self.home, &binding.agent_id)
                .await
                .map_err(Error::PrivateMessage)?,
            unreadable: false,
        };
        let known = self.known(&binding, &intent.input, &rules).await;
        let found = findings(&intent.input, &rules.facts, rules.profile.as_ref(), &known);
        accept(
            &self.presses,
            session,
            id,
            digest,
            binding.provider_id.as_str(),
            person,
            found,
        )
        .map_err(Error::PrivateMessage)?;
        self.store
            .mark_cloud_input(session, id, Some(&digest), 0)
            .await
            .map_err(|_| Error::StoreFailed)
    }

    async fn deliver(&self, binding: &Binding, intent: &Intent, unread: &[String]) -> String {
        if matches!(
            self.store.agent_runs_in_cloud(&binding.agent_id).await,
            Ok(false)
        ) {
            return handover::with_message(unread, &intent.input);
        }
        let session = &intent.interaction_session_id;
        let id = intent.client_message_id.as_str();
        let profile = project_rules(&self.store, &self.home, &binding.agent_id).await;
        let rules = Rules {
            facts: Facts::read(&self.store, &self.providers).await,
            unreadable: profile.is_err(),
            profile: profile.unwrap_or_default(),
        };
        let mut batch = self
            .store
            .cloud_batch(session.as_str(), id)
            .await
            .unwrap_or_default();
        if batch.is_empty() {
            batch.push((id.into(), intent.input.clone()));
        }
        let mut rest = intent.input.as_str();
        let mut output = String::new();
        let mut total = 0;
        for (member, text) in batch {
            let Some((prefix, tail)) = rest.split_once(&text) else {
                break;
            };
            let (header, n) = clean(prefix, &rules, &HashSet::new());
            output.push_str(&header);
            total += n;
            let person = if let Ok(key) = dure_app::AgentClientMessageIdV1::new(member.as_str()) {
                self.store
                    .agent_input_is_the_persons(session, &key)
                    .await
                    .unwrap_or(false)
            } else {
                false
            };
            let mut checked = self
                .store
                .cloud_input_mark(session.as_str(), &member)
                .await
                .ok()
                .flatten();
            if checked.is_none()
                && let Some(original) = dure_app::refused_steer_original_id(&member)
            {
                checked = self
                    .store
                    .cloud_input_mark(session.as_str(), original)
                    .await
                    .ok()
                    .flatten();
            }
            // The initial task has its own confirmation and digest in the spawn journal.
            let first = member.starts_with("spawn-message-")
                && self
                    .store
                    .agent_spawn_receipt_by_agent_id(&binding.agent_id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|receipt| {
                        dure_app::structured_prompt_identity(&receipt.plan.operation_id)
                            .is_some_and(|(_, key)| key.as_str() == member)
                            && receipt.plan.request.prompt_digest.as_ref()
                                == Some(&dure_app::AgentSpawnPromptDigestV1::sha256(&text))
                    });
            if first {
                let capture = async {
                    let root =
                        repository(&self.store, self.state.upgrade().as_deref(), binding).await?;
                    base(&root, binding.provider_id.as_str()).await
                };
                if let Ok(Some(sha)) = tokio::time::timeout(LIMIT, capture).await {
                    let _ = self
                        .store
                        .remember_cloud_base(session.as_str(), id, &sha)
                        .await;
                }
            }
            if person
                && member.starts_with(crate::phone_hub::personal_route::WORK_INPUT_PREFIX)
                && let Some((before, words, after)) = dure_app::work_message_parts(&text)
            {
                let (before, a) = clean(before, &rules, &HashSet::new());
                let (after, b) = clean(after, &rules, &HashSet::new());
                total += a + b;
                output.push_str(&before);
                output.push_str(words);
                output.push_str(&after);
            } else if first
                || person
                || checked.as_deref() == Some(&Sha256::digest(text.as_bytes())[..])
            {
                output.push_str(&text);
            } else {
                let known = self.known(binding, &text, &rules).await;
                let (part, n) = clean(&text, &rules, &known);
                output.push_str(&part);
                total += n;
                if n > 0 && member != id {
                    let _ = self
                        .store
                        .mark_cloud_input(session.as_str(), &member, None, n)
                        .await;
                }
            }
            rest = tail;
        }
        let (end, n) = clean(rest, &rules, &HashSet::new());
        output.push_str(&end);
        total += n;
        let mut handovers = Vec::new();
        for part in unread {
            let known = self.known(binding, part, &rules).await;
            let (part, n) = clean(part, &rules, &known);
            total += n;
            handovers.push(part);
        }
        if total > 0 {
            let _ = self
                .store
                .mark_cloud_input(session.as_str(), id, None, total)
                .await;
        }
        handover::with_message(&handovers, &output)
    }
}

impl crate::agent_conversation::CloudMessages for Guard {
    fn accept<'a>(
        &'a self,
        intent: &'a Intent,
        origin: Option<AgentInputOriginV1>,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(self.check(intent, origin))
    }
    fn outbound<'a>(
        &'a self,
        binding: &'a Binding,
        intent: &'a Intent,
        handovers: &'a [String],
    ) -> BoxFuture<'a, String> {
        Box::pin(self.deliver(binding, intent, handovers))
    }
}

pub(crate) async fn post(
    state: &ServiceState,
    agents: &[dure_app::AgentIdV1],
    conversation: &str,
    id: &str,
    text: &str,
    person: bool,
) -> Result<(), BackendDispatchError> {
    let mut rules = Rules {
        facts: Facts::read(&state.store, &state.agent_providers).await,
        ..Rules::default()
    };
    let mut provider = String::new();
    let mut found = Vec::new();
    for agent in agents {
        rules.profile = project_rules(&state.store, &state.home, agent).await?;
        let known = if let Ok(Some(binding)) = state.store.agent_interaction_for_agent(agent).await
        {
            provider = binding.provider_id.as_str().into();
            known_by(&state.store, Some(state), &binding, text, &rules).await
        } else {
            HashSet::new()
        };
        let more: Vec<_> = findings(text, &rules.facts, rules.profile.as_ref(), &known)
            .into_iter()
            .filter(|finding| !found.contains(finding))
            .collect();
        for finding in more {
            keep(&mut found, finding);
        }
    }
    found.sort_by_key(|finding| finding.line);
    accept(
        &state.work_presses,
        conversation,
        id,
        Sha256::digest(text.as_bytes()).into(),
        &provider,
        person,
        found,
    )
}

fn accept(
    presses: &Mutex<Presses>,
    session: &str,
    id: &str,
    digest: [u8; 32],
    provider: &str,
    person: bool,
    found: Vec<Finding>,
) -> Result<(), BackendDispatchError> {
    let found = if person {
        presses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .decide(session, id, digest, Instant::now(), &found)
    } else {
        found
    };
    if found.is_empty() {
        Ok(())
    } else {
        Err(refusal_for(provider, &found, person))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_addresses_cannot_hide_another_kind() {
        let text = "madeupmarker@fictionalmail.dev ".repeat(MAX) + "/home/madeupmarker/file";
        let found = findings(&text, &Facts::default(), None, &HashSet::new());
        assert!(found.iter().any(|f| f.kind == Kind::HomePath));
    }

    #[test]
    fn a_longer_account_name_is_removed_in_full() {
        let rules = Rules {
            facts: Facts {
                home: Some("/home/fake".into()),
                ..Facts::default()
            },
            ..Rules::default()
        };
        assert_eq!(
            clean("/home/fakemarker/app", &rules, &HashSet::new()).0,
            "[home folder]/app"
        );
    }

    #[test]
    fn this_computers_home_is_removed_however_its_drive_is_written() {
        let rules = Rules {
            facts: Facts {
                home: Some("C:\\Users\\Fake Marker".into()),
                ..Facts::default()
            },
            ..Rules::default()
        };
        for home in [
            "C:\\Users\\Fake Marker",
            "/c/Users/Fake Marker",
            "/cygdrive/c/Users/Fake Marker",
            "/mnt/c/Users/Fake Marker",
        ] {
            let (output, count) = clean(&format!("See {home}/app"), &rules, &HashSet::new());
            assert_eq!((output.as_str(), count), ("See [home folder]/app", 1));
            let (output, _) = clean(&format!("See {home}.old/app"), &rules, &HashSet::new());
            assert_eq!(output, "See [home folder]/app");
        }
    }

    #[test]
    fn private_refusals_never_quote_the_match_and_name_each_kind_once() {
        let text = "Continue\nmadeupmarker@fictionalmail.dev madeupmarker@fictionalmail.dev /home/madeupmarker/app";
        let found = findings(text, &Facts::default(), None, &HashSet::new());
        for person in [false, true] {
            let refusal = refusal_for("codex", &found, person);
            assert!(!format!("{refusal:?}").contains("madeupmarker"));
            assert_eq!(refusal.code, CODE);
            assert_eq!(
                refusal.details.unwrap()["private_kinds"],
                json!(["email", "home_path"])
            );
            if person {
                assert!(!refusal.message.contains('2'));
                assert!(
                    refusal.message.matches("email address").count() == 1
                        || refusal.message.matches("이메일 주소").count() == 1
                );
            } else {
                assert!(refusal.message.contains("Line 2 has an email address"));
            }
        }
    }

    #[test]
    fn known_details_exclude_neither_keys_nor_new_paths() {
        let text = "Use /home/madeupmarker/file /home/madeupmarker/other\n-----BEGIN PRIVATE KEY-----\nmarker\n-----END PRIVATE KEY-----";
        let known = HashSet::from(["/home/madeupmarker/file", text].map(Search::Contents));
        let (output, count) = clean(text, &Rules::default(), &known);
        assert_eq!(
            output,
            "Use /home/madeupmarker/file [home folder]/other\n[key]"
        );
        assert_eq!(count, 2);
    }

    #[test]
    fn only_a_new_person_press_within_ten_minutes_can_confirm() {
        let mut presses = Presses::default();
        let now = Instant::now();
        let digest = [7; 32];
        assert!(!presses.confirm("a", "1", digest, now));
        assert!(!presses.confirm("a", "1", digest, now));
        assert!(!presses.confirm("b", "2", digest, now));
        assert!(presses.confirm("a", "2", digest, now));
        assert!(presses.confirm("a", "2", digest, now));
        assert!(!presses.confirm("a", "2", [8; 32], now));
        assert!(!presses.confirm("a", "1", digest, now));
        assert!(!presses.confirm("a", "3", digest, now));
        assert!(!presses.confirm("a", "4", digest, now + Duration::from_secs(600)));
    }
    #[test]
    fn automatic_messages_keep_the_path_suffix_and_remove_the_entire_key() {
        let input = "See /Users/fakemarker/app and fakemarker@fictionalmail.dev\n-----BEGIN PRIVATE KEY-----\nfakemarker\n-----END PRIVATE KEY-----\nDone";
        let clean = clean(input, &Rules::default(), &HashSet::new());
        assert_eq!(
            clean.0,
            "See [home folder]/app and [email address]\n[key]\nDone"
        );
        assert_eq!(clean.1, 3);
        assert_eq!(
            super::clean(&clean.0, &Rules::default(), &HashSet::new()).1,
            0
        );
    }

    fn project(rules: &[(&str, &str)]) -> Rules {
        let mut profile = ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-a").unwrap(), 1);
        for (name, pattern) in rules {
            let pattern = dure_app::ProjectRedactionPatternV1 {
                name: (*name).into(),
                kind: dure_app::ProjectRedactionPatternKindV1::Literal,
                pattern: (*pattern).into(),
                case_sensitive: false,
                replacement: None,
                added_by: None,
            };
            profile.upsert_pattern(pattern, 1).unwrap();
        }
        Rules {
            profile: Some(profile),
            ..Rules::default()
        }
    }

    #[test]
    fn automatic_messages_leave_out_what_the_projects_rules_name() {
        let rules = project(&[("client", "Fictional Client"), ("place", "fakemarker/app")]);
        let input = "For fictional client, see /home/fakemarker/app and /home/fakemarker/other";
        let known = HashSet::from([Search::Contents("Fictional Client")]);
        let (output, count) = clean(input, &rules, &known);
        assert_eq!(
            output,
            "For [redacted:client], see [home folder] and [home folder]/other"
        );
        assert_eq!(count, 3);
        assert_eq!(clean(&output, &rules, &HashSet::new()).1, 0);
    }

    #[test]
    fn automatic_messages_are_left_out_while_the_projects_rules_cant_be_read() {
        let rules = Rules {
            unreadable: true,
            ..Rules::default()
        };
        assert_eq!(
            clean("The child is done.", &rules, &HashSet::new()),
            (UNREADABLE.into(), 1)
        );
        assert_eq!(clean("\n\n", &rules, &HashSet::new()), ("\n\n".into(), 0));
    }
}
