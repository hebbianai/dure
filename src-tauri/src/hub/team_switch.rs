//! Team chat's switch for this computer (#1286), as this app follows it.
//!
//! The backend keeps the person's choice and says in every status whether
//! the switch is offered here and whether it is on. This app holds no choice
//! of its own: it hears each status it asks for anyway, tells the team space
//! to reach hosts or not, and tells every window when something changed. So
//! one window's change reaches them all.
//!
//! A change made from the CLI tells no app. While it is on, this app asks by
//! itself, so that one taken back there ends here soon; an offer is found
//! when the person opens Settings, which is where the CLI sends them.

use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter as _, Manager as _, Webview};

use super::backend_hub::{BackendHub, BackendHubError, BackendHubStatus};
use super::commands::HubState;
use crate::team::commands::{caller, hosting_failed, turned, TeamError};

/// Told to every window when the switch changed, with how it stands. A window
/// takes an `on: false` from it at once, and reads the rest with
/// `hub_team_space`.
const EVENT: &str = "hub://team-switch";

/// How often the backend is asked whether it is still on, while it is.
const ASKED_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(super) struct TeamSwitch {
    /// The person may turn it on and off here.
    pub offered: bool,
    pub on: bool,
}

impl TeamSwitch {
    pub(super) fn of(features: &[String]) -> Self {
        let lists = |feature: &str| features.iter().any(|listed| listed == feature);
        Self {
            offered: lists("team_link_choice.v1"),
            on: lists("team_link.v1"),
        }
    }
}

/// What the backend last said, and which request that answered.
#[derive(Default)]
pub struct TeamSwitchCell(Mutex<Heard>);

#[derive(Default)]
struct Heard {
    switch: TeamSwitch,
    /// How often it changed.
    changes: u64,
    asked: u64,
    /// The request `switch` answered.
    answered: u64,
}

/// A request's place among the others.
pub(super) struct Asked(u64);

/// One change, among the others.
struct Change(u64);

/// Asks `every` so often, for as long as what was heard `stands`.
async fn keep_asking<F: Future<Output = ()>>(
    every: Duration,
    stands: impl Fn() -> bool,
    ask: impl Fn() -> F,
) {
    loop {
        tokio::time::sleep(every).await;
        if !stands() {
            return;
        }
        ask().await;
    }
}

impl TeamSwitchCell {
    /// A request for a status goes out now.
    fn asks(&self) -> Asked {
        let mut heard = self.lock();
        heard.asked += 1;
        Asked(heard.asked)
    }

    /// The answer to `asked`: `change` runs when it changed something. An
    /// answer older than one already heard is let go, since the switch may
    /// have been turned in between. The lock is held through `change`, so
    /// two changes are never told the wrong way round.
    fn hears(&self, asked: &Asked, switch: TeamSwitch, change: impl FnOnce(TeamSwitch, Change)) {
        let mut heard = self.lock();
        if asked.0 < heard.answered {
            return;
        }
        heard.answered = asked.0;
        if heard.switch != switch {
            heard.switch = switch;
            heard.changes += 1;
            change(switch, Change(heard.changes));
        }
    }

    /// Nothing changed since.
    fn stands(&self, since: &Change) -> bool {
        self.lock().changes == since.0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What an answer says of the switch. A backend from before phone hubs has
/// none, so it is off. One that gave no answer, or whose hub does not host
/// yet, said nothing: what it said before stands, and a backend that restarts
/// ends no watch here.
fn said(answer: &Result<BackendHubStatus, BackendHubError>) -> Option<TeamSwitch> {
    match answer {
        Ok(status) => Some(TeamSwitch::of(&status.hub.features)),
        Err(BackendHubError::Unsupported) => Some(TeamSwitch::default()),
        Err(
            BackendHubError::NotHosted
            | BackendHubError::CannotHost(_)
            | BackendHubError::Failed { .. },
        ) => None,
    }
}

fn heard(app: &AppHandle, asked: &Asked, answer: &Result<BackendHubStatus, BackendHubError>) {
    let Some(switch) = said(answer) else {
        return;
    };
    app.state::<HubState>()
        .team_switch
        .hears(asked, switch, |switch, change| {
            turned(app, switch.on);
            if let Err(error) = app.emit(EVENT, switch) {
                eprintln!("[hub] Could not tell the windows about team chat: {error}");
            }
            if switch.on {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let cell = &app.state::<HubState>().team_switch;
                    let stands = || cell.stands(&change);
                    keep_asking(ASKED_EVERY, stands, || asked_again(&app)).await;
                });
            }
        });
}

/// One that gives no answer says nothing (`said`).
async fn asked_again(app: &AppHandle) {
    if let Ok(hub) = BackendHub::local(app) {
        let _ = status(app, &hub, false).await;
    }
}

/// The hub's status, its word on the switch heard.
pub(super) async fn status(
    app: &AppHandle,
    hub: &BackendHub,
    list_trial: bool,
) -> Result<BackendHubStatus, BackendHubError> {
    let asked = app.state::<HubState>().team_switch.asks();
    let answer = hub
        .team_status(crate::keystore::protects_teams(), list_trial)
        .await;
    heard(app, &asked, &answer);
    answer
}

