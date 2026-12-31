//! Pair completed boundaries with the adjacent *observed inputs*, never a
//! summary size or a billing estimate. A first input may already include new work.
use super::{Call, History, Origin, Scan};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::ops::RangeInclusive;

type Key<'a> = (&'a str, &'a str, &'a str);
pub(super) type Details<'a> = BTreeMap<Key<'a>, Samples>;

#[derive(Default)]
pub(super) struct Samples {
    count: usize,
    before: Vec<u64>,
    after: Vec<u64>,
    intervals: Vec<u64>,
}

fn median(values: &mut [u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let middle = values.len() / 2;
    Some(values[(values.len() - 1) / 2].midpoint(values[middle]))
}

impl Samples {
    pub(super) fn summary(mut self) -> Value {
        json!({
            "count":self.count, "paired":self.before.len(),
            "medianBeforeTokens":median(&mut self.before),
            "medianAfterTokens":median(&mut self.after),
            "intervals":self.intervals.len(),
            "medianIntervalMs":median(&mut self.intervals),
        })
    }
}

fn key<'a>(call: &'a Call, history: &'a History) -> Option<Key<'a>> {
    let (binding, uncertain) = history.at(call);
    if uncertain || call.origin != Origin::Itself {
        return None;
    }
    Some((&binding?.agent_id, call.provider, call.model.as_deref()?))
}

fn input(call: &Call) -> u64 {
    call.input
        .saturating_add(call.cached)
        .saturating_add(call.cache_write.unwrap_or(0))
}

pub(super) fn measure<'a>(
    scan: &'a Scan,
    histories: &'a BTreeMap<&str, History>,
    window: RangeInclusive<i64>,
) -> Details<'a> {
    let mut result = Details::new();
    if scan.compactions.is_empty() {
        return result;
    }
    let mut sessions: HashMap<_, Vec<&Call>> = scan
        .compactions
        .keys()
        .map(|(provider, id)| ((*provider, id.as_str()), Vec::new()))
        .collect();
    for call in &scan.calls {
        if call.origin != Origin::Fork
            && window.contains(&call.at)
            && let Some(calls) = sessions.get_mut(&(call.provider, call.conversation.as_str()))
        {
            calls.push(call);
        }
    }
    for ((provider, conversation), ends) in &scan.compactions {
        let Some(history) = histories.get(provider) else {
            continue;
        };
        let calls = sessions
            .get_mut(&(*provider, conversation.as_str()))
            .unwrap();
        calls.sort_unstable_by_key(|call| call.at);
        let mut previous: Option<(i64, Key<'_>, usize)> = None;
        let mut stops = ends
            .iter()
            .copied()
            .filter(|at| window.contains(at))
            .peekable();
        while let Some(end) = stops.next() {
            let pos = calls.partition_point(|call| call.at < end);
            let Some(&before) = calls[..pos].last() else {
                continue;
            };
            // If two calls tie, there is no reliable last input.
            if pos > 1 && calls[pos - 2].at == before.at {
                previous = None;
                continue;
            }
            let Some(identity) = key(before, history) else {
                previous = None;
                continue;
            };
            let samples = result.entry(identity).or_default();
            samples.count += 1;
            if let Some((last, prior, start)) = previous
                && identity == prior
                && calls[start..pos]
                    .iter()
                    .all(|call| key(call, history) == Some(identity))
            {
                samples.intervals.push(end.abs_diff(last));
            }
            let fresh = previous.is_none_or(|(last, _, _)| last < before.at);
            previous = Some((end, identity, pos));
            if fresh
                && let Some(&after) = calls.get(pos)
                && after.at > end
                && calls.get(pos + 1).is_none_or(|next| next.at > after.at)
                && stops.peek().is_none_or(|next| after.at < *next)
                && key(after, history) == Some(identity)
            {
                samples.before.push(input(before));
                samples.after.push(input(after));
            }
        }
    }
    result
}
