//! Server keys that wait on the person, for this hub's own paired phones
//! (`dure_hub_protocol::ssh_key_ask`, #1787).
//!
//! The desktop app builds the asks from its own files and publishes them
//! here: in the same process when it hosts the hub, over the screen link when
//! its backend does. The hub only keeps them, leaves out what a phone can't
//! show as written, and hands a phone's answer to the app, which checks it
//! against the current ask. Team members never reach any of it: their link
//! answers only team kinds (`team_gate`).

use super::permission::PhonePermission;
use super::shown_text::is_shown_word;
use dure_hub_protocol::catalog::HubCatalog;
use dure_hub_protocol::ssh_key_ask::{
    HubSshKeyAnswerResult, HubSshKeyAsk, MAX_SSH_KEY_ASK_LABEL_CODE_POINTS, MAX_SSH_KEY_ASKS,
    SshKeyAnswer, SshKeyAnswerOutcome,
};
use dure_provider_hooks::native_approval::is_drawn_as_written;
use std::sync::{Arc, Mutex, MutexGuard};

/// The longest advice a phone is given with an answer, in code points.
const MAX_ADVICE_CODE_POINTS: usize = 1024;

/// Who answers a phone's [`SshKeyAnswer`]: the desktop app that keeps the
/// asks and writes an accepted key.
pub trait KeyAnswers: Send + Sync {
    /// `permission` is asked right before a key is written.
    fn answer(&self, answer: &SshKeyAnswer, permission: &PhonePermission) -> HubSshKeyAnswerResult;
}

/// The asks the desktop app published last, as a phone may see them.
#[derive(Default)]
pub struct KeyAskState(Mutex<Vec<HubSshKeyAsk>>);

impl KeyAskState {
    fn held(&self) -> MutexGuard<'_, Vec<HubSshKeyAsk>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Replace the whole: the app publishes every waiting ask each time.
    pub fn set(&self, published: Vec<HubSshKeyAsk>) {
        *self.held() = published
            .into_iter()
            .filter_map(shown)
            .take(MAX_SSH_KEY_ASKS)
            .collect();
    }

    /// The app is gone: no ask may be answered through this hub.
    pub fn clear(&self) {
        self.held().clear();
    }

    #[must_use]
    pub fn get(&self) -> Vec<HubSshKeyAsk> {
        self.held().clone()
    }

    fn serves(&self, answer: &SshKeyAnswer) -> bool {
        self.held().iter().any(|ask| {
            ask.host_id == answer.host_id
                && ask.name == answer.name
                && ask.fingerprint == answer.fingerprint
                && ask.since == answer.since
        })
    }
}

/// The asks a hub serves and who answers them.
#[derive(Clone)]
pub struct KeyAsks {
    state: Arc<KeyAskState>,
    answers: Arc<dyn KeyAnswers>,
}

impl KeyAsks {
    #[must_use]
    pub fn new(state: Arc<KeyAskState>, answers: Arc<dyn KeyAnswers>) -> Self {
        Self { state, answers }
    }

    /// Put the asks in a phone's catalog. The hub takes an answer while it
    /// has an ask to answer.
    pub fn serve(&self, catalog: &mut HubCatalog) {
        catalog.ssh_key_asks = self.state.get();
        catalog.ssh_key_answer = !catalog.ssh_key_asks.is_empty();
    }

    /// A phone's answer. One that names no ask this hub serves now is stale
    /// before it reaches the app, which checks it again. The app's advice
    /// reaches the phone only as a phone can show it.
    #[must_use]
    pub fn answer(
        &self,
        answer: &SshKeyAnswer,
        permission: &PhonePermission,
    ) -> HubSshKeyAnswerResult {
        if !self.state.serves(answer) {
            return HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Stale);
        }
        let mut result = self.answers.answer(answer, permission);
        result.advice = result.advice.filter(|advice| {
            advice.chars().count() <= MAX_ADVICE_CODE_POINTS && is_drawn_as_written(advice)
        });
        result
    }
}

