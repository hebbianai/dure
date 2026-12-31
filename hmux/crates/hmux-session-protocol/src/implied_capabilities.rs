//! Capabilities a Host's list implies without naming them.
//!
//! Every public Host offers these capabilities wherever the parent applies.
//! A Host can leave a name off its manifest and still select it in a hello.

use crate::discovery::{ManifestCommon, SessionClass};

/// What implies a group of capabilities: another capability on the same
/// list, or the class of the session the list belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImpliedBy {
    Capability(&'static str),
    SessionClass(SessionClass),
}

/// A name can only join a group if every public Host with the parent has
/// always supported it. New capabilities therefore need their own checks.
pub const IMPLIED_CAPABILITIES_V1: &[(ImpliedBy, &[&str])] = &[
    (
        ImpliedBy::Capability(crate::AGENT_STATE_REPORT_CAPABILITY),
        &[
            // Before v0.2.130, brokers refuse a turn's start without the
            // causality or conversation fence name, leaving it looking idle.
            crate::AGENT_STATE_REPORT_CAUSALITY_CAPABILITY,
            crate::FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY,
            // Keep this name listed too. Old brokers drop the ID instead of
            // refusing, so a repeated completion can end the next turn.
            crate::AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY,
            crate::AGENT_STATE_REPORT_OBSERVATION_FENCE_CAPABILITY,
            // Old relays skip identity-only updates without this name. Even
            // a clean exit then looks like a failure before the first turn.
            crate::PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
        ],
    ),
    (
        ImpliedBy::SessionClass(SessionClass::Managed),
        &[
            // Omit both together. Older backends refuse an idle stop without
            // the first, but time idle locally if only the second is absent.
            crate::MANAGED_PROVIDER_SEMANTIC_QUIESCENT_STOP_CAPABILITY,
            crate::SEMANTIC_IDLE_OBSERVATION_CAPABILITY,
            crate::PROVIDER_RELEASE_BARRIER_CAPABILITY,
            // Keep both environment names listed. Clients before v0.2.131
            // check them after launch and can report failure for a live provider.
            crate::PROVIDER_STATE_ENVIRONMENT_CAPABILITY,
            crate::PROVIDER_STATE_ENVIRONMENT_REMOVAL_CAPABILITY,
        ],
    ),
];

/// Whether the Host of a `session_class` session that lists `listed` offers
/// `capability`, counting what a listed parent or the class implies.
/// Whatever reads an implied name from a Host's own list (a client reading a
/// manifest, or the Host checking its own) reads it through this. A selected
/// list needs no implication: the Host selects what it offers, read through
/// this.
pub fn lists_capability(session_class: SessionClass, listed: &[String], capability: &str) -> bool {
    let names = |name: &str| listed.iter().any(|entry| entry == name);
    names(capability)
        || IMPLIED_CAPABILITIES_V1
            .iter()
            .filter(|(_, implied)| implied.contains(&capability))
            .any(|(parent, _)| match parent {
                ImpliedBy::Capability(parent) => names(parent),
                ImpliedBy::SessionClass(class) => *class == session_class,
            })
}

impl ManifestCommon {
    /// Whether this session's Host offers `capability`; see [`lists_capability`].
    pub fn lists_capability(&self, capability: &str) -> bool {
        lists_capability(self.session_class, &self.capabilities, capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_listed_parent_or_the_session_class_implies_each_of_its_names() {
        for (parent, implied) in IMPLIED_CAPABILITIES_V1 {
            let (session_class, listed) = match parent {
                ImpliedBy::Capability(parent) => (SessionClass::Standalone, list(&[parent])),
                ImpliedBy::SessionClass(class) => (*class, Vec::new()),
            };
            for name in *implied {
                assert!(
                    lists_capability(session_class, &listed, name),
                    "{parent:?} implies {name}"
                );
            }
        }
    }

    #[test]
    fn an_implied_name_without_its_parent_is_offered_only_when_listed() {
        let implied = crate::AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY;
        let other = list(&["agent_runtime_state_v1"]);
        assert!(!lists_capability(SessionClass::Managed, &other, implied));
        assert!(lists_capability(
            SessionClass::Managed,
            &list(&[implied]),
            implied
        ));
    }

    #[test]
    fn a_standalone_session_implies_none_of_the_managed_names() {
        let (_, managed) = IMPLIED_CAPABILITIES_V1
            .iter()
            .find(|(parent, _)| *parent == ImpliedBy::SessionClass(SessionClass::Managed))
            .unwrap();
        for name in *managed {
            assert!(!lists_capability(SessionClass::Standalone, &[], name));
            assert!(lists_capability(
                SessionClass::Standalone,
                &list(&[name]),
                name
            ));
        }
    }

    #[test]
    fn capabilities_that_came_after_their_parent_stay_their_own_check() {
        let listed = list(&[crate::AGENT_STATE_REPORT_CAPABILITY]);
        for later in [
            crate::AGENT_PROGRESS_CAPABILITY,
            crate::PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            crate::AGENT_STATE_REPORT_BACKGROUND_WORK_CAPABILITY,
            // Windows managed Hosts never list it.
            crate::MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
        ] {
            assert!(
                !lists_capability(SessionClass::Managed, &listed, later),
                "{later} is not implied"
            );
        }
    }

    #[test]
    fn a_parent_capability_is_never_implied_by_its_names() {
        for (parent, implied) in IMPLIED_CAPABILITIES_V1 {
            if let ImpliedBy::Capability(parent) = parent {
                assert!(!lists_capability(
                    SessionClass::Managed,
                    &list(implied),
                    parent
                ));
            }
        }
    }

    #[test]
    fn no_name_is_implied_twice_or_is_itself_a_parent() {
        let mut seen = std::collections::BTreeSet::new();
        for (_, implied) in IMPLIED_CAPABILITIES_V1 {
            for name in *implied {
                assert!(seen.insert(*name), "{name} is in two groups");
                assert!(
                    !IMPLIED_CAPABILITIES_V1
                        .iter()
                        .any(|(parent, _)| *parent == ImpliedBy::Capability(name)),
                    "{name} is also a parent"
                );
            }
        }
    }
}
