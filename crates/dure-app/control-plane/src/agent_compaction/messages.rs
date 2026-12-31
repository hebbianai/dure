//! One event per accepted Chat input or main terminal prompt.
use super::{AgentIdV1, Reader, ServiceState, WINDOW};
use dure_app::{
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentNoticeKindV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
};
use dure_app_sqlite::DeliveredInput;
use serde::Serialize;
use std::{collections::BTreeMap, ops::Range};

enum Source {
    Person,
    Child(AgentIdV1, String),
    Named(String),
    Others,
}

#[derive(Default)]
pub(super) struct Messages {
    pub(super) cursor: i64,
    arrivals: Vec<(i64, i64, Source)>,
    names: BTreeMap<AgentIdV1, String>,
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub(super) enum SenderKind {
    Person,
    Agent,
}

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct Sender {
    pub kind: SenderKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub count: usize,
}

/// A resumed conversation can cross between Chat and terminal many times.
/// Cache the committed selections until the next revision, including when
/// two moves happen between observations of the same Chat binding.
#[derive(Default)]
pub(super) struct History {
    pub revision: i64,
    pub terminal: Vec<Range<i64>>,
    pub former_chat: Option<AgentInteractionBindingV1>,
}

impl History {
    pub async fn read(
        state: &ServiceState,
        selection: &AgentRuntimeSelectionV1,
        conversation: &str,
    ) -> Option<Self> {
        use AgentInteractionProfileV1::NativeCli;
        let mut history = Self {
            revision: selection.revision,
            ..Self::default()
        };
        let moves = state
            .store
            .committed_agent_moves(&selection.agent_id)
            .await
            .ok()?;
        let mut profile = selection.interaction_profile;
        let mut end = i64::MAX;
        for change in moves {
            let intent = change.intent;
            if intent.source.provider_id != selection.provider_id
                || intent.provider_conversation_ref.as_option() != Some(conversation)
            {
                break;
            }
            let source = intent.source.interaction_profile;
            if source == profile {
                continue;
            }
            // Selection and transition commit share this timestamp.
            // The instant of a switch belongs to the new runtime.
            if profile == NativeCli {
                history.terminal.push(change.updated_at_ms..end);
                if selection.interaction_profile == NativeCli
                    && history.former_chat.is_none()
                    && let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } =
                        intent.source_authority
                {
                    history.former_chat = Some(binding);
                }
            }
            end = change.updated_at_ms;
            profile = source;
        }
        if profile == NativeCli {
            history.terminal.push(i64::MIN..end);
        }
        Some(history)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Arrival {
    pub at: i64,
    pub terminal: bool,
}

impl Messages {
    /// The incremental reader owns the file cursor. Replace the window
    /// from its facts so a rebind, truncation or replacement never adds a
    /// second copy. Only a cold replay needs times outside the window.
    pub fn terminal(
        &mut self,
        reader: &Reader,
        periods: &[Range<i64>],
        now: i64,
        since: i64,
    ) -> Vec<Arrival> {
        let mut earlier = Vec::new();
        // Journal sequences start at one. Zero identifies a transcript
        // input and never advances the Chat cursor.
        self.arrivals.retain(|(sequence, _, _)| *sequence != 0);
        for (at, name) in reader.inputs() {
            if at > now || !periods.iter().any(|period| period.contains(&at)) {
                continue;
            }
            if at > now - WINDOW {
                let source = name.map_or(Source::Others, |name| Source::Named(name.to_owned()));
                self.arrivals.push((0, at, source));
            } else if at >= since {
                earlier.push(Arrival { at, terminal: true });
            }
        }
        self.arrivals.sort_unstable_by_key(|(_, at, _)| *at);
        earlier
    }

