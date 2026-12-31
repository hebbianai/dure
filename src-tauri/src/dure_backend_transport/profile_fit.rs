//! What a profile's backend lacks of what this app can ask a backend for,
//! read from what the profile pinned when it was added, without connecting
//! (#1751). A backend is replaced by every update, and the profile has to be
//! added again then, so the pinned list is the backend's own.

use std::collections::BTreeSet;

use serde::Serialize;

use super::{
    compare_version,
    operation_capability::{requestable_capabilities, SUGGEST_PROVIDER, WORK_LEVELS},
    subscription::{subscription_capabilities, FOLDER_ANSWERS},
    ExpectedBackend, ProtocolVersion,
};

/// The backend transport protocol this app speaks.
const APP_PROTOCOL: ProtocolVersion = ProtocolVersion { major: 1, minor: 0 };

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProfileFit {
    /// What this app can ask for that the backend did not declare, sorted.
    missing_capabilities: Vec<&'static str>,
    /// Whether the backend speaks this app's protocol.
    protocol_supported: bool,
    /// Whether a server takes the person's answers about folders from this app
    /// (#3460). One that doesn't still lacks nothing.
    takes_folder_answers: bool,
    offers_resume_choice: bool,
    remembers_resume_choice: bool,
    /// The optional Auto choice needs both the read and the launch.
    offers_provider_choice: bool,
    /// Reading and editing the lists is separate from starting by kind.
    stores_work_levels: bool,
    offers_work_level_choice: bool,
    offers_queued_work_level_choice: bool,
}

/// Every capability a request or a subscription from one of the app's
/// windows can need.
fn app_capabilities() -> BTreeSet<&'static str> {
    requestable_capabilities()
        .chain(subscription_capabilities())
        .collect()
}