/// The ask as a phone may show it, or None when one of the facts that name
/// it can't be shown as written. A Host label or an Agent name that can't is
/// left out, and the card shows the facts without it: no control character,
/// no character that reorders text or draws nothing, as for an approval's
/// text (`is_drawn_as_written`).
fn shown(ask: HubSshKeyAsk) -> Option<HubSshKeyAsk> {
    let named = [
        &ask.host_id,
        &ask.name,
        &ask.key_type,
        &ask.fingerprint,
        &ask.since,
    ]
    .into_iter()
    .all(|text| is_shown_word(text));
    if !named || !ask.fingerprint.starts_with("SHA256:") {
        return None;
    }
    let label = |text: Option<String>| {
        text.filter(|text| {
            text.chars().count() <= MAX_SSH_KEY_ASK_LABEL_CODE_POINTS
                && !text.contains('\n')
                && is_drawn_as_written(text)
        })
    };
    Some(HubSshKeyAsk {
        host_label: label(ask.host_label),
        asked_by: label(ask.asked_by),
        ..ask
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::catalog::HUB_CATALOG_VERSION;
    use serde_json::Value;

    fn vector() -> Value {
        serde_json::from_str(include_str!(
            "../../../dure-hub-protocol/testdata/ssh-key-ask-v1.json"
        ))
        .unwrap()
    }

    fn empty_catalog() -> HubCatalog {
        HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            layout: None,
            chat_sessions: Vec::new(),
            push_registration: None,
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        }
    }

    struct Answered(Mutex<Vec<SshKeyAnswer>>);

    impl KeyAnswers for Answered {
        fn answer(&self, answer: &SshKeyAnswer, _: &PhonePermission) -> HubSshKeyAnswerResult {
            self.0.lock().unwrap().push(answer.clone());
            HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Accepted)
        }
    }

    /// What the app publishes is served as the shared vector says: a label
    /// or a name with a character that reorders text or draws nothing is
    /// left out, and an ask whose name has one is not served.
    #[test]
    fn the_catalog_serves_what_a_phone_can_show_as_written() {
        let vector = vector();
        let published: Vec<HubSshKeyAsk> =
            serde_json::from_value(vector["published"].clone()).unwrap();
        let state = Arc::new(KeyAskState::default());
        state.set(published);
        let asks = KeyAsks::new(state, Arc::new(Answered(Mutex::default())));
        let mut catalog = empty_catalog();
        asks.serve(&mut catalog);
        assert_eq!(serde_json::to_value(&catalog).unwrap(), vector["catalog"]);
    }

    /// Each fact that names an ask is shown as written or not at all.
    #[test]
    fn an_ask_named_by_a_fact_a_phone_cant_show_is_not_served() {
        let base: HubSshKeyAsk = serde_json::from_value(vector()["published"][0].clone()).unwrap();
        let broken = [
            HubSshKeyAsk {
                name: "db\u{202e}".into(),
                ..base.clone()
            },
            HubSshKeyAsk {
                name: "db example".into(),
                ..base.clone()
            },
            HubSshKeyAsk {
                host_id: "host\u{200b}1".into(),
                ..base.clone()
            },
            HubSshKeyAsk {
                key_type: "ssh-ed25519\n".into(),
                ..base.clone()
            },
            HubSshKeyAsk {
                fingerprint: "MD5:aa".into(),
                ..base.clone()
            },
            HubSshKeyAsk {
                since: String::new(),
                ..base.clone()
            },
        ];
        for ask in broken {
            assert_eq!(shown(ask.clone()), None, "{ask:?}");
        }
        let long = "a".repeat(MAX_SSH_KEY_ASK_LABEL_CODE_POINTS + 1);
        for label in [
            long.as_str(),
            "two\nlines",
            "tab\there",
            "end ",
            "\u{2066}x\u{2069}",
        ] {
            let ask = HubSshKeyAsk {
                host_label: Some(label.into()),
                asked_by: Some(label.into()),
                ..base.clone()
            };
            let shown = shown(ask).unwrap();
            assert_eq!(
                (shown.host_label, shown.asked_by),
                (None, None),
                "{label:?}"
            );
        }
        assert_eq!(shown(base.clone()), Some(base));
    }

    /// A phone's answer reaches the app only for an ask the hub serves now,
    /// named by all four of its facts; the hub takes answers while it has
    /// asks, and none once the app is gone.
    #[test]
    fn an_answer_reaches_the_app_only_for_an_ask_served_now() {
        let vector = vector();
        let published: Vec<HubSshKeyAsk> =
            serde_json::from_value(vector["published"].clone()).unwrap();
        let state = Arc::new(KeyAskState::default());
        state.set(published);
        let answered = Arc::new(Answered(Mutex::default()));
        let asks = KeyAsks::new(Arc::clone(&state), answered.clone());
        let answer: SshKeyAnswer = serde_json::from_value(vector["request"].clone()).unwrap();

        for changed in [
            SshKeyAnswer {
                since: "2026-12-15T03:02:00Z".into(),
                ..answer.clone()
            },
            SshKeyAnswer {
                host_id: "host-2".into(),
                ..answer.clone()
            },
            SshKeyAnswer {
                name: "gate".into(),
                ..answer.clone()
            },
            SshKeyAnswer {
                fingerprint: "SHA256:other".into(),
                ..answer.clone()
            },
            // Published, but not served: its name can't be shown.
            SshKeyAnswer {
                host_id: "host-3".into(),
                name: "mirror\u{2067}.example".into(),
                since: "2026-12-15T02:59:00Z".into(),
                ..answer.clone()
            },
        ] {
            assert_eq!(
                asks.answer(&changed, &crate::permission::PhonePermission::always())
                    .outcome,
                SshKeyAnswerOutcome::Stale,
                "{changed:?}"
            );
        }
        assert!(answered.0.lock().unwrap().is_empty());

        assert_eq!(
            asks.answer(&answer, &crate::permission::PhonePermission::always())
                .outcome,
            SshKeyAnswerOutcome::Accepted
        );
        assert_eq!(*answered.0.lock().unwrap(), vec![answer.clone()]);

        state.clear();
        let mut catalog = empty_catalog();
        asks.serve(&mut catalog);
        assert!(catalog.ssh_key_asks.is_empty() && !catalog.ssh_key_answer);
        assert_eq!(
            asks.answer(&answer, &crate::permission::PhonePermission::always())
                .outcome,
            SshKeyAnswerOutcome::Stale
        );
    }

    /// Over the real path, as `mobile/src-tauri` reads it: the paired
    /// phone's catalog carries the asks, and its answer reaches the app and
    /// comes back framed. A hub where no app publishes asks says nothing of
    /// them and answers no key.
    #[test]
    fn a_paired_phone_is_shown_the_asks_and_its_answer_reaches_the_app() {
        use dure_hub_protocol::hello::HubRequest;
        let vector = vector();
        let state = Arc::new(KeyAskState::default());
        state.set(serde_json::from_value(vector["published"].clone()).unwrap());
        let answered = Arc::new(Answered(Mutex::default()));
        let asks = KeyAsks::new(Arc::clone(&state), answered.clone());
        let hub = crate::test_hub::TestHub::start(|services| services.asking_keys(asks));

        let mut stream = hub.ask(HubRequest::Catalog);
        let catalog = dure_hub_protocol::catalog::read(&mut stream).unwrap();
        assert_eq!(
            serde_json::to_value(&catalog.ssh_key_asks).unwrap(),
            vector["catalog"]["ssh_key_asks"]
        );
        assert!(catalog.ssh_key_answer);

        let request: HubRequest = serde_json::from_value(vector["request"].clone()).unwrap();
        let mut stream = hub.ask(request.clone());
        let result = dure_hub_protocol::ssh_key_ask::read(&mut stream).unwrap();
        assert_eq!(result.outcome, SshKeyAnswerOutcome::Accepted);
        assert_eq!(answered.0.lock().unwrap().len(), 1);

        let without = crate::test_hub::TestHub::start(|services| services);
        let mut stream = without.ask(HubRequest::Catalog);
        let catalog = dure_hub_protocol::catalog::read(&mut stream).unwrap();
        assert!(catalog.ssh_key_asks.is_empty() && !catalog.ssh_key_answer);
        let mut stream = without.ask(request);
        assert!(dure_hub_protocol::ssh_key_ask::read(&mut stream).is_err());
    }

    struct Advises(&'static str);

    impl KeyAnswers for Advises {
        fn answer(&self, _: &SshKeyAnswer, _: &PhonePermission) -> HubSshKeyAnswerResult {
            HubSshKeyAnswerResult::with_advice(SshKeyAnswerOutcome::NotUnknown, self.0)
        }
    }

    /// The app's advice names the Host as the person set it up, so it is
    /// passed on only as a phone can show it; the outcome goes either way.
    #[test]
    fn advice_reaches_a_phone_only_as_written() {
        let vector = vector();
        let state = Arc::new(KeyAskState::default());
        state.set(serde_json::from_value(vector["published"].clone()).unwrap());
        let answer: SshKeyAnswer = serde_json::from_value(vector["request"].clone()).unwrap();
        let shown = |advice: &'static str| {
            KeyAsks::new(Arc::clone(&state), Arc::new(Advises(advice)))
                .answer(&answer, &crate::permission::PhonePermission::always())
        };
        let plain = "db shows a different key than the one on file.";
        assert_eq!(shown(plain).advice.as_deref(), Some(plain));
        for hidden in [
            "db\u{202e}gpj.exe shows a key",
            "zero\u{200b}width",
            "tab\there",
        ] {
            let result = shown(hidden);
            assert_eq!(
                result.outcome,
                SshKeyAnswerOutcome::NotUnknown,
                "{hidden:?}"
            );
            assert_eq!(result.advice, None, "{hidden:?}");
        }
    }

    /// At most [`MAX_SSH_KEY_ASKS`], in the order the app published them.
    #[test]
    fn a_catalog_carries_at_most_its_bound_of_asks() {
        let base: HubSshKeyAsk = serde_json::from_value(vector()["published"][0].clone()).unwrap();
        let state = KeyAskState::default();
        state.set(
            (0..MAX_SSH_KEY_ASKS + 4)
                .map(|n| HubSshKeyAsk {
                    host_id: format!("host-{n}"),
                    ..base.clone()
                })
                .collect(),
        );
        let kept = state.get();
        assert_eq!(kept.len(), MAX_SSH_KEY_ASKS);
        assert_eq!(kept[0].host_id, "host-0");
    }
}