    /// A cold read can need earlier timestamps to reconstruct an episode.
    /// Keep only the current window's senders and the ordinary tail cursor.
    pub async fn read(
        &mut self,
        state: &ServiceState,
        binding: &AgentInteractionBindingV1,
        now: i64,
        since: i64,
    ) -> Option<(bool, Vec<Arrival>)> {
        let (cursor, deliveries) = state
            .store
            .delivered_inputs(binding, self.cursor, since)
            .await
            .ok()?;
        self.arrivals.retain(|(sequence, _, _)| *sequence != 0);
        let before = (self.arrivals.len(), self.arrivals.last().map(|r| r.0));
        self.arrivals
            .retain(|(seq, at, _)| *seq <= self.cursor && *at > now - WINDOW);
        let mut earlier = Vec::new();
        let caught_up = deliveries.iter().all(|input| input.at_ms <= now);
        for input in deliveries {
            if input.at_ms <= now
                && let Some(source) = source(&input)
            {
                if input.at_ms > now - WINDOW {
                    self.arrivals.push((input.sequence, input.at_ms, source));
                } else if input.at_ms >= since {
                    earlier.push(Arrival {
                        at: input.at_ms,
                        terminal: false,
                    });
                }
            }
        }
        self.cursor = if caught_up { cursor } else { self.cursor };
        self.arrivals
            .sort_unstable_by_key(|(seq, at, _)| (*at, *seq));
        let changed = before != (self.arrivals.len(), self.arrivals.last().map(|r| r.0));
        // Only the children actually heard from need an indexed name lookup.
        let run_names: BTreeMap<_, _> = self
            .arrivals
            .iter()
            .filter_map(|(_, _, sender)| match sender {
                Source::Child(id, name) => Some((id.clone(), name.clone())),
                _ => None,
            })
            .collect();
        let mut names = run_names.clone();
        if !names.is_empty()
            && let Ok(given) = state
                .store
                .given_agent_names(&names.keys().cloned().collect::<Vec<_>>())
                .await
        {
            names.extend(given.into_iter().filter_map(|(id, name)| Some((id, name?))));
        }
        // dure send records only the header name. Associate it with a
        // child only when the name identifies that child unambiguously.
        let mut aliases = BTreeMap::new();
        for (id, name) in run_names.iter().chain(&names) {
            let entry = aliases.entry(name).or_insert(Some(id));
            if *entry != Some(id) {
                *entry = None;
            }
        }
        for (_, _, sender) in &mut self.arrivals {
            if let Source::Named(label) = sender
                && let Some(Some(id)) = aliases.get(label)
            {
                *sender = Source::Child((*id).clone(), run_names[*id].clone());
            }
        }
        let renamed = self.names != names;
        self.names = names;
        Some((changed || renamed, earlier))
    }

    pub fn replay(&self, mut earlier: Vec<Arrival>) -> Vec<Arrival> {
        earlier.extend(self.arrivals.iter().map(|(seq, at, _)| Arrival {
            at: *at,
            terminal: *seq == 0,
        }));
        earlier.sort_unstable_by_key(|arrival| arrival.at);
        earlier
    }

    pub fn times(&self) -> Vec<i64> {
        self.arrivals.iter().map(|(_, at, _)| *at).collect()
    }

    pub fn count(&self) -> usize {
        self.arrivals.len()
    }

    pub fn description(&self) -> String {
        description(&self.breakdown(), self.count())
    }

    pub fn next_expiry(&self) -> i64 {
        self.arrivals.first().map_or(0, |(_, at, _)| at + WINDOW)
    }

