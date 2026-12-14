//! The join, as a joiner's windows ask for it (contract D0 5.2-5.5): typed
//! commands behind `caller()`, and the one background task that asks the host
//! after every join that waits. A window reads where each join stands; what
//! the app checks, keeps and sends is `join.rs`'s.

use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime, Webview};

use super::super::client::{ClientError, DeviceClient, Failed};
use super::super::join::{self, LinkRefused, Stage, Stepped, Stopped};
use super::super::presence;
use super::super::switch::Switched;
use super::{blocking, caller, now_ms, TeamError, TeamState, NOT_ALLOWED, UNAVAILABLE};

/// What a pasted link says, read before any key is made or any host dialed.
/// Every field is a hint: the invite the host proves is what counts.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamLinkPreview {
    organization_name: String,
    inviter_name: String,
    expires_at_ms: u64,
}

/// A join this app runs, by its own name for it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamJoin {
    id: String,
    /// Both names are the link's hints.
    organization_name: String,
    inviter_name: String,
    display_name: String,
    progress: TeamJoinProgress,
    /// The host stated another route than the link's, and the workspace
    /// keeps the host's.
    route_changed: bool,
}

/// Where a join stands (5.2 to 5.5), as F3's `TeamJoinProgress`.
#[derive(Debug, Serialize)]
#[serde(
    tag = "stage",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TeamJoinProgress {
    /// Running the three frames with the host.
    Joining,
    /// The host holds the request; the inviter's app has not answered.
    Waiting,
    /// The number to read out. `admitted`: condition 1 of 5.5 held.
    /// `matched`: the person said the inviter heard this number.
    Code {
        code: String,
        admitted: bool,
        matched: bool,
    },
    Joined {
        organization: String,
    },
    /// It ended without joining. Nothing more is tried with that link.
    Ended {
        reason: String,
    },
}

/// The started join's name.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamJoinStarted {
    join: String,
}

impl From<Stopped> for TeamError {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::App(why) => TeamError {
                because: Some(why),
                ..TeamError::code(NOT_ALLOWED)
            },
            Stopped::Host(refusal) => Failed::from(ClientError::Refused(refusal)).into(),
            Stopped::Client(failed) => failed.into(),
        }
    }
}

/// Reads a pasted link: what it says, or why it is not one to join with.
#[tauri::command]
pub(super) async fn read_link<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    link: String,
) -> Result<TeamLinkPreview, TeamError> {
    caller(&webview)?;
    blocking(app, move |state| {
        let device = state.device()?;
        let link = join::read_link(&device.organizations, &link, now_ms()).map_err(refused)?;
        Ok(TeamLinkPreview {
            organization_name: link.organization_name,
            inviter_name: link.inviter_name,
            expires_at_ms: link.expires_at_ms,
        })
    })
    .await
}

fn refused(why: LinkRefused) -> TeamError {
    TeamError {
        because: Some(why.as_str()),
        ..TeamError::code(NOT_ALLOWED)
    }
}

/// Starts the one join a link allows and runs its three frames. A failure
/// before the host took anything may be tried again; after that the join
/// only ends.
#[tauri::command]
pub(super) async fn join<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    link: String,
    display_name: String,
) -> Result<TeamJoinStarted, TeamError> {
    caller(&webview)?;
    let started = blocking(app.clone(), move |state| {
        let device = state.device()?;
        let record = join::start(
            &device.client,
            &Switched::new(join::Hub, state.switch.clone()),
            &state.joins,
            &link,
            &display_name,
            now_ms(),
        )?;
        Ok(record.id().to_owned())
    })
    .await;
    // A join the host took waits, and so does one that ended: its record is
    // swept by the same task.
    run_joins(&app);
    Ok(TeamJoinStarted { join: started? })
}

/// Every join this app runs, and those joined in this process, until the
/// person takes them off the list.
#[tauri::command]
pub(super) async fn joins<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
) -> Result<Vec<TeamJoin>, TeamError> {
    caller(&webview)?;
    blocking(app, |state| {
        let device = state.device()?;
        let records = device
            .organizations
            .joinings()
            .map_err(|_| TeamError::code(UNAVAILABLE))?;
        let mut shown: Vec<TeamJoin> = records
            .iter()
            .filter(|record| !record.joining().dismissed)
            .map(|record| {
                let joining = record.joining();
                TeamJoin {
                    id: record.id().to_owned(),
                    organization_name: joining.organization_name.clone(),
                    inviter_name: joining.inviter_name.clone(),
                    display_name: joining.display_name.clone(),
                    progress: progress(joining),
                    route_changed: joining.route_changed,
                }
            })
            .collect();
        shown.extend(
            state
                .joins
                .joined()
                .into_iter()
                .map(|(id, joined)| TeamJoin {
                    id,
                    organization_name: joined.organization_name,
                    inviter_name: joined.inviter_name,
                    display_name: joined.display_name,
                    progress: TeamJoinProgress::Joined {
                        organization: joined.organization.as_str().to_owned(),
                    },
                    route_changed: joined.route_changed,
                }),
        );
        Ok(shown)
    })
    .await
}

