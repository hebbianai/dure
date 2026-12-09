//! The join, as an owner's windows ask for it (contract D0 4.7, 5.3): typed
//! commands behind `caller()`. What is answered and admitted comes from this
//! app's sealed record (`join_record.rs`), never from a window's word, and
//! every change that needs the person goes through their prompt.

use dure_team::conversation::looks_like;
use dure_team::host::feature::JOIN;
use dure_team::host::{Answer, PendingJoin, Query, Reply, INVITE_LASTS_MS, MAX_PAGE_ITEMS};
use dure_team::id::{OrgId, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{Membership, MembershipLog, PublicKey};
use dure_team::names::role;
use serde::Serialize;
use tauri::{AppHandle, Runtime, Webview};

use super::super::client::{ClientError, DeviceClient};
use super::super::join_record::{self, InviteDraft, InviteState, JoinFailed, MAX_INVITES};
use super::super::membership::Reading;
use super::super::record::Kept;
use super::{
    blocking, caller, now_ms, organization_id, TeamError, CONFLICT, HOST_ERROR, NOT_ALLOWED,
    NOT_SIGNED, REMOVED,
};

/// What a window may invite someone as, by the words its screens use.
fn role_of(name: &str) -> Result<RoleName, TeamError> {
    let role = match name {
        "member" => role::ORGANIZATION_MEMBER,
        "owner" => role::ORGANIZATION_OWNER,
        "viewer" => role::ORGANIZATION_VIEWER,
        _ => return Err(TeamError::code(NOT_ALLOWED)),
    };
    RoleName::new(role).map_err(|_| TeamError::code(NOT_ALLOWED))
}

fn role_word(role: &RoleName) -> &'static str {
    match role.as_str() {
        role::ORGANIZATION_OWNER => "owner",
        role::ORGANIZATION_VIEWER => "viewer",
        _ => "member",
    }
}

/// An invite the host made: its link is the invite, and the app keeps no copy.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInviteMade {
    link: String,
    expires_at_ms: u64,
}

/// The link holds the invite's seed: never printed.
impl std::fmt::Debug for TeamInviteMade {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TeamInviteMade")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

/// An invite of this app's that is not decided yet.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamOpenInvite {
    /// Its public key, which cancelling it names.
    key: String,
    role: &'static str,
    conversations: Vec<ResourceId>,
    expires_at_ms: u64,
}

/// Someone waiting under an invite this app answered.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamWaitingJoin {
    principal: PrincipalId,
    /// As the joiner chose it, from what this app kept.
    display_name: String,
    /// The host's choice.
    handle: String,
    role: &'static str,
    /// `answered`, or `ready` once their random opened what they committed to.
    stage: &'static str,
    /// People in whose name reads the same (4.7 rule 2).
    looks_like: Vec<TeamLookAlike>,
    expires_at_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct TeamLookAlike {
    name: String,
    handle: String,
}

/// What admitting someone came to: the invite's conversations the host no
/// longer let them into.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamAdmitted {
    left_out: Vec<ResourceId>,
}

impl From<JoinFailed> for TeamError {
    fn from(failed: JoinFailed) -> Self {
        match failed {
            JoinFailed::Client(failed) => failed.into(),
            JoinFailed::NotAllowed(why) => TeamError {
                because: Some(why.as_str()),
                ..TeamError::code(NOT_ALLOWED)
            },
            JoinFailed::NotKept(why) => TeamError {
                because: Some(why.as_str()),
                ..TeamError::code(NOT_ALLOWED)
            },
            JoinFailed::Unexpected => TeamError::code(HOST_ERROR),
            JoinFailed::Draft(why) => TeamError {
                because: Some(why),
                ..TeamError::code(NOT_ALLOWED)
            },
        }
    }
}

/// The log this app follows, read to the host's end: what the record's sealed
/// state is made from. A person the log shows removed manages nothing, and
/// nothing is managed on a log that stopped before the host's end or that
/// the host shows otherwise.
fn followed(client: &DeviceClient, kept: &Kept) -> Result<(), TeamError> {
    match client.follow(kept)? {
        Reading::Read { .. } => Ok(()),
        Reading::Removed => Err(TeamError::code(REMOVED)),
        Reading::Conflict { .. } => Err(TeamError::code(CONFLICT)),
        Reading::Broken { .. } => Err(TeamError::code(NOT_SIGNED)),
    }
}