    /// Only known senders have rows. Batches, unregistered messages
    /// and unlabelled terminal inputs still contribute to the total.
    pub fn breakdown(&self) -> Vec<Sender> {
        let mut counts = BTreeMap::new();
        for (_, _, source) in &self.arrivals {
            let key = match source {
                Source::Person => (SenderKind::Person, None, None),
                Source::Child(id, fallback) => (
                    SenderKind::Agent,
                    Some(self.names.get(id).unwrap_or(fallback)),
                    Some(id),
                ),
                Source::Named(name) => (SenderKind::Agent, Some(name), None),
                Source::Others => continue,
            };
            *counts.entry(key).or_insert(0) += 1;
        }
        let mut senders: Vec<_> = counts
            .into_iter()
            .map(|((kind, name, _), count)| Sender {
                kind,
                name: name.cloned(),
                count,
            })
            .collect();
        senders.sort_by_key(|s| std::cmp::Reverse(s.count));
        senders
    }
}

fn source(input: &DeliveredInput) -> Option<Source> {
    if input.person {
        return Some(Source::Person);
    }
    if let Some(notice) = &input.notice {
        return match notice.kind {
            AgentNoticeKindV1::ChildResults => Some(match notice.parts.as_slice() {
                [part] => match &part.agent_id {
                    Some(id) => Source::Child(id.clone(), part.name.clone()),
                    None => Source::Named(part.name.clone()),
                },
                _ => Source::Others,
            }),
            AgentNoticeKindV1::RemoteMessage => notice
                .sender
                .as_ref()
                .map(|s| Source::Named(s.label.clone())),
            _ => None,
        };
    }
    // The CLI's dure-send-* ID is the route. Never take a sender from
    // a free-form label or a person's pasted example.
    input.id.starts_with("dure-send-").then(|| {
        input
            .header
            .as_deref()
            .and_then(|h| h.strip_prefix("[dure send · from "))
            .and_then(|h| h.split_once(']'))
            .map(|(h, _)| h.split(" · label ").next().unwrap_or_default().trim())
            .filter(|n| !n.is_empty() && *n != "unregistered" && !n.contains(char::is_control))
            .map_or(Source::Others, |name| Source::Named(name.to_owned()))
    })
}

/// A header can be pasted by anyone. It is only a display name, never
/// evidence of who wrote the input or whether it counts.
pub(super) fn terminal_sender(text: &str) -> Option<String> {
    let name = dure_app::queued_message_sender_from_input(text).or_else(|| {
        // A typed result starts with the title, then the child Run header.
        let body = text.strip_prefix("Your child Run **").or_else(|| {
            let (title, body) = text.split_once("\n\n")?;
            (!title.contains('\n'))
                .then_some(body)?
                .strip_prefix("Your child Run **")
        })?;
        Some(body.split_once("**")?.0)
    })?;
    (!name.is_empty()
        && name != "unregistered"
        && name.len() <= 320
        && !name.contains(char::is_control))
    .then(|| name.to_owned())
}

/// Who the `count` messages came from, so that the parts add up. Nothing when
/// no sender is known.
pub(super) fn description(senders: &[Sender], count: usize) -> String {
    if senders.is_empty() {
        return String::new();
    }
    let (top, rest) = senders.split_at(senders.len().min(2));
    let mut parts: Vec<_> = top
        .iter()
        .map(|s| {
            let from = match s.kind {
                SenderKind::Person => "the person",
                SenderKind::Agent => s.name.as_deref().unwrap_or("an agent"),
            };
            format!("{} from {from}", s.count)
        })
        .collect();
    let remaining = rest.iter().map(|s| s.count).sum::<usize>();
    if rest.len() == 1 && rest[0].kind == SenderKind::Person {
        parts.push(format!("{remaining} from the person"));
    } else if !rest.is_empty() {
        let who = if rest.iter().any(|s| s.kind == SenderKind::Person) {
            "senders"
        } else if rest.len() == 1 {
            "agent"
        } else {
            "agents"
        };
        parts.push(format!("{remaining} from {} other {who}", rest.len()));
    }
    let named = senders.iter().map(|s| s.count).sum::<usize>();
    if count > named {
        parts.push(format!("{} with no sender named", count - named));
    }
    match parts.pop() {
        Some(last) if !parts.is_empty() => format!("{} and {last}", parts.join(", ")),
        Some(only) => only,
        None => String::new(),
    }
}

#[cfg(test)]
#[test]
fn terminal_load_chat_notice_only_names_identified_senders() {
    let mut messages = Messages::default();
    for sequence in 1..=46 {
        messages.arrivals.push((sequence, sequence, Source::Others));
    }
    let notice = |messages: &Messages| {
        super::agent_notice(
            &Default::default(),
            &messages.description(),
            messages.count(),
            0,
        )
    };
    assert!(notice(&messages).contains("you got 46 messages. Every step"));
    for (i, name) in ["lead", "ops", "tests", "web"].iter().enumerate() {
        messages.arrivals[i].2 = Source::Named((*name).into());
    }
    assert!(
        notice(&messages)
            .contains("you got 46 messages: 1 from lead, 1 from ops, 2 from 2 other agents and 42 with no sender named.")
    );
}

#[cfg(test)]
#[test]
fn agent_load_identifies_the_person_and_agents_explicitly() {
    let messages = Messages {
        arrivals: vec![
            (1, 1, Source::Person),
            (2, 2, Source::Named("editor".into())),
        ],
        ..Messages::default()
    };
    assert_eq!(
        serde_json::json!(messages.breakdown()),
        serde_json::json!([{"kind":"person","count":1},{"kind":"agent","name":"editor","count":1}])
    );
}