/// The person turns team chat on or off for this computer. Off is done also
/// where the backend says it could not keep it; the window is told, since
/// the next start reads what was kept before.
#[tauri::command]
pub async fn hub_team_link(app: AppHandle, webview: Webview, on: bool) -> Result<(), TeamError> {
    caller(&webview)?;
    let hub = BackendHub::local(&app).map_err(|_| not_turned(on, ""))?;
    if on && crate::keystore::protects_teams() {
        let status = status(&app, &hub, false)
            .await
            .map_err(|_| not_turned(on, ""))?;
        if !TeamSwitch::of(&status.hub.features).offered {
            return Err(not_turned(on, "team_link_not_offered"));
        }
    }
    let answer = hub.team_link(on).await;
    if answer.is_ok() {
        // It says how it is now, after every status asked for before it.
        let asked = app.state::<HubState>().team_switch.asks();
        heard(&app, &asked, &answer);
    } else {
        // It may have been turned all the same.
        let _ = status(&app, &hub, false).await;
    }
    answer.map(drop).map_err(|error| {
        // The window says it in a person's words, whatever it was.
        eprintln!("[hub] Could not turn team chat on ({on}): {error}");
        not_turned(on, error.wire_code())
    })
}

/// Why the switch was not turned as asked, by the backend's code. Whatever
/// else came between, this computer did not save the change; nothing here is
/// about a workspace's host.
fn not_turned(on: bool, code: &str) -> TeamError {
    match code {
        // Taken back from elsewhere since the window last heard.
        "team_link_not_offered" => hosting_failed(code),
        // Off all the same, until the backend reads what was kept before.
        "team_switch_not_kept" if !on => TeamError::hosting("switch_off"),
        _ => TeamError::hosting("switch"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend_hub::script;
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const OFF: TeamSwitch = TeamSwitch {
        offered: true,
        on: false,
    };
    const ON: TeamSwitch = TeamSwitch {
        offered: true,
        on: true,
    };

    fn answered(features: &[&str]) -> Result<BackendHubStatus, BackendHubError> {
        let mut status = script::status(json!({ "running": false, "registered": false }));
        status["features"] = json!(features);
        Ok(serde_json::from_value(status).unwrap())
    }

    /// The form the windows read of the event (`onTeamChatTurned`).
    #[test]
    fn the_news_says_by_name_whether_it_is_on() {
        let told = serde_json::to_value(OFF).unwrap();
        assert_eq!(told, json!({ "offered": true, "on": false }));
    }

    #[test]
    fn the_switch_is_what_the_backend_lists_and_no_answer_says_nothing() {
        let host = "host.v1";
        assert_eq!(said(&answered(&[host])), Some(TeamSwitch::default()));
        let choice = "team_link_choice.v1";
        assert_eq!(said(&answered(&[host, choice])), Some(OFF));
        let link = "team_link.v1";
        assert_eq!(said(&answered(&[host, choice, link])), Some(ON));
        // From before phone hubs: there is nothing to turn on.
        let before = Err(BackendHubError::Unsupported);
        assert_eq!(said(&before), Some(TeamSwitch::default()));
        // Starting again, or gone for a moment: what it said before stands.
        assert_eq!(said(&Err(BackendHubError::NotHosted)), None);
        let lost = BackendHubError::Failed {
            code: "backend_transport_lost".into(),
            message: String::new(),
        };
        assert_eq!(said(&Err(lost)), None);
    }

    #[test]
    fn a_change_is_told_once_and_an_answer_from_before_it_is_let_go() {
        let cell = TeamSwitchCell::default();
        let told = Mutex::new(Vec::new());
        let hears = |asked: &Asked, switch| {
            cell.hears(asked, switch, |switch, _| told.lock().unwrap().push(switch));
        };
        let first = cell.asks();
        hears(&first, ON);
        hears(&cell.asks(), ON);
        assert_eq!(*told.lock().unwrap(), [ON], "said again, it is no news");

        // A status asked for while it was still on is answered only after the
        // person turned it off.
        let late = cell.asks();
        hears(&cell.asks(), OFF);
        hears(&late, ON);
        assert_eq!(*told.lock().unwrap(), [ON, OFF]);

        hears(&cell.asks(), ON);
        assert_eq!(*told.lock().unwrap(), [ON, OFF, ON]);
    }

    /// Taken back from the CLI, nobody tells this app: it asks while it is
    /// on, hears it, and asks no more. Turned on again, only the newest turn
    /// asks.
    #[tokio::test]
    async fn it_is_asked_for_while_it_is_on_and_no_longer() {
        let cell = TeamSwitchCell::default();
        let changed = |switch| {
            let mut made = None;
            cell.hears(&cell.asks(), switch, |_, change| made = Some(change));
            made.unwrap()
        };
        let asked = AtomicUsize::new(0);
        let on = changed(ON);
        let ask = || async {
            if asked.fetch_add(1, Ordering::SeqCst) == 2 {
                cell.hears(&cell.asks(), TeamSwitch::default(), |_, _| ());
            }
        };
        let every = Duration::from_millis(1);
        keep_asking(every, || cell.stands(&on), ask).await;
        assert_eq!(asked.load(Ordering::SeqCst), 3);

        let again = changed(ON);
        keep_asking(every, || cell.stands(&on), ask).await;
        assert_eq!(asked.load(Ordering::SeqCst), 3, "an earlier turn asks on");
        assert!(cell.stands(&again));
    }

    #[test]
    fn a_turn_that_was_not_taken_says_why_and_never_names_a_host() {
        let because = |on, code| not_turned(on, code).because;
        assert_eq!(because(true, "team_link_not_offered"), Some("off"));
        assert_eq!(because(true, "team_switch_not_kept"), Some("switch"));
        // Done all the same, for as long as the backend runs.
        assert_eq!(because(false, "team_switch_not_kept"), Some("switch_off"));
        for away in ["phone_hub_not_hosted", "backend_transport_unavailable", ""] {
            assert_eq!(because(true, away), Some("switch"), "{away}");
            assert_eq!(because(false, away), Some("switch"), "{away}");
        }
    }
}