/// What this device's person is called in the log.
fn own_name(log: &MembershipLog, kept: &Kept) -> String {
    let person = log.person(&kept.joined().principal);
    person.map_or_else(String::new, |person| person.member.display_name)
}

/// Whether two names read the same: with case folded, and look-alike
/// characters taken as what they look like (UTS 39).
fn reads_alike(one: &str, other: &str) -> bool {
    looks_like(&one.to_lowercase()) == looks_like(&other.to_lowercase())
}

/// Makes an invite, at the person's prompt, and gives its link once.
#[tauri::command]
pub(super) async fn invite<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    role: String,
    conversations: Vec<String>,
) -> Result<TeamInviteMade, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    let role = role_of(&role)?;
    let conversations = conversations
        .iter()
        .map(ResourceId::new)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TeamError::code(NOT_ALLOWED))?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client = &device.client;
        followed(client, &kept)?;
        let now = now_ms();
        let lasts = u64::try_from(INVITE_LASTS_MS).unwrap_or_default();
        let draft = InviteDraft {
            role,
            conversations,
            expires_at_ms: now.saturating_add(lasts),
        };
        let made = client.with_sealed_state(&kept, |state| {
            let inviter = own_name(state.log, &kept);
            join_record::invite(client, &kept, state, &inviter, draft, now)
        })??;
        Ok(TeamInviteMade {
            link: made.link,
            expires_at_ms: made.expires_at_ms,
        })
    })
    .await
}

/// This app's invites that are not decided and have not run out.
#[tauri::command]
pub(super) async fn invites<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<Vec<TeamOpenInvite>, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let now = now_ms();
        let open =
            kept.joined().invites.iter().filter(|invite| {
                invite.state != InviteState::Decided && invite.expires_at_ms > now
            });
        Ok(open
            .map(|invite| TeamOpenInvite {
                key: invite.key.to_string(),
                role: role_word(&invite.role),
                conversations: invite.conversations.clone(),
                expires_at_ms: invite.expires_at_ms,
            })
            .collect())
    })
    .await
}

/// Takes an invite of this app's back, at the person's prompt.
#[tauri::command]
pub(super) async fn cancel_invite<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    key: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    let key = PublicKey::parse(&key).map_err(|_| TeamError::code(NOT_ALLOWED))?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client = &device.client;
        followed(client, &kept)?;
        client.with_sealed_state(&kept, |state| {
            join_record::cancel(client, &kept, state, &key)
        })??;
        Ok(())
    })
    .await
}

/// Who waits under this app's invites. Reading them is when this app answers
/// those it may (4.7 rule 1): the random is kept in the sealed record before
/// each answer goes out.
#[tauri::command]
pub(super) async fn waiting<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<Vec<TeamWaitingJoin>, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client = &device.client;
        followed(client, &kept)?;
        let joins = pending(client, &kept)?;
        let devices = client.devices(&kept)?;
        let now = now_ms();
        let sent = &state.answers;
        client.with_sealed_state(&kept, |sealed| {
            for join in &joins {
                if sent.has(&kept, join) {
                    continue;
                }
                match join_record::answer(client, &kept, sealed.log, &devices, join, now) {
                    Ok(()) => sent.add(&kept, join),
                    // What this app keeps can't be read or written: nothing
                    // is answered until it can, and the window is told.
                    Err(JoinFailed::Client(failed))
                        if matches!(
                            failed.error,
                            ClientError::Record(_) | ClientError::Keys(_)
                        ) =>
                    {
                        return Err(failed);
                    }
                    // Not one of this app's or not one it may answer, or the
                    // host did not take it: the next read tries again.
                    Err(_) => {}
                }
            }
            Ok(())
        })??;
        let kept = device.kept(organization.as_str())?;
        client
            .with_sealed_state(&kept, |sealed| shown(&kept, sealed.log, &joins, now))
            .map_err(TeamError::from)
    })
    .await
}

/// The most pages of waiting joins read at once. An owner's app answers at
/// most one join per invite it keeps, so a host that lists more than this
/// lists joins it answers nothing for.
const MAX_PENDING_PAGES: usize = MAX_INVITES.div_ceil(MAX_PAGE_ITEMS) + 1;

