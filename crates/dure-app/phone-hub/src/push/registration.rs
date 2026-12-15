//! A phone's registration of its alerts with the push service, through this
//! computer (#660).
//!
//! A V1 request is a subscription alone. It registers over v1, unless the
//! phone spoke V2 here before: then it registers over v2 with the grant it
//! handed over then, while that grant still names the subscription
//! (`record.rs`). A V2 request carries its grant and registers over v2.
//!
//! Only the phone's own request registers a V2 phone. The computer's own
//! re-ask ([`register_again`]) never does, so the service's challenge alert,
//! which shows as a banner unless Dure is in front, only ever follows a sync
//! the phone made in the foreground.

use super::record::{self, PushApi};
use super::{Answer, PushService, Unreachable, address::Route};
use crate::devices::DeviceRegistry;
use crate::identity::{self, DeviceToken, HubCertificate};
use dure_hub_protocol::push::{
    PushGrant, PushRefusal, PushRegistration, PushRegistrationResult, PushSubscription,
    PushSubscriptionResult,
};
use std::sync::Arc;

const NO_SERVICE: &str = "This computer has no configured push service";

/// What the push service said to a v1 registration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Registration {
    /// It took it: this computer may send to the phone.
    Taken,
    /// It refuses this computer or the subscription, as with a 403 or 422.
    Refused(String),
    /// It did not answer, or not for now, as with a 5xx: worth asking again.
    Unanswered(String),
}

impl Registration {
    pub(super) fn of(answer: Result<Answer, Unreachable>) -> Self {
        match answer {
            Ok(Answer { status: 200, .. }) => Self::Taken,
            Ok(Answer { status, .. }) => {
                let why = format!("Push service refused registration ({status})");
                if matches!(status, 408 | 429 | 500..) {
                    Self::Unanswered(why)
                } else {
                    Self::Refused(why)
                }
            }
            Err(Unreachable) => {
                Self::Unanswered("Could not reach the push service. Push is not ready.".to_owned())
            }
        }
    }
}

/// What the push service said to a v2 registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum V2Said {
    Taken,
    /// It sent the phone a challenge for the grant's own key.
    Challenged,
    Refused(PushRefusal),
    /// It serves no `/v2`.
    Outdated,
    /// APNs will never deliver to the token.
    Retired,
    /// Not now: what it said before stands.
    Unanswered(PushRefusal),
}

impl V2Said {
    fn of(answer: &Result<Answer, Unreachable>, grant: &PushGrant) -> Self {
        let Ok(answer) = answer else {
            return Self::Unanswered(PushRefusal::ServiceUnreachable);
        };
        match (answer.status, answer.said.as_deref()) {
            (200, _) => Self::Taken,
            // The challenge must be for the key this grant is signed with.
            (202, _) if answer.key.as_deref() == Some(grant.key_id().as_str()) => Self::Challenged,
            (403, Some("grant_expired")) => Self::Refused(PushRefusal::GrantExpired),
            (403, Some("grant_superseded")) => Self::Refused(PushRefusal::GrantSuperseded),
            (404, _) => Self::Outdated,
            (410, _) => Self::Retired,
            (429, _) => Self::Unanswered(PushRefusal::RateLimited),
            (503, Some("capacity")) => Self::Unanswered(PushRefusal::Capacity),
            (408 | 500.., _) => Self::Unanswered(PushRefusal::ServiceUnreachable),
            // A bare 403, a redirect, any other answer.
            _ => Self::Refused(PushRefusal::Refused),
        }
    }
}

/// Answer `phone`'s V1 request, which replaced its own subscription: saved,
/// or why not. A hub given no push service saves it and says this computer
/// has none.
pub(crate) fn answer_subscription(
    registry: &DeviceRegistry,
    push: Option<&PushService>,
    phone: &DeviceToken,
    subscription: Option<PushSubscription>,
) -> PushSubscriptionResult {
    match subscribe(registry, push, phone, subscription) {
        Ok(()) => PushSubscriptionResult::Saved,
        Err(detail) => PushSubscriptionResult::Refused { detail },
    }
}

