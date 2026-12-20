//! Admission on the host: which limit holds, what was counted, and setting
//! a limit.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::admission::{
    AGENT_RUN, Admission, Counter, CounterKey, Limit, LimitPlace, LimitSpec, PERSONAL_AGENT_RUN,
    admit, check_limit, check_place, count_after, spec_of,
};
use crate::id::{LimitKind, PrincipalId, ResourceId};
use crate::names::action;
use crate::policy::Actor;
use crate::principal::OrganizationKind;

/// One limit, asked about one thing that is about to happen.
pub(super) struct Gate {
    pub(super) key: CounterKey,
    spec: &'static LimitSpec,
    limit: Limit,
    /// How much is there now, for a limit on what exists: a queue, what is
    /// stored. Nothing is counted for it, since what exists is the count.
    existing: Option<u32>,
}

impl Gate {
    /// The same limit, at twice as much.
    pub(super) fn doubled(&self) -> Self {
        let max = self.limit.max.saturating_mul(2);
        Self {
            key: self.key.clone(),
            limit: Limit { max, ..self.limit },
            ..*self
        }
    }
}

impl Draft<'_> {
    /// The limit of `spec` as it holds for these two: the narrowest one
    /// stored, else the built-in ([`Self::built_in`]).
    pub(super) fn gate(
        &self,
        spec: &'static LimitSpec,
        principal: Option<&PrincipalId>,
        conversation: Option<&ResourceId>,
    ) -> Gate {
        let key = CounterKey::of(spec, principal, conversation);
        let limit = key
            .places()
            .iter()
            .find_map(|place| self.host.facts.limit(&key.limit, place))
            .unwrap_or_else(|| self.built_in(spec));
        Gate {
            key,
            spec,
            limit,
            existing: None,
        }
    }

    /// What holds where no limit is stored. In a personal workspace agents
    /// that only answer each other pause sooner ([`PERSONAL_AGENT_RUN`]),
    /// also in one founded before this was so.
    fn built_in(&self, spec: &LimitSpec) -> Limit {
        let personal = self
            .host
            .facts
            .organization(self.host.organization)
            .is_some_and(|found| found.kind == OrganizationKind::Personal);
        if personal && spec.kind == AGENT_RUN.kind {
            PERSONAL_AGENT_RUN
        } else {
            spec.default
        }
    }

    /// The limit on what waits to be delivered to `agent`.
    pub(super) fn queue_gate(&self, spec: &'static LimitSpec, agent: &PrincipalId) -> Gate {
        let gate = self.gate(spec, Some(agent), None);
        // Counting up to the limit is enough to know it is reached.
        let waiting = self.host.facts.queued(agent, gate.limit.max as usize);
        Gate {
            existing: Some(u32::try_from(waiting).unwrap_or(u32::MAX)),
            ..gate
        }
    }

    /// The limit on the files kept for `member`.
    pub(super) fn storage_gate(&self, spec: &'static LimitSpec, member: &PrincipalId) -> Gate {
        Gate {
            existing: Some(self.host.facts.stored_kibibytes(member)),
            ..self.gate(spec, Some(member), None)
        }
    }

    /// The limit on the invites open at once.
    pub(super) fn invite_gate(&self, spec: &'static LimitSpec) -> Gate {
        let gate = self.gate(spec, None, None);
        let most = gate.limit.max as usize;
        let open = self.host.facts.open_invites(self.context.now_ms, most);
        Gate {
            existing: Some(u32::try_from(open).unwrap_or(u32::MAX)),
            ..gate
        }
    }

    /// The limit on the channels `member` made.
    pub(super) fn channel_gate(&self, spec: &'static LimitSpec, member: &PrincipalId) -> Gate {
        let gate = self.gate(spec, Some(member), None);
        let most = gate.limit.max as usize;
        let made = self.host.facts.channels_made(member, most);
        Gate {
            existing: Some(u32::try_from(made).unwrap_or(u32::MAX)),
            ..gate
        }
    }

    /// The limit on the entries kept beside the membership log for `member`.
    pub(super) fn superseded_gate(&self, spec: &'static LimitSpec, member: &PrincipalId) -> Gate {
        let kept = self.host.facts.superseded_by(member);
        Gate {
            existing: Some(u32::try_from(kept).unwrap_or(u32::MAX)),
            ..self.gate(spec, Some(member), None)
        }
    }

    /// Refuses `adding` more when that is above the limit, with the time to
    /// come back when there is one.
    pub(super) fn admitted(&self, gate: &Gate, adding: u32) -> Result<(), Refusal> {
        let admission = self.admission(gate, adding);
        if admission.is_accepted() {
            return Ok(());
        }
        Err(Refusal::Limited {
            limit: gate.key.limit.clone(),
            digest: matches!(admission, Admission::Digest { .. }),
            until_ms: admission.until_ms(),
        })
    }

    /// What is counted under `key`: by this transition so far, else as
    /// stored.
    fn counter(&self, key: &CounterKey) -> Option<Counter> {
        self.counts
            .get(key)
            .copied()
            .or_else(|| self.host.facts.counter(key))
    }

    /// Whether `adding` more may happen now.
    pub(super) fn admission(&self, gate: &Gate, adding: u32) -> Admission {
        let counter = match gate.existing {
            Some(count) => Some(Counter {
                window_start_ms: 0,
                count,
            }),
            None => self.counter(&gate.key),
        };
        admit(
            &gate.limit,
            gate.spec.over,
            counter,
            adding,
            self.context.now_ms,
        )
    }

    /// Counts one more that was admitted.
    pub(super) fn count(&mut self, gate: &Gate) {
        self.count_more(gate, 1);
    }

    /// Counts `adding` more that were admitted.
    pub(super) fn count_more(&mut self, gate: &Gate, adding: u32) {
        if gate.existing.is_some() {
            return;
        }
        let counter = self.counter(&gate.key);
        let counter = count_after(&gate.limit, counter, adding, self.context.now_ms);
        self.counts.insert(gate.key.clone(), counter);
    }

    /// Starts a count over, when there is one to start over.
    pub(super) fn reset(&mut self, gate: &Gate) {
        if self
            .counter(&gate.key)
            .is_some_and(|counter| counter.count > 0)
        {
            self.counts.insert(gate.key.clone(), Counter::default());
        }
    }

    /// Sets, or removes, the limit of `kind` at `place`.
    pub(super) fn set_limit(
        &mut self,
        actor: &Actor,
        kind: &LimitKind,
        place: &LimitPlace,
        to: Option<&Limit>,
    ) -> Result<Reply, Refusal> {
        self.allow(
            actor,
            action::ORGANIZATION_MANAGE,
            &self.host.organization_ref(),
        )?;
        let spec = spec_of(kind).ok_or(Refusal::UnknownLimit)?;
        let invalid = |why: &'static str| Refusal::InvalidLimit(why.into());
        if place == &LimitPlace::Unknown {
            return Err(Refusal::Unsupported);
        }
        check_place(spec, place).map_err(invalid)?;
        match place {
            LimitPlace::Organization | LimitPlace::Unknown => {}
            LimitPlace::Conversation { id } => {
                self.conversation(id)?;
            }
            LimitPlace::Principal { id } => {
                self.host
                    .facts
                    .principal(id)
                    .ok_or(Refusal::UnknownPrincipal)?;
            }
        }
        if let Some(limit) = to {
            check_limit(spec, place, limit).map_err(invalid)?;
        }
        // Setting what is already set writes nothing.
        if self.host.facts.limit(kind, place).as_ref() != to {
            self.changes.push(Change::SetLimit {
                limit: kind.clone(),
                place: place.clone(),
                to: to.copied(),
            });
        }
        Ok(Reply::Done)
    }
}