pub(super) fn profile_fit(expected: &ExpectedBackend) -> ProfileFit {
    let declares = |capability: &str| {
        expected
            .capabilities
            .iter()
            .any(|declared| declared == capability)
    };
    let offers_provider_choice = declares(SUGGEST_PROVIDER)
        && declares("agent_spawn.provider_choice.v1")
        && declares("agent_spawn.start.v1");
    let offers_work_level_choice =
        offers_provider_choice && declares(dure_backend_client::WORK_LEVEL_CAPABILITY);
    let protocol_supported = compare_version(&expected.protocol.minimum, &APP_PROTOCOL).is_le()
        && compare_version(&expected.protocol.maximum, &APP_PROTOCOL).is_ge();
    ProfileFit {
        missing_capabilities: app_capabilities()
            .into_iter()
            .filter(|capability| !declares(capability))
            .collect(),
        takes_folder_answers: declares(FOLDER_ANSWERS),
        offers_resume_choice: declares(dure_backend_client::RESUME_CHOICE_CAPABILITY),
        remembers_resume_choice: declares(dure_backend_client::RESUME_CHOICE_CAPABILITY)
            && declares(dure_backend_client::APP_ANSWERS_CAPABILITY),
        stores_work_levels: declares(WORK_LEVELS),
        offers_provider_choice,
        offers_work_level_choice,
        offers_queued_work_level_choice: protocol_supported
            && offers_work_level_choice
            && declares(dure_app::AGENT_START_QUEUE_CAPABILITY)
            && declares(dure_app::QUEUED_WORK_LEVEL_CAPABILITY),
        protocol_supported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dure_backend_transport::ProtocolRange;

    fn expected(
        capabilities: Vec<String>,
        minimum: (u16, u16),
        maximum: (u16, u16),
    ) -> ExpectedBackend {
        ExpectedBackend {
            backend_id: "remote-backend".into(),
            generation: "remote-v1".into(),
            protocol: ProtocolRange {
                minimum: ProtocolVersion {
                    major: minimum.0,
                    minor: minimum.1,
                },
                maximum: ProtocolVersion {
                    major: maximum.0,
                    minor: maximum.1,
                },
            },
            capabilities,
        }
    }

    fn this_release() -> Vec<String> {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../cli/lib/control-plane-build-identity.json"
        ))
        .unwrap();
        serde_json::from_value(manifest["identity"]["capabilities"].clone()).unwrap()
    }

    #[test]
    fn a_backend_of_this_release_lacks_nothing_the_app_asks_for() {
        assert_eq!(
            profile_fit(&expected(this_release(), (1, 0), (1, 0))),
            ProfileFit {
                missing_capabilities: Vec::new(),
                protocol_supported: true,
                takes_folder_answers: true,
                offers_resume_choice: true,
                remembers_resume_choice: false,
                offers_provider_choice: true,
                stores_work_levels: true,
                offers_work_level_choice: true,
                offers_queued_work_level_choice: true,
            }
        );
    }

    #[test]
    fn resume_answers_are_optional_and_saving_also_needs_app_answers() {
        let mut capabilities = this_release();
        capabilities.push(dure_backend_client::APP_ANSWERS_CAPABILITY.into());
        let fit = profile_fit(&expected(capabilities.clone(), (1, 0), (1, 0)));
        assert!(fit.offers_resume_choice && fit.remembers_resume_choice);
        capabilities.retain(|name| name != dure_backend_client::RESUME_CHOICE_CAPABILITY);
        let older = profile_fit(&expected(capabilities, (1, 0), (1, 0)));
        assert!(!older.offers_resume_choice && !older.remembers_resume_choice);
        assert!(older.missing_capabilities.is_empty());
    }

    #[test]
    fn the_app_asks_for_its_requests_variants_and_subscriptions_but_not_the_phone_hub() {
        let capabilities = app_capabilities();
        for capability in [
            "backend.connection.persistent",
            "backend.release.v1",
            "schedule.runtime_observation_v1",
            "agent_conversation.subscribe.v7",
            "agent_conversation.activity.v1",
        ] {
            assert!(capabilities.contains(capability), "{capability}");
        }
        // Only the backend on this computer hosts the phone hub.
        assert!(!capabilities.contains("phone_hub.v1"));
    }

    /// A backend that predates `client_link.v1` (before 0.2.126) still has
    /// only an update available, and so has one that can't name a server: the
    /// app asks the backend on this computer which agents here its agents are
    /// under, never one over SSH (#1799, #2823).
    #[test]
    fn a_backend_without_client_link_lacks_nothing_the_app_asks_of_it() {
        let older: Vec<String> = this_release()
            .into_iter()
            .filter(|capability| {
                capability != "client_link.v1"
                    && capability != "agent_manager.servers.v1"
                    && capability != "agent_secret.kept.v1"
                    && capability != "agent_secret.release_once.v1"
                    && capability != "agent_secret.send_first.v1"
                    && capability != "agent_secret.until.v1"
                    && capability != "agent_secret.send_first_until.v1"
            })
            .collect();
        assert_eq!(
            profile_fit(&expected(older, (1, 0), (1, 0))),
            ProfileFit {
                missing_capabilities: Vec::new(),
                protocol_supported: true,
                takes_folder_answers: true,
                offers_resume_choice: true,
                remembers_resume_choice: false,
                offers_provider_choice: true,
                stores_work_levels: true,
                offers_work_level_choice: true,
                offers_queued_work_level_choice: true,
            }
        );
    }

    #[test]
    fn a_backend_that_takes_no_folder_answers_says_so_and_lacks_nothing() {
        let older: Vec<String> = this_release()
            .into_iter()
            .filter(|capability| capability != "folder_trust.signed.v1")
            .collect();
        assert_eq!(
            profile_fit(&expected(older, (1, 0), (1, 0))),
            ProfileFit {
                missing_capabilities: Vec::new(),
                protocol_supported: true,
                takes_folder_answers: false,
                offers_resume_choice: true,
                remembers_resume_choice: false,
                offers_provider_choice: true,
                stores_work_levels: true,
                offers_work_level_choice: true,
                offers_queued_work_level_choice: true,
            }
        );
    }

    #[test]
    fn a_host_without_work_levels_still_supports_ordinary_starts() {
        let mut older = this_release();
        older.retain(|capability| capability != WORK_LEVELS);
        let fit = profile_fit(&expected(older, (1, 0), (1, 0)));
        assert!(!fit.stores_work_levels);
        assert!(fit.offers_provider_choice);
        assert!(fit.offers_queued_work_level_choice);
        assert!(fit.missing_capabilities.is_empty());
    }

    #[test]
    fn storing_work_levels_does_not_qualify_a_host_for_level_starts() {
        let mut older = this_release();
        older.retain(|cap| cap != dure_backend_client::WORK_LEVEL_CAPABILITY);
        let fit = profile_fit(&expected(older, (1, 0), (1, 0)));
        assert!(fit.stores_work_levels && fit.offers_provider_choice);
        assert!(!fit.offers_work_level_choice);
        assert!(!fit.offers_queued_work_level_choice);
        assert!(fit.missing_capabilities.is_empty());
    }

    #[test]
    fn a_direct_start_by_kind_still_fits_without_either_queue_capability() {
        for absent in [
            dure_app::AGENT_START_QUEUE_CAPABILITY,
            dure_app::QUEUED_WORK_LEVEL_CAPABILITY,
        ] {
            let mut older = this_release();
            older.retain(|cap| cap != absent);
            let fit = profile_fit(&expected(older, (1, 0), (1, 0)));
            assert!(fit.offers_work_level_choice);
            assert!(!fit.offers_queued_work_level_choice);
            assert!(fit.missing_capabilities.is_empty());
        }
    }

    #[test]
    fn manual_starts_still_fit_when_either_half_of_auto_is_absent() {
        for absent in [SUGGEST_PROVIDER, "agent_spawn.provider_choice.v1"] {
            let mut older = this_release();
            older.retain(|capability| capability != absent);
            let fit = profile_fit(&expected(older, (1, 0), (1, 0)));
            assert!(!fit.offers_provider_choice);
            assert!(!fit.offers_work_level_choice);
            assert!(!fit.offers_queued_work_level_choice);
            assert!(fit.missing_capabilities.is_empty());
        }
    }

    #[test]
    fn names_what_an_older_backend_did_not_declare() {
        let older: Vec<String> = this_release()
            .into_iter()
            .filter(|capability| {
                capability != "account_recovery.boundary.v1" && capability != "agent_manager.v1"
            })
            .collect();
        assert_eq!(
            profile_fit(&expected(older, (1, 0), (1, 0))).missing_capabilities,
            vec!["account_recovery.boundary.v1", "agent_manager.v1"]
        );
    }

    /// It still takes the key that answers one question (#2359).
    #[test]
    fn a_backend_from_before_whole_answers_lacks_only_them() {
        let older: Vec<String> = this_release()
            .into_iter()
            .filter(|capability| capability != "agent_runtime.native.answer_questions.v1")
            .collect();
        assert_eq!(
            profile_fit(&expected(older, (1, 0), (1, 0))).missing_capabilities,
            vec!["agent_runtime.native.answer_questions.v1"]
        );
    }

    #[test]
    fn a_backend_whose_protocol_range_leaves_out_the_apps_does_not_fit() {
        for (minimum, maximum, supported) in [
            ((1, 0), (1, 0), true),
            ((0, 9), (1, 2), true),
            ((1, 1), (1, 3), false),
            ((2, 0), (2, 0), false),
            ((0, 1), (0, 9), false),
        ] {
            let fit = profile_fit(&expected(this_release(), minimum, maximum));
            assert_eq!(
                fit.protocol_supported, supported,
                "{minimum:?}..{maximum:?}"
            );
            assert_eq!(fit.offers_queued_work_level_choice, supported);
        }
    }
}
