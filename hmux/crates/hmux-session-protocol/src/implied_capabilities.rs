//! Capabilities a Host's list implies without naming them.
//!
//! Some capabilities have been listed by every public Host wherever that Host
//! lists their parent, from the oldest public Hmux on. Readers count each of
//! them as listed whenever the parent is, so a later Host can stop listing
//! them and free room in its list (CONTRIBUTING.md, "Hmux capabilities")
//! without any of these readers losing them.

use crate::discovery::ManifestCommon;

/// Each parent with the names it implies. A capability that arrived after its
/// parent, or that some public Host listed without it, stays a check of its
/// own. A capability added from now on can never join a group, because
/// earlier Hosts list the parent without it.
pub const IMPLIED_CAPABILITIES_V1: &[(&str, &[&str])] = &[(
    crate::AGENT_STATE_REPORT_CAPABILITY,
    &[
        crate::AGENT_STATE_REPORT_CAUSALITY_CAPABILITY,
        crate::AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY,
        crate::AGENT_STATE_REPORT_OBSERVATION_FENCE_CAPABILITY,
        crate::FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY,
        crate::PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
    ],
)];

/// Whether a Host that lists `listed` offers `capability`, counting what a
/// listed parent implies. Whatever reads an implied name from a Host's own
/// list (a client reading a manifest, or the Host checking its own) reads it
/// through this. A selected list needs no implication: the Host selects what
/// it offers, read through this.
pub fn lists_capability(listed: &[String], capability: &str) -> bool {
    let names = |name: &str| listed.iter().any(|entry| entry == name);
    names(capability)
        || IMPLIED_CAPABILITIES_V1
            .iter()
            .any(|(parent, implied)| implied.contains(&capability) && names(parent))
}

impl ManifestCommon {
    /// Whether this session's Host offers `capability`; see [`lists_capability`].
    pub fn lists_capability(&self, capability: &str) -> bool {
        lists_capability(&self.capabilities, capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_listed_parent_implies_each_of_its_names() {
        for (parent, implied) in IMPLIED_CAPABILITIES_V1 {
            let listed = list(&[parent]);
            for name in *implied {
                assert!(lists_capability(&listed, name), "{parent} implies {name}");
            }
        }
    }

    #[test]
    fn an_implied_name_without_its_parent_is_offered_only_when_listed() {
        let implied = crate::AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY;
        assert!(!lists_capability(
            &list(&["agent_runtime_state_v1"]),
            implied
        ));
        assert!(lists_capability(&list(&[implied]), implied));
    }

    #[test]
    fn capabilities_that_came_after_their_parent_stay_their_own_check() {
        let listed = list(&[crate::AGENT_STATE_REPORT_CAPABILITY]);
        for later in [
            crate::AGENT_PROGRESS_CAPABILITY,
            crate::PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            crate::AGENT_STATE_REPORT_BACKGROUND_WORK_CAPABILITY,
        ] {
            assert!(!lists_capability(&listed, later), "{later} is not implied");
        }
    }

    #[test]
    fn a_parent_is_never_implied_by_its_names() {
        let (parent, implied) = IMPLIED_CAPABILITIES_V1[0];
        assert!(!lists_capability(&list(implied), parent));
    }

    #[test]
    fn no_name_is_implied_by_two_parents_or_is_itself_a_parent() {
        let parents: Vec<&str> = IMPLIED_CAPABILITIES_V1.iter().map(|(p, _)| *p).collect();
        let mut seen = std::collections::BTreeSet::new();
        for (_, implied) in IMPLIED_CAPABILITIES_V1 {
            for name in *implied {
                assert!(seen.insert(*name), "{name} is in two groups");
                assert!(!parents.contains(name), "{name} is also a parent");
            }
        }
    }
}
