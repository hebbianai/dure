//! The IDs each server goes by, pinned with the account whose host key this app
//! checked ([`HostAccount`], #3460). An answer of the person is signed for one
//! ID, and a server says itself which one it has, so this app signs only for the
//! ID it pinned.
//!
//! An ID is pinned when this app sets up the backend there or draws the server's
//! first phone code. Another one, as after the server was set up anew, counts only
//! once the person confirms it in Settings, where its row says so. An ID that two
//! servers report counts for neither.

use super::host_account::HostAccount;
use super::host_hub::HostHubFailure;
use super::kept::Kept;
use crate::dure_backend_transport::{knows_profile, OneMachine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use tauri::Manager as _;

const FILE: &str = "hub-server-ids.json";

/// The ID of the server's phone hub.
pub(super) const PHONES: &str = "phones";
/// The ID of its backend's data.
pub(super) const BACKEND: &str = "backend";

/// What an account said its IDs are, by what each is of.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Said {
    /// The login and the one host key it proved. A profile may pin more, also
    /// other machines' ([`HostAccount`]), so those don't count as this one.
    account: String,
    ids: BTreeMap<String, String>,
}

impl Said {
    fn by(machine: &OneMachine, ids: &[(&str, String)]) -> Result<Self, HostHubFailure> {
        let account = HostAccount::reached_by(machine)?.machine;
        let ids = ids.iter().map(|(of, id)| ((*of).to_owned(), id.clone()));
        Ok(Self {
            account: format!(
                "{} {}",
                account.user,
                account.host_key_fingerprints.join(" ")
            ),
            ids: ids.collect(),
        })
    }

    /// Whether it is another account that says one of the same IDs.
    fn clashes_with(&self, other: &Self) -> bool {
        let same = |(of, id): (&String, &String)| other.ids.get(of) == Some(id);
        self.account != other.account && self.ids.iter().any(same)
    }

    /// Whether `other` has another ID of the kind `of`, where this has one.
    fn replaced_by(&self, other: &Self, of: &str) -> bool {
        let ids = self.ids.get(of).zip(other.ids.get(of));
        ids.is_some_and(|(before, now)| before != now)
    }

