//! One event per accepted Dure input, never per result or provider echo.
use super::{AgentIdV1, ServiceState, WINDOW};
use dure_app::{AgentInteractionBindingV1, AgentNoticeKindV1};
use dure_app_sqlite::DeliveredInput;
use serde::Serialize;
use std::collections::BTreeMap;

enum Source {
    Person,
    Child(AgentIdV1, String),
    Named(String),
    Others,
}

#[derive(Default)]
pub(super) struct Messages {
    #[cfg(test)]
    pub(super) rows_read: usize,
    cursor: i64,
    arrivals: Vec<(i64, i64, Source)>,
    names: BTreeMap<AgentIdV1, String>,
}

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct Sender {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub count: usize,
}

impl Messages {
    /// A cold read can need earlier timestamps to reconstruct an episode.
    /// Keep only the current window's senders and the ordinary tail cursor.
    pub async fn read(
        &mut self,
        state: &ServiceState,
        binding: &AgentInteractionBindingV1,
        now: i64,
        since: i64,
    ) -> Option<(bool, Vec<i64>)> {
        let (cursor, deliveries, _rows) = state
            .store
            .delivered_inputs(binding, self.cursor, since)
            .await
            .ok()?;
        #[cfg(test)]
        {
            self.rows_read += _rows;
        }
        let before = (self.arrivals.len(), self.arrivals.last().map(|r| r.0));
        self.arrivals
            .retain(|(seq, at, _)| *seq <= self.cursor && *at > now - WINDOW);
        let mut earlier = Vec::new();
        for input in deliveries {
            if input.at_ms <= now
                && let Some(source) = source(&input)
            {
                if input.at_ms > now - WINDOW {
                    self.arrivals.push((input.sequence, input.at_ms, source));
                } else if input.at_ms >= since {
                    earlier.push(input.at_ms);
                }
            }
        }
        self.cursor = cursor;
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
        earlier.sort_unstable();
        Some((changed || renamed, earlier))
    }

    pub fn times(&self) -> Vec<i64> {
        self.arrivals.iter().map(|(_, at, _)| *at).collect()
    }

    pub fn count(&self) -> usize {
        self.arrivals.len()
    }

    pub fn next_expiry(&self) -> i64 {
        self.arrivals.first().map_or(0, |(_, at, _)| at + WINDOW)
    }

    /// The difference from messageCount belongs to others. A batch of
    /// children has no single sender, and no known number of other senders
    /// can be inferred from unregistered messages.
    pub fn breakdown(&self) -> Vec<Sender> {
        let mut counts = BTreeMap::new();
        for (_, _, source) in &self.arrivals {
            let key = match source {
                Source::Person => (None, None),
                Source::Child(id, fallback) => {
                    (Some(self.names.get(id).unwrap_or(fallback)), Some(id))
                }
                Source::Named(name) => (Some(name), None),
                Source::Others => continue,
            };
            *counts.entry(key).or_insert(0) += 1;
        }
        let mut senders: Vec<_> = counts
            .into_iter()
            .map(|((name, _), count)| Sender {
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
pub(super) fn description(senders: &[Sender], count: usize) -> String {
    let (top, rest) = senders.split_at(senders.len().min(2));
    let mut parts: Vec<_> = top
        .iter()
        .map(|s| {
            format!(
                "{} from {}",
                s.count,
                s.name.as_deref().unwrap_or("the person")
            )
        })
        .collect();
    let remaining = count - top.iter().map(|s| s.count).sum::<usize>();
    if remaining > rest.iter().map(|s| s.count).sum::<usize>() {
        parts.push(format!("{remaining} from others"));
    } else if let [Sender { name: None, .. }] = rest {
        parts.push(format!("{remaining} from the person"));
    } else if !rest.is_empty() {
        let who = if rest.iter().any(|s| s.name.is_none()) {
            "senders"
        } else if rest.len() == 1 {
            "agent"
        } else {
            "agents"
        };
        parts.push(format!("{remaining} from {} other {who}", rest.len()));
    }
    match parts.pop() {
        Some(last) if !parts.is_empty() => format!("{} and {last}", parts.join(", ")),
        Some(only) => only,
        None => String::new(),
    }
}
