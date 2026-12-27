//! Dure inputs, never provider echoes. Keep only times and sender names.
use super::{ServiceState, WINDOW};
use dure_app::{AgentInteractionBindingV1, AgentNoticeKindV1};
use dure_app_sqlite::DeliveredInput;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Messages {
    cursor: i64,
    arrivals: Vec<(i64, i64, Option<String>)>,
    pub heard: Option<i64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct Sender {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub count: usize,
}

impl Messages {
    pub async fn read(
        &mut self,
        state: &ServiceState,
        binding: &AgentInteractionBindingV1,
        now: i64,
        prefix: &str,
    ) -> bool {
        let Ok((cursor, deliveries)) = state
            .store
            .delivered_inputs(binding, self.cursor, now - 2 * WINDOW)
            .await
        else {
            return false;
        };
        let before = (self.arrivals.len(), self.arrivals.last().map(|r| r.0));
        self.arrivals
            .retain(|(seq, at, _)| *seq <= self.cursor && *at > now - WINDOW);
        let mut added = false;
        for input in deliveries {
            if input.id.starts_with(prefix) {
                self.heard = self.heard.max(Some(input.at_ms));
            } else if input.at_ms > now - WINDOW && input.at_ms <= now {
                for name in senders(&input) {
                    self.arrivals.push((input.sequence, input.at_ms, name));
                    added = true;
                }
            }
        }
        self.cursor = cursor;
        if added {
            self.arrivals
                .sort_unstable_by_key(|(seq, at, _)| (*at, *seq));
        }
        before != (self.arrivals.len(), self.arrivals.last().map(|r| r.0))
    }

    pub fn times(&self) -> Vec<i64> {
        self.arrivals.iter().map(|(_, at, _)| *at).collect()
    }

    pub fn breakdown(&self) -> Vec<Sender> {
        let mut counts = BTreeMap::new();
        for (_, _, name) in &self.arrivals {
            *counts.entry(name.clone()).or_insert(0) += 1;
        }
        let mut senders: Vec<_> = counts
            .into_iter()
            .map(|(name, count)| Sender { name, count })
            .collect();
        senders.sort_by_key(|s| std::cmp::Reverse(s.count));
        senders
    }
}

fn senders(input: &DeliveredInput) -> Vec<Option<String>> {
    if input.person {
        return vec![None];
    }
    if let Some(notice) = &input.notice {
        return match notice.kind {
            AgentNoticeKindV1::ChildResults => {
                notice.parts.iter().map(|p| Some(p.name.clone())).collect()
            }
            AgentNoticeKindV1::RemoteMessage => notice
                .sender
                .iter()
                .map(|s| Some(s.label.clone()))
                .collect(),
            _ => vec![],
        };
    }
    // The CLI's dure-send-* ID is the route. Only read the framed name
    // from its header (cli/lib/contracts/dure-send-header.mjs), never a
    // free-form label, a person's pasted example or a provider transcript.
    if input.id.starts_with("dure-send-") {
        let name = input
            .header
            .as_deref()
            .and_then(|h| h.strip_prefix("[dure send · from "))
            .and_then(|h| h.split_once(']'))
            .map(|(h, _)| h.split(" · label ").next().unwrap_or_default().trim())
            .filter(|n| !n.is_empty() && !n.contains(char::is_control))
            .unwrap_or("unregistered");
        return vec![Some(name.into())];
    }
    vec![]
}

pub(super) fn description(senders: &[Sender]) -> String {
    let mut parts: Vec<_> = senders
        .iter()
        .take(2)
        .map(|s| {
            format!(
                "{} from {}",
                s.count,
                s.name.as_deref().unwrap_or("the person")
            )
        })
        .collect();
    if senders.len() > 2 {
        let rest = &senders[2..];
        let n = rest.iter().map(|s| s.count).sum::<usize>();
        let who = if rest.iter().any(|s| s.name.is_none()) {
            "senders"
        } else if rest.len() == 1 {
            "agent"
        } else {
            "agents"
        };
        if let [Sender { name: None, .. }] = rest {
            parts.push(format!("{n} from the person"));
        } else {
            parts.push(format!("{n} from {} other {who}", rest.len()));
        }
    }
    match parts.pop() {
        Some(last) if !parts.is_empty() => format!("{} and {last}", parts.join(", ")),
        Some(only) => only,
        None => String::new(),
    }
}