    /// Takes over what `other` says; of another account, all of it.
    fn take(&mut self, other: Self) {
        if self.account == other.account {
            self.ids.extend(other.ids);
        } else {
            *self = other;
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Server {
    pinned: Option<Said>,
    /// What it said since that isn't pinned.
    reported: Option<Said>,
}

/// Each server by its backend profile.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct ServerIds {
    servers: BTreeMap<String, Server>,
    /// The record was damaged once, and what it pinned is gone. A set-up pins
    /// nothing any more: the person confirms each server.
    lost: bool,
}

/// Why this app doesn't sign for an ID.
#[derive(Debug, PartialEq)]
enum Unpinned {
    /// None is pinned, or another one.
    Unconfirmed,
    /// The server of this profile reports it too.
    SharedWith(String),
}

impl ServerIds {
    fn sharing(&self, profile_id: &str, said: &Said) -> Option<&str> {
        let mut others = self
            .servers
            .iter()
            .filter(|(other, _)| *other != profile_id);
        others
            .find(|(_, server)| {
                let every = [&server.pinned, &server.reported];
                every
                    .into_iter()
                    .flatten()
                    .any(|other| said.clashes_with(other))
            })
            .map(|(other, _)| other.as_str())
    }

    fn damaged() -> Self {
        Self {
            lost: true,
            ..Self::default()
        }
    }

    /// The server of `profile_id` said this. At `set_up` an ID is pinned where
    /// none of its kind was.
    fn said(&mut self, profile_id: &str, said: &Said, set_up: bool) -> Result<(), Unpinned> {
        let shared = self.sharing(profile_id, said).map(str::to_owned);
        let lost = self.lost;
        let server = self.servers.entry(profile_id.to_owned()).or_default();
        let (pinned, reported) = (&mut server.pinned, &mut server.reported);
        if set_up && !lost && shared.is_none() {
            match pinned {
                None => *pinned = Some(said.clone()),
                Some(pinned) if pinned.account == said.account => {
                    for (of, id) in &said.ids {
                        pinned.ids.entry(of.clone()).or_insert_with(|| id.clone());
                    }
                }
                Some(_) => {}
            }
        }
        let fits = pinned.as_ref().is_some_and(|pinned| {
            let same = |(of, id): (&String, &String)| pinned.ids.get(of) == Some(id);
            pinned.account == said.account && said.ids.iter().all(same)
        });
        if fits {
            if let Some(before) = reported {
                before.ids.retain(|of, _| !said.ids.contains_key(of));
            }
            reported.take_if(|before| before.ids.is_empty());
        } else {
            reported.get_or_insert_default().take(said.clone());
        }
        match shared {
            Some(other) => Err(Unpinned::SharedWith(other)),
            None if fits => Ok(()),
            None => Err(Unpinned::Unconfirmed),
        }
    }

    /// The person confirms what Settings showed them. Whether it was still so.
    fn confirm(&mut self, profile_id: &str, shown: &Said) -> bool {
        if self.sharing(profile_id, shown).is_some() {
            return false;
        }
        let Some(server) = self.servers.get_mut(profile_id) else {
            return false;
        };
        let Some(said) = server.reported.take_if(|reported| reported == shown) else {
            return false;
        };
        let pinned = server.pinned.get_or_insert_default();
        // Set up anew, it makes its hub's ID anew too, with its next first code.
        if pinned.replaced_by(&said, BACKEND) {
            pinned.ids.clear();
        }
        pinned.take(said);
        true
    }

    fn notices(&self) -> Vec<Notice> {
        let notice = |(profile_id, server): (&String, &Server)| {
            let said = server.reported.as_ref().or(server.pinned.as_ref())?;
            // By what the row shows, which is what the person confirms.
            let shared_with = self.sharing(profile_id, said);
            (shared_with.is_some() || server.reported.is_some()).then(|| Notice {
                profile_id: profile_id.clone(),
                said: said.clone(),
                news: News::of(said, server.pinned.as_ref()),
                shared_with: shared_with.map(str::to_owned),
            })
        };
        self.servers.iter().filter_map(notice).collect()
    }
}

/// What is new about a server, next to what was pinned.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum News {
    /// No ID of this kind was pinned.
    First,
    /// Another ID was.
    Id,
    /// Another login or host key was.
    Account,
}

impl News {
    fn of(said: &Said, pinned: Option<&Said>) -> Self {
        match pinned {
            Some(pinned) if pinned.account != said.account => Self::Account,
            Some(pinned) if said.ids.keys().any(|of| pinned.replaced_by(said, of)) => Self::Id,
            _ => Self::First,
        }
    }
}

/// A server whose ID the person has to look at.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    profile_id: String,
    /// What they confirm.
    said: Said,
    news: News,
    /// The profile of the other server that reports the same ID. Neither can be
    /// confirmed while both are listed.
    shared_with: Option<String>,
}

fn kept(app_data: &Path) -> Kept<ServerIds> {
    Kept::new(app_data, FILE, "the servers' IDs").or_damaged(ServerIds::damaged)
}

/// Changes the record, without the servers that are no longer listed.
fn change<T>(
    app_data: &Path,
    listed: impl Fn(&str) -> bool,
    change: impl FnOnce(&mut ServerIds) -> T,
) -> Result<T, HostHubFailure> {
    let mut done = None;
    let written = kept(app_data).change(|ids| {
        ids.servers.retain(|profile_id, _| listed(profile_id));
        done = Some(change(ids));
    });
    let failed = |why| HostHubFailure::new("host_hub_computer_not_ready", why);
    written.map_err(failed)?;
    done.ok_or_else(|| failed("the servers' IDs were not changed".into()))
}

/// An ID this app may sign for. Only a look at the pins makes one.
#[derive(Clone)]
pub(super) struct PinnedId(String);

impl PinnedId {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    #[cfg(test)]
    pub(super) fn of(id: &str) -> Self {
        Self(id.into())
    }
}