fn progress(joining: &join::Joining) -> TeamJoinProgress {
    match &joining.stage {
        Stage::Made | Stage::Spent => TeamJoinProgress::Joining,
        Stage::Named { .. } => TeamJoinProgress::Waiting,
        Stage::Answered { .. } => match joining.code() {
            Some(code) => TeamJoinProgress::Code {
                code: code.to_string(),
                admitted: joining.admitted,
                matched: joining.matched,
            },
            None => TeamJoinProgress::Waiting,
        },
        Stage::Ended { reason } => TeamJoinProgress::Ended {
            reason: reason.clone(),
        },
    }
}

/// The person says that the inviter heard the same number. Where the keys
/// are bound to this app, the system asks again, quoting it.
#[tauri::command]
pub(super) async fn confirm_match<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    join: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let joined = blocking(app.clone(), move |state| {
        let device = state.device()?;
        let kept = join::confirm_match(&device.client, &state.joins, &join, |class, request| {
            presence::approve(class, request).map(|_| ())
        })?;
        Ok(kept.is_some())
    })
    .await?;
    if !joined {
        run_joins(&app);
    }
    Ok(())
}

/// Gives a join up and drops the keys made for it.
#[tauri::command]
pub(super) async fn cancel_join<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    join: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    blocking(app, move |state| {
        let device = state.device()?;
        Ok(join::cancel(&device.client, &state.joins, &join)?)
    })
    .await
}

/// Takes a joined or ended join off the list.
#[tauri::command]
pub(super) async fn dismiss_join<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    join: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    blocking(app, move |state| {
        let device = state.device()?;
        Ok(join::dismiss(&device.client, &state.joins, &join)?)
    })
    .await
}

/// How soon a join is asked about again when its organization has as many
/// calls under way as it may.
const BUSY_AGAIN: Duration = Duration::from_secs(1);

/// Starts the task that asks after every join that waits, unless it runs.
/// One task serves every join: each is asked when it is due, one at a time,
/// in a place in flight for its organization, as a window's calls are.
pub(super) fn run_joins<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<TeamState>();
    if !state.joins.begin_running() {
        return;
    }
    let app = app.clone();
    let started = std::thread::Builder::new()
        .name("team-joins".into())
        .spawn(move || {
            let state = app.state::<TeamState>();
            loop {
                asking(&state);
                if state.joins.finish() {
                    break;
                }
            }
        });
    if started.is_err() {
        state.joins.finish();
    }
}

/// Asks after each join when it is due, until none waits or team chat is
/// turned off: turned on, the joins that wait go on.
fn asking(state: &TeamState) {
    let mut due: Vec<(String, Instant)> = Vec::new();
    loop {
        if !state.switch.is_on() {
            return;
        }
        let Ok(device) = state.device() else {
            return;
        };
        let Ok(records) = device.organizations.joinings() else {
            return;
        };
        let now = Instant::now();
        // Each join once, when it is due; a new one at once.
        due.retain(|(id, _)| records.iter().any(|record| record.id() == id));
        for record in &records {
            if !due.iter().any(|(id, _)| id == record.id()) {
                due.push((record.id().to_owned(), now));
            }
        }
        let mut waiting = false;
        for (id, at) in &mut due {
            if *at > now {
                waiting = true;
                continue;
            }
            match ask(state, &device.client, id) {
                Some(after) => {
                    *at = Instant::now() + after;
                    waiting = true;
                }
                None => *at = Instant::now() + Duration::from_secs(60 * 60),
            }
        }
        if !waiting {
            return;
        }
        let next = due.iter().map(|(_, at)| *at).min().unwrap_or(now);
        state
            .joins
            .wait_until(next.saturating_duration_since(Instant::now()));
    }
}

/// One look at one join: when to look again, or `None` when it no longer
/// waits.
fn ask(state: &TeamState, client: &DeviceClient, id: &str) -> Option<Duration> {
    let record = client.organizations.find_joining(id).ok()?;
    let organization = record.joining().organization.clone();
    // A window's calls for that organization keep their places.
    let Ok(_flight) = state.take_off(&organization) else {
        return Some(BUSY_AGAIN);
    };
    match join::step(client, &state.joins, id, now_ms()) {
        Ok(Stepped::Waiting(after)) => Some(after),
        Ok(Stepped::Done | Stepped::Joined) => None,
        // The record or the keystore: asked again later, as a hello the host
        // did not answer is.
        Err(_) => Some(state.joins.next_poll(id)),
    }
}