/// What the host lists as waiting under the caller's invites, page by page,
/// each join once.
fn pending(client: &DeviceClient, kept: &Kept) -> Result<Vec<PendingJoin>, TeamError> {
    let mut joins: Vec<PendingJoin> = Vec::new();
    let mut after = None;
    for _ in 0..MAX_PENDING_PAGES {
        let query = Query::PendingJoins {
            after: after.clone(),
            limit: MAX_PAGE_ITEMS,
        };
        let Answer::PendingJoins(page) = client.query::<Answer>(kept, &[JOIN], &query)?.document
        else {
            return Err(TeamError::code(HOST_ERROR));
        };
        for join in page.joins {
            let principal = &join.request.statement.principal;
            if !joins
                .iter()
                .any(|seen| &seen.request.statement.principal == principal)
            {
                joins.push(join);
            }
        }
        // Asked again only from further on: a host cannot keep it here.
        match page.next {
            Some(next) if after.as_ref().is_none_or(|after| &next > after) => after = Some(next),
            _ => break,
        }
    }
    Ok(joins)
}

/// The joins this app answered, as its record keeps them.
fn shown(
    kept: &Kept,
    log: &MembershipLog,
    joins: &[PendingJoin],
    now: u64,
) -> Vec<TeamWaitingJoin> {
    let invites = &kept.joined().invites;
    joins
        .iter()
        .filter_map(|join| {
            let principal = &join.request.statement.principal;
            let answered = invites.answered(&join.invite, principal, now)?;
            let ready = join
                .random
                .is_some_and(|random| answered.admitted(random).is_some());
            let name = &answered.joiner().display_name;
            let alike = log.people().filter(|person| person.is_in());
            let alike = alike.filter(|person| reads_alike(&person.member.display_name, name));
            Some(TeamWaitingJoin {
                principal: principal.clone(),
                display_name: name.clone(),
                handle: join.handle.as_str().to_owned(),
                role: role_word(&answered.invite().role),
                stage: if ready { "ready" } else { "answered" },
                looks_like: alike
                    .map(|person| TeamLookAlike {
                        name: person.member.display_name.clone(),
                        handle: person.member.handle.as_str().to_owned(),
                    })
                    .collect(),
                expires_at_ms: answered.invite().expires_at_ms,
            })
        })
        .collect()
}

/// The join of `principal` the host lists, if any.
fn waiting_join(
    client: &DeviceClient,
    kept: &Kept,
    principal: &PrincipalId,
) -> Result<PendingJoin, TeamError> {
    let joins = pending(client, kept)?;
    joins
        .into_iter()
        .find(|join| &join.request.statement.principal == principal)
        .ok_or(TeamError::code(NOT_ALLOWED))
}

/// Lets in whoever this app answered, once they showed their random: at the
/// person's prompt, which begins with the code.
#[tauri::command]
pub(super) async fn admit<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    principal: String,
) -> Result<TeamAdmitted, TeamError> {
    caller(&webview)?;
    let (organization, principal) = organization_and(&organization, &principal)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client = &device.client;
        followed(client, &kept)?;
        let join = waiting_join(client, &kept, &principal)?;
        let now = now_ms();
        let reply = client.with_sealed_state(&kept, |state| {
            join_record::admit(client, &kept, state, &join, now)
        })??;
        match reply {
            Reply::Confirmed { left_out } => Ok(TeamAdmitted { left_out }),
            _ => Err(TeamError::code(HOST_ERROR)),
        }
    })
    .await
}

/// Turns away whoever waits under an invite of this app's, at the person's
/// prompt.
#[tauri::command]
pub(super) async fn refuse<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    principal: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let (organization, principal) = organization_and(&organization, &principal)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client = &device.client;
        followed(client, &kept)?;
        let now = now_ms();
        client.with_sealed_state(&kept, |state| {
            join_record::refuse(client, &kept, state, &principal, now)
        })??;
        Ok(())
    })
    .await
}

fn organization_and(
    organization: &str,
    principal: &str,
) -> Result<(OrgId, PrincipalId), TeamError> {
    let organization = organization_id(organization)?;
    let principal = PrincipalId::new(principal).map_err(|_| TeamError::code(NOT_ALLOWED))?;
    Ok((organization, principal))
}