/// `id`, which the server says it has, where this app may sign for it.
pub(super) fn may_sign_for(
    app_data: &Path,
    (profile_id, machine): (&str, &OneMachine),
    of: &str,
    id: String,
) -> Result<PinnedId, HostHubFailure> {
    let said = Said::by(machine, &[(of, id.clone())])?;
    pinned(app_data, knows_profile, profile_id, &said)?;
    Ok(PinnedId(id))
}

fn pinned(
    app_data: &Path,
    listed: impl Fn(&str) -> bool,
    profile_id: &str,
    said: &Said,
) -> Result<(), HostHubFailure> {
    match change(app_data, listed, |ids| ids.said(profile_id, said, false))? {
        Ok(()) => Ok(()),
        Err(Unpinned::Unconfirmed) => Err(HostHubFailure::new(
            "backend_scope_mismatch",
            "The app signs only for the server it pinned, and this one reports an ID the app hasn't confirmed",
        )),
        Err(Unpinned::SharedWith(other)) => Err(HostHubFailure::new(
            "server_id_shared",
            format!("The app signs only for the server it pinned, and {other} reports the same ID"),
        )),
    }
}

/// This app has just set the server up: pin what it says, where nothing was. The IDs
/// were read over `machine`, the connection whose host key was checked, and never
/// through a hub or the relay.
pub(super) fn pin_at_set_up(
    app_data: &Path,
    (profile_id, machine): (&str, &OneMachine),
    ids: &[(&str, String)],
) -> Result<(), HostHubFailure> {
    let said = Said::by(machine, ids)?;
    // Where it doesn't fit, its row in Settings says so.
    let _ = change(app_data, knows_profile, |ids| {
        ids.said(profile_id, &said, true)
    })?;
    Ok(())
}

/// The servers whose ID the person has to look at.
#[tauri::command(async)]
pub(crate) fn hub_server_id_notices<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Vec<Notice>, HostHubFailure> {
    let failed = |why| HostHubFailure::new("host_hub_computer_not_ready", why);
    let app_data = super::commands::hub_root(&app).map_err(failed)?;
    let mut ids = kept(&app_data).read().map_err(failed)?;
    ids.servers
        .retain(|profile_id, _| knows_profile(profile_id));
    Ok(ids.notices())
}

