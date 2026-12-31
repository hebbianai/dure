//! Group the same attributed calls the login rows use. A model name
//! belongs to one provider. Missing identities stay unattributed.
use super::{Breakdown, Call, Totals, UsageBinding, agent_name};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Model<'a> = (&'static str, Option<&'a str>);

#[derive(Default)]
struct Agent<'a> {
    latest: Option<(i64, &'a str)>,
    logins: BTreeSet<(&'static str, &'a str)>,
    models: BTreeMap<Model<'a>, (Totals, Breakdown)>,
    uncertain: bool,
}

#[derive(Default)]
pub(super) struct Combined<'a> {
    agents: BTreeMap<Option<&'a str>, Agent<'a>>,
    entries: usize,
}

impl<'a> Combined<'a> {
    /// Share the row limit between this view and login details. Never
    /// admit a call to just one of the two views.
    pub(super) fn record(
        &mut self,
        call: &'a Call,
        binding: Option<&'a UsageBinding>,
        login: Option<&'a str>,
        uncertain: bool,
        available: usize,
    ) -> bool {
        let id = binding.map(|b| b.agent_id.as_str());
        let key = (call.provider, call.model.as_deref());
        let exists = self
            .agents
            .get(&id)
            .is_some_and(|agent| agent.models.contains_key(&key));
        if self.entries + usize::from(!exists) > available {
            return false;
        }
        let agent = self.agents.entry(id).or_default();
        if let Some(b) = binding
            && agent.latest.is_none_or(|(at, _)| at < call.at)
        {
            agent.latest = Some((call.at, agent_name(&b.agent_id, &b.name)));
        }
        if let Some(login) = login {
            agent.logins.insert((call.provider, login));
        }
        agent.uncertain |= uncertain;
        let (total, parts) = agent.models.entry(key).or_insert_with(|| {
            self.entries += 1;
            let empty = Totals::empty(call);
            (empty, Breakdown::empty(empty))
        });
        total.add(call);
        parts.add(call);
        true
    }

    pub(super) fn finish(self, mut details: super::compactions::Details<'a>) -> Value {
        let mut model_tokens: BTreeMap<_, u64> = BTreeMap::new();
        for agent in self.agents.values() {
            for (key, (total, _)) in &agent.models {
                let tokens = model_tokens.entry(*key).or_default();
                *tokens = tokens.saturating_add(total.tokens());
            }
        }
        let mut rows = Vec::with_capacity(self.agents.len());
        for (id, agent) in self.agents {
            let mut models = Vec::with_capacity(agent.models.len());
            for (key, (total, parts)) in agent.models {
                let mut line = json!(total);
                line["providerId"] = json!(key.0);
                line["model"] = json!(key.1);
                line["breakdown"] = json!(parts);
                line["modelTokens"] = json!(key.1.map(|_| model_tokens[&key]));
                if let (Some(agent_id), Some(model)) = (id, key.1)
                    && let Some(samples) = details.remove(&(agent_id, key.0, model))
                {
                    line["compaction"] = samples.summary();
                }
                models.push(line);
            }
            rows.push(json!({
                "agentId": id, "agentName":agent.latest.map(|(_, name)| name),
                "loginCount":agent.logins.len(), "uncertain":agent.uncertain,
                "models":models
            }));
        }
        Value::Array(rows)
    }
}