/// The phone's latest consent is stored before the service is asked, so a
/// service outage never keeps an older, more permissive preference.
fn subscribe(
    registry: &DeviceRegistry,
    push: Option<&PushService>,
    phone: &DeviceToken,
    subscription: Option<PushSubscription>,
) -> Result<(), String> {
    let stored = registry
        .set_push(&phone.token, subscription)
        .map_err(|error| error.to_string())?;
    let Some(subscription) = &stored.push else {
        return Ok(());
    };
    match &stored.push_api {
        Some(PushApi::V2 {
            grant: Some(grant), ..
        }) => {
            let push = push.ok_or(NO_SERVICE)?;
            let certificate = certificate(registry)?;
            match register_v2(registry, push, &certificate, &stored.device_id, subscription, grant)? {
                PushRegistrationResult::Saved { .. } => Ok(()),
                PushRegistrationResult::Refused { detail, .. } => Err(detail),
                PushRegistrationResult::Pending { .. } | PushRegistrationResult::Other => {
                    Err("The push service waits for this phone to confirm its key".into())
                }
            }
        }
        Some(PushApi::V2 { grant: None, .. } | PushApi::Unknown(_)) => {
            Err("This phone's alert grant for this computer was not taken. Open Dure on the phone again.".into())
        }
        None | Some(PushApi::V1Fallback { .. }) => {
            let note = |taken| {
                registry
                    .note_registration(&stored.device_id, subscription, taken)
                    .map_err(|error| error.to_string())
            };
            let refused = || {
                registry
                    .note_refusal(&stored.device_id, subscription)
                    .map_err(|error| error.to_string())
            };
            match ask_v1(registry, push, &stored, subscription)? {
                Registration::Taken => note(true),
                // A phone that never spoke V2 is one from before it: a
                // computer the service does not list takes it through V2.
                Registration::Refused(_) if stored.push_api.is_none() => refused().and(Err(
                    "Phone alerts from this computer need a newer Dure for iPhone.".into(),
                )),
                Registration::Refused(why) => refused().and(Err(why)),
                // What it said before stands.
                Registration::Unanswered(why) => Err(why),
            }
        }
    }
}

/// Answer `phone`'s V2 request. The subscription is applied whatever becomes
/// of the grant, since the pairing token authenticates it; the grant only
/// when it names this computer and that subscription. None turns this
/// phone's alerts off here, and asks the service nothing.
pub(crate) fn answer_registration(
    registry: &DeviceRegistry,
    push: Option<&PushService>,
    phone: &DeviceToken,
    registration: Option<PushRegistration>,
) -> PushRegistrationResult {
    // A device list or an identity this computer cannot read.
    register(registry, push, phone, registration).unwrap_or_else(|detail| {
        PushRegistrationResult::Refused {
            reason: PushRefusal::Other,
            detail,
        }
    })
}

fn register(
    registry: &DeviceRegistry,
    push: Option<&PushService>,
    phone: &DeviceToken,
    registration: Option<PushRegistration>,
) -> Result<PushRegistrationResult, String> {
    let Some(PushRegistration {
        subscription,
        grant,
    }) = registration
    else {
        registry
            .set_push_v2(&phone.token, None, None)
            .map_err(|error| error.to_string())?;
        return Ok(PushRegistrationResult::Saved { expires_at: None });
    };
    let certificate = certificate(registry)?;
    let fits = record::fits(&grant, &subscription, &certificate.fingerprint());
    registry
        .set_push_v2(
            &phone.token,
            Some(subscription.clone()),
            fits.then(|| grant.clone()),
        )
        .map_err(|error| error.to_string())?;
    if !fits {
        return Ok(refused(
            PushRefusal::GrantRefused,
            "The alert grant does not name this computer, this token or this preference",
        ));
    }
    let Some(push) = push else {
        return Ok(refused(PushRefusal::NotConfigured, NO_SERVICE));
    };
    register_v2(
        registry,
        push,
        &certificate,
        &phone.device_id,
        &subscription,
        &grant,
    )
}