/// The person confirms that the server goes by what its row showed (`said`).
#[tauri::command(async)]
pub(crate) fn hub_server_id_confirm<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    said: Said,
) -> Result<(), HostHubFailure> {
    crate::folder_trust::main_window_only(&window, "hub_server_id_confirm")
        .map_err(|why| HostHubFailure::new("full_window_required", why))?;
    let app_data = super::commands::hub_root(window.app_handle())
        .map_err(|why| HostHubFailure::new("host_hub_computer_not_ready", why))?;
    if change(&app_data, knows_profile, |ids| {
        ids.confirm(&profile_id, &said)
    })? {
        return Ok(());
    }
    Err(HostHubFailure::new(
        "server_id_not_as_shown",
        "The server reports another ID by now. Look at its row again",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(account: &str, ids: &[(&str, &str)]) -> Said {
        Said {
            account: account.into(),
            ids: ids
                .iter()
                .map(|(of, id)| ((*of).into(), (*id).into()))
                .collect(),
        }
    }

    #[test]
    fn an_id_counts_once_it_was_pinned_at_set_up() {
        let mut ids = ServerIds::default();
        let cedar = said("dev key-1", &[(PHONES, "one")]);
        assert_eq!(ids.said("cedar", &cedar, false), Err(Unpinned::Unconfirmed));
        assert_eq!(ids.said("cedar", &cedar, true), Ok(()));
        assert_eq!(ids.said("cedar", &cedar, false), Ok(()));
        assert_eq!(ids.notices(), []);
        // The other kind of ID is pinned beside it.
        let backend = said("dev key-1", &[(BACKEND, "data")]);
        assert_eq!(
            ids.said("cedar", &backend, false),
            Err(Unpinned::Unconfirmed)
        );
        assert_eq!(ids.said("cedar", &backend, true), Ok(()));
        assert_eq!(ids.said("cedar", &cedar, false), Ok(()));
    }

    #[test]
    fn a_new_id_or_a_new_host_key_counts_only_once_the_person_confirms_it() {
        for (next, news) in [
            (said("dev key-1", &[(PHONES, "two")]), News::Id),
            (said("dev key-2", &[(PHONES, "one")]), News::Account),
        ] {
            let mut ids = ServerIds::default();
            ids.said("cedar", &said("dev key-1", &[(PHONES, "one")]), true)
                .unwrap();
            // Setting it up again confirms nothing.
            for set_up in [false, true] {
                assert_eq!(ids.said("cedar", &next, set_up), Err(Unpinned::Unconfirmed));
            }
            let shown = ids.notices().remove(0);
            assert_eq!(
                (&shown.said, shown.news, &shown.shared_with),
                (&next, news, &None)
            );
            // It reported another one after the person looked.
            assert!(!ids.confirm("cedar", &said("dev key-1", &[(PHONES, "three")])));
            assert!(ids.confirm("cedar", &shown.said));
            assert_eq!(ids.said("cedar", &next, false), Ok(()));
            assert_eq!(ids.notices(), []);
        }
    }

    #[test]
    fn an_id_that_two_servers_report_counts_for_neither() {
        let mut ids = ServerIds::default();
        let (cedar, birch) = (
            said("dev key-1", &[(PHONES, "one")]),
            said("dev key-2", &[(PHONES, "one")]),
        );
        ids.said("cedar", &cedar, true).unwrap();
        let shared = |with: &str| Err(Unpinned::SharedWith(with.into()));
        assert_eq!(ids.said("birch", &birch, true), shared("cedar"));
        assert_eq!(ids.said("cedar", &cedar, false), shared("birch"));
        assert!(!ids.confirm("birch", &birch));
        let with: Vec<_> = ids
            .notices()
            .into_iter()
            .map(|notice| notice.shared_with)
            .collect();
        assert_eq!(with, [Some("cedar".into()), Some("birch".into())]);
        // Another profile of the same account is the same server.
        ids.servers.remove("birch");
        assert_eq!(ids.said("cedar-again", &cedar, true), Ok(()));
        assert_eq!(ids.said("cedar", &cedar, false), Ok(()));
    }

    #[test]
    fn the_first_id_of_a_kind_is_not_called_a_new_one() {
        let mut ids = ServerIds::default();
        ids.said("cedar", &said("dev key-1", &[(BACKEND, "data")]), true)
            .unwrap();
        let _ = ids.said("cedar", &said("dev key-1", &[(PHONES, "one")]), false);
        assert_eq!(ids.notices()[0].news, News::First);
    }

    /// Cedar was set up anew, and its old ID went to birch with a copy of its files.
    #[test]
    fn a_server_that_no_longer_reports_a_shared_id_can_be_confirmed() {
        let mut ids = ServerIds::default();
        let (cedar, birch) = (
            said("dev key-1", &[(PHONES, "two")]),
            said("dev key-2", &[(PHONES, "one")]),
        );
        ids.said("cedar", &said("dev key-1", &[(PHONES, "one")]), true)
            .unwrap();
        let _ = ids.said("cedar", &cedar, false);
        let _ = ids.said("birch", &birch, false);
        let shared = |ids: &ServerIds| {
            let notices = ids.notices().into_iter();
            notices.map(|one| one.shared_with).collect::<Vec<_>>()
        };
        assert_eq!(shared(&ids), [Some("cedar".into()), None]);
        assert!(ids.confirm("cedar", &cedar));
        assert_eq!(shared(&ids), [None]);
        assert!(ids.confirm("birch", &birch));
        assert_eq!(ids.notices(), []);
    }

    #[test]
    fn one_new_set_up_is_confirmed_once() {
        let mut ids = ServerIds::default();
        let both = |data, one| said("dev key-1", &[(BACKEND, data), (PHONES, one)]);
        ids.said("cedar", &both("data", "one"), true).unwrap();
        let anew = said("dev key-1", &[(BACKEND, "data-2")]);
        assert_eq!(ids.said("cedar", &anew, true), Err(Unpinned::Unconfirmed));
        assert!(ids.confirm("cedar", &anew));
        // Its next first code, drawn here.
        assert_eq!(ids.said("cedar", &both("data-2", "two"), true), Ok(()));
    }

    #[test]
    fn a_damaged_record_pins_nothing_until_the_person_confirms() {
        let home = tempfile::tempdir().unwrap();
        let next = said("dev key-1", &[(PHONES, "two")]);
        let set_up =
            || change(home.path(), |_| true, |ids| ids.said("cedar", &next, true)).unwrap();
        std::fs::write(home.path().join(FILE), "{ not a record").unwrap();
        // Also once the file is a record again.
        for _ in 0..2 {
            assert_eq!(set_up(), Err(Unpinned::Unconfirmed));
        }
        let confirmed = change(home.path(), |_| true, |ids| ids.confirm("cedar", &next));
        assert!(confirmed.unwrap());
        assert_eq!(set_up(), Ok(()));
    }

    #[test]
    fn only_a_pinned_id_is_signed_for() {
        let home = tempfile::tempdir().unwrap();
        let sign_for = |profile: &str, said: &Said| {
            let looked = pinned(home.path(), |_| true, profile, said);
            looked.map_err(|failure| failure.code)
        };
        let one = said("dev key-1", &[(PHONES, "one")]);
        let refused = |code: &str| Err(code.to_owned());
        assert_eq!(sign_for("cedar", &one), refused("backend_scope_mismatch"));
        change(home.path(), |_| true, |ids| ids.said("cedar", &one, true))
            .unwrap()
            .unwrap();
        assert_eq!(sign_for("cedar", &one), Ok(()));
        let changed = said("dev key-1", &[(PHONES, "two")]);
        assert_eq!(
            sign_for("cedar", &changed),
            refused("backend_scope_mismatch")
        );
        let copy = said("dev key-2", &[(PHONES, "one")]);
        assert_eq!(sign_for("birch", &copy), refused("server_id_shared"));
        assert_eq!(sign_for("cedar", &one), refused("server_id_shared"));
    }

    /// Birch was set up first, with an ID that is cedar's.
    #[test]
    fn an_id_pinned_first_by_another_server_counts_for_neither_until_that_is_settled() {
        let home = tempfile::tempdir().unwrap();
        let both = |_: &str| true;
        let cedar = said("dev key-1", &[(PHONES, "one")]);
        let birch = said("dev key-2", &[(PHONES, "one")]);
        let set_up = |profile: &str, said: &Said| {
            change(home.path(), both, |ids| ids.said(profile, said, true)).unwrap()
        };
        let sign_for = |profile: &str, said: &Said| {
            pinned(home.path(), both, profile, said).map_err(|failure| failure.code)
        };
        let shared = || Err("server_id_shared".to_owned());
        assert_eq!(set_up("birch", &birch), Ok(()));
        assert_eq!(sign_for("birch", &birch), Ok(()));
        assert!(set_up("cedar", &cedar).is_err());
        let elsewhere = said("dev key-2", &[(PHONES, "two")]);
        for _ in 0..2 {
            assert_eq!(sign_for("birch", &birch), shared());
            assert_eq!(sign_for("cedar", &cedar), shared());
            // Another ID by now settles nothing by itself.
            assert!(sign_for("birch", &elsewhere).is_err());
        }
        // The person removes birch, then confirms cedar.
        let left = |profile: &str| profile == "cedar";
        let confirmed = change(home.path(), left, |ids| ids.confirm("cedar", &cedar));
        assert!(confirmed.unwrap());
        assert_eq!(sign_for("cedar", &cedar), Ok(()));
    }

    #[test]
    fn a_server_that_is_no_longer_listed_is_forgotten() {
        let home = tempfile::tempdir().unwrap();
        let of = |profile: &str, account: &str, listed: &[&str]| {
            let said = said(account, &[(PHONES, "one")]);
            let listed = |id: &str| listed.contains(&id);
            change(home.path(), listed, |ids| ids.said(profile, &said, true)).unwrap()
        };
        of("cedar", "dev key-1", &["cedar", "birch"]).unwrap();
        assert!(of("birch", "dev key-2", &["cedar", "birch"]).is_err());
        assert_eq!(of("birch", "dev key-2", &["birch"]), Ok(()));
    }
}
