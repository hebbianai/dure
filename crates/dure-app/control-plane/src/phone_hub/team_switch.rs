//! Whether members may reach the team organizations this computer hosts, and
//! whether its app shows the team space: one switch for the computer (#1286,
//! design comment 7653653106 with the lead's rulings).
//!
//! It is on only where it is both offered and chosen:
//! - **Offered** by the build ([`TEAM_LINK_OFFERED`]), or by a maintainer to
//!   this one computer, for an internal trial (`phone_hub.team_trial`).
//! - **Chosen** by the person, in Settings (`phone_hub.team_link`).
//!
//! Older backends also stored a separate choice for the personal workspace.
//! We still read it for `team.status` ([`SwitchHome::personal`]).
//!
//! Each is kept beside the hub's home, in a file of its own: the home's
//! record refuses a field it does not know, so an older backend could not
//! read its own home again. Each names the folder it was written in, so that
//! one copied to another computer says nothing there: a maintainer offers the
//! trial to one computer, and its person chooses for it. Whatever can't be
//! read, was written by a newer version or for another folder is a no.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::home::{HomeIdentity, HostLock, home_identity};
use crate::{ControlPlaneError, private_record};

/// Whether every release build for macOS offers the switch. The founder
/// decides when, once the gates on #1286 are met: until then a merge changes
/// nothing for anyone. Back at `false`, it turns the link off for everyone
/// whom nothing else offers it, and keeps what they chose.
const TEAM_LINK_OFFERED: bool = false;

/// Offers the switch in a debug build, for the QA runners. They turn it on as
/// a person does.
const QA_VARIABLE: &str = "DURE_QA_TEAM_LINK";

const CHOICE: &str = "phone-hub-team.json";
const TRIAL: &str = "phone-hub-team-trial.json";
const PERSONAL: &str = "phone-hub-personal.json";
const VERSION: u16 = 1;

/// What may offer the switch to a person here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Offers {
    /// The build offers it to everyone.
    pub(super) build: bool,
    /// A maintainer's trial offer to this computer counts.
    pub(super) trial: bool,
}

impl Offers {
    pub(crate) fn of_this_build() -> Self {
        Self::of(
            cfg!(debug_assertions),
            cfg!(target_os = "macos"),
            std::env::var_os(QA_VARIABLE).is_some_and(|set| set == "1"),
        )
    }

    /// Only macOS releases: elsewhere a member's keys are not bound to the
    /// app yet, so nobody is offered to join or host there (#1286).
    fn of(debug: bool, macos: bool, asked_by_qa: bool) -> Self {
        if debug {
            return Self {
                build: asked_by_qa,
                trial: false,
            };
        }
        Self {
            build: macos && TEAM_LINK_OFFERED,
            trial: macos,
        }
    }
}

/// Who offers the switch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum OfferedBy {
    Build,
    Trial,
}

/// The switch as it stands.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TeamSwitch {
    pub(super) offered: Option<OfferedBy>,
    pub(super) chosen: bool,
}

impl TeamSwitch {
    /// Members may reach this computer, and its app shows the team space.
    pub(super) fn on(self) -> bool {
        self.offered.is_some() && self.chosen
    }
}

/// What was stopped here and could not be kept yet: the next backend would
/// read what stood before it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Unsaved {
    /// The person turned it off.
    pub(super) choice: bool,
    /// The trial offer was taken back.
    pub(super) trial: bool,
}

impl Unsaved {
    pub(super) fn any(self) -> bool {
        self.choice || self.trial
    }
}

/// Where the choice and the trial offer are kept.
#[derive(Clone, Debug)]
pub(super) struct SwitchHome {
    dure_home: PathBuf,
    pub(super) offers: Offers,
}

/// What either file says.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Said {
    team_switch_version: u16,
    on: bool,
    /// The `DURE_HOME` it was written in.
    home: HomeIdentity,
}

impl SwitchHome {
    pub(super) fn new(dure_home: PathBuf, offers: Offers) -> Self {
        Self { dure_home, offers }
    }

    pub(super) fn read(&self, _lock: &HostLock) -> TeamSwitch {
        let offered = self.offered(self.said(TRIAL) == Some(true));
        let chosen = self.said(CHOICE) == Some(true);
        TeamSwitch { offered, chosen }
    }

    /// Who offers the switch, with a maintainer's offer or without.
    pub(super) fn offered(&self, trial: bool) -> Option<OfferedBy> {
        if self.offers.build {
            return Some(OfferedBy::Build);
        }
        (self.offers.trial && trial).then_some(OfferedBy::Trial)
    }

    /// Keeps what the person chose, over whatever was there.
    pub(super) fn choose(&self, _lock: &HostLock, on: bool) -> Result<(), ControlPlaneError> {
        self.say(CHOICE, on)
    }

    /// Keeps a maintainer's offer to this computer, or takes it back. What
    /// the person chose stays.
    pub(super) fn offer_trial(&self, _lock: &HostLock, on: bool) -> Result<(), ControlPlaneError> {
        self.say(TRIAL, on)
    }

    /// A missing record leaves the personal workspace on by default.
    pub(super) fn personal(&self, _lock: &HostLock) -> Option<bool> {
        self.said(PERSONAL)
    }

    /// Keeps what could not be kept when it was stopped, where it can be now.
    pub(super) fn keep_stopped(&self, lock: &HostLock, unsaved: &mut Unsaved) {
        unsaved.choice = unsaved.choice && self.choose(lock, false).is_err();
        unsaved.trial = unsaved.trial && self.offer_trial(lock, false).is_err();
    }

    /// Only a missing record takes the default. Unreadable, copied or
    /// incompatible records still count as off.
    fn said(&self, name: &str) -> Option<bool> {
        let bytes = match private_record::read(&self.dure_home.join(name)) {
            Ok(bytes) => bytes?,
            Err(_) => return Some(false),
        };
        Some(serde_json::from_slice::<Said>(&bytes).is_ok_and(|said| {
            said.team_switch_version == VERSION
                && said.on
                && home_identity(&self.dure_home).is_ok_and(|here| said.home.is(here))
        }))
    }

    fn say(&self, name: &str, on: bool) -> Result<(), ControlPlaneError> {
        private_record::write(
            &self.dure_home.join(name),
            &Said {
                team_switch_version: VERSION,
                on,
                home: home_identity(&self.dure_home)?,
            },
        )
    }
}

#[cfg(test)]
impl super::PhoneHubService {
    /// Seed the record that an older backend left before hosting starts.
    pub(crate) fn seed_personal_choice(&self, on: bool) {
        self.switch.say(PERSONAL, on).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release offers the switch to nobody by itself: the founder decides
    /// when that changes, and this with it. Only a macOS release takes a
    /// maintainer's offer, and only a debug build the QA variable.
    #[test]
    fn a_release_offers_the_switch_to_nobody_by_itself() {
        let nothing = Offers::default();
        let trial_only = Offers {
            trial: true,
            ..nothing
        };
        for asked in [false, true] {
            assert_eq!(Offers::of(false, true, asked), trial_only);
            assert_eq!(Offers::of(false, false, asked), nothing);
        }
        for macos in [false, true] {
            assert_eq!(Offers::of(true, macos, false), nothing);
            let qa = Offers::of(true, macos, true);
            assert!(qa.build && !qa.trial);
        }
    }
}