/// Register `grant` over v2, and keep what the service said about exactly
/// that grant. A custom service that serves no `/v2` is asked over `/v1`; the
/// official one serves it, so its 404 is an outdated service, not a reason
/// to fall back.
fn register_v2(
    registry: &DeviceRegistry,
    push: &PushService,
    certificate: &HubCertificate,
    device_id: &str,
    subscription: &PushSubscription,
    grant: &PushGrant,
) -> Result<PushRegistrationResult, String> {
    let posted = match push.post(
        certificate,
        Route::Register,
        subscription,
        None,
        Some(grant),
    ) {
        Ok(posted) => posted,
        Err(why) => return Ok(refused(PushRefusal::NotConfigured, &why)),
    };
    let note = |registered| {
        registry
            .note_v2_registration(device_id, subscription, grant, registered)
            .map_err(|error| error.to_string())
    };
    Ok(match V2Said::of(&posted.answer, grant) {
        V2Said::Taken => {
            note(true)?;
            PushRegistrationResult::Saved {
                expires_at: record::expires_at(grant),
            }
        }
        V2Said::Challenged => {
            note(false)?;
            PushRegistrationResult::Pending {
                key_id: grant.key_id(),
            }
        }
        V2Said::Refused(reason) => {
            note(false)?;
            refused(reason, "The push service refused this phone's alert grant")
        }
        V2Said::Retired => {
            registry
                .retire_push(device_id, subscription)
                .map_err(|error| error.to_string())?;
            refused(
                PushRefusal::TokenInvalid,
                "Apple no longer delivers to this phone's token",
            )
        }
        V2Said::Unanswered(reason) => refused(reason, "The push service did not take it now"),
        V2Said::Outdated if posted.service.official() => {
            note(false)?;
            refused(
                PushRefusal::ServiceOutdated,
                "The push service does not serve v2",
            )
        }
        V2Said::Outdated => {
            // To the service that answered 404, whatever the Dure home
            // names meanwhile.
            let origin = posted.service.origin();
            let fallback = push.post_to(
                posted.service,
                certificate,
                Route::Register,
                subscription,
                None,
                None,
            )?;
            match Registration::of(fallback.answer) {
                Registration::Taken => {
                    registry
                        .note_v1_fallback(device_id, subscription, grant, origin)
                        .map_err(|error| error.to_string())?;
                    PushRegistrationResult::Saved { expires_at: None }
                }
                Registration::Refused(_) => {
                    note(false)?;
                    refused(
                        PushRefusal::ServiceOutdated,
                        "The custom push service serves no v2, and its v1 does not take this computer",
                    )
                }
                Registration::Unanswered(why) => refused(PushRefusal::ServiceUnreachable, &why),
            }
        }
    })
}

/// Ask the push service again to take the subscription `phone` has, over
/// v1, and keep that it did. Never for a phone that spoke V2: only its own
/// sync registers it.
pub async fn register_again(
    registry: Arc<DeviceRegistry>,
    push: Arc<PushService>,
    phone: DeviceToken,
) -> Registration {
    tokio::task::spawn_blocking(move || {
        if !phone.asked_by_computer() {
            return Registration::Refused("Only the phone registers a V2 phone".to_owned());
        }
        let Some(subscription) = &phone.push else {
            return Registration::Unanswered("The phone takes no alerts".to_owned());
        };
        let said = ask_v1(&registry, Some(&push), &phone, subscription)
            .unwrap_or_else(Registration::Unanswered);
        if said == Registration::Taken
            && let Err(error) = registry.note_registration(&phone.device_id, subscription, true)
        {
            return Registration::Unanswered(error.to_string());
        }
        said
    })
    .await
    .unwrap_or_else(|_| Registration::Unanswered("Phone registration stopped".to_owned()))
}

/// What the service says to `subscription` over v1, for `phone`. A phone
/// registered over v1 instead of v2 is asked about only at the custom
/// service that took it: at any other the phone's own V2 sync registers it.
pub(in crate::push) fn ask_v1(
    registry: &DeviceRegistry,
    push: Option<&PushService>,
    phone: &DeviceToken,
    subscription: &PushSubscription,
) -> Result<Registration, String> {
    let push = push.ok_or(NO_SERVICE)?;
    let service = push.address.resolve()?;
    if !phone.v1_reaches(&service.origin()) {
        return Ok(Registration::Refused(
            "This phone registered with another push service. Open Dure on the phone again".into(),
        ));
    }
    let certificate = certificate(registry)?;
    let posted = push.post_to(
        service,
        &certificate,
        Route::Register,
        subscription,
        None,
        None,
    )?;
    Ok(Registration::of(posted.answer))
}

/// The identity a phone to answer was paired with: one that is missing now
/// is reported, never replaced by a new one no phone pins.
fn certificate(registry: &DeviceRegistry) -> Result<HubCertificate, String> {
    identity::load_certificate(registry.root()).map_err(|error| error.to_string())
}

fn refused(reason: PushRefusal, detail: &str) -> PushRegistrationResult {
    PushRegistrationResult::Refused {
        reason,
        detail: detail.to_owned(),
    }
}

#[cfg(test)]
#[path = "registration_tests.rs"]
mod tests;
