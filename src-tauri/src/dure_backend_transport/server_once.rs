//! Desktop Work only. A form is bound to the proved login, backend generation
//! and the card checked there. Its binding stays on this computer.
use super::{app_root, DureBackendTransportState, ProvenServer};
use crate::hub::kept_values::{self, Choice, Server};
use crate::team::commands::TeamError;
use dure_backend_client::{
    route_authority, selected_profile, server_once, ProfileTransport, Wiped, MAX_CLOCK_SKEW_MS,
    SERVER_KEPT, SERVER_ONCE,
};
use dure_hub_protocol::secret::{agent_ok, command_ok, label_ok, value_ok};
use dure_team::ask::{ServerAction, ServerCard};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::path::Path;

mod offer;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    card: ServerCard,
    #[serde(borrow)]
    action: ServerAction<Option<&'a str>>,
}

fn changed() -> TeamError {
    // Refusal harm (access): a changed key can send the value to a different server under the same profile.
    TeamError::hosting("secret_not_sent")
}

fn binding(server: &ProvenServer, card: &impl Serialize) -> Result<String, TeamError> {
    let route = route_authority::authority_for(&server.selected);
    let input = serde_json::to_vec(&(route, &server.key.key_type, &server.key.blob, card))
        .map_err(|_| TeamError::not_allowed())?;
    Ok(format!("{:x}", Sha256::digest(input)))
}

impl DureBackendTransportState {
    pub(crate) async fn work_request(
        &self,
        profile: &str,
        body: &mut Value,
    ) -> Result<Value, TeamError> {
        let root = app_root().map_err(|_| TeamError::unreachable())?;
        self.work_request_in(&root, profile, body).await
    }

    async fn work_request_in(
        &self,
        root: &Path,
        profile: &str,
        body: &mut Value,
    ) -> Result<Value, TeamError> {
        let server = self.proved_for_work(root, profile)?;
        let endpoint = Endpoint {
            state: self,
            server,
            root,
        };
        let fields = body.as_object_mut().ok_or_else(TeamError::not_allowed)?;
        let binding = fields.remove("binding");
        let project = fields.remove("project");
        let choice = fields
            .remove("choice")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| TeamError::not_allowed())?;
        let form = Form {
            binding: binding.as_ref().and_then(Value::as_str),
            project: project.as_ref().and_then(Value::as_str),
            choice,
        };
        if fields.contains_key("card") {
            endpoint.card(body, form).await
        } else {
            endpoint.offer(body, form).await
        }
    }

    fn proved_for_work(&self, root: &Path, profile: &str) -> Result<ProvenServer, TeamError> {
        let selected =
            selected_profile(root, &self.config, Some(profile)).map_err(|_| changed())?;
        if !selected
            .profile
            .expected
            .capabilities
            .iter()
            .any(|c| c == SERVER_ONCE)
        {
            return Err(TeamError::hosting("server_update"));
        }
        let proof = self.proven_servers();
        let server = proof
            .borrow()
            .get(profile)
            .cloned()
            .filter(|s| s.selected.same_connection_identity(&selected))
            .ok_or_else(changed)?;
        Ok(ProvenServer {
            selected,
            key: server.key,
        })
    }

    pub(crate) fn kept_server(&self, profile: &str) -> Result<Server, TeamError> {
        let root = app_root().map_err(|_| changed())?;
        identity(&self.proved_for_work(&root, profile)?)
    }

    pub(crate) async fn end_server_kept(&self, saved: &Server, id: &str) -> bool {
        let Ok(root) = app_root() else { return false };
        let Ok(server) = self.proved_for_work(&root, &saved.profile) else {
            return false;
        };
        let endpoint = Endpoint {
            state: self,
            server,
            root: &root,
        };
        if !endpoint.keeps() || identity(&endpoint.server).as_ref().ok() != Some(saved) {
            return false;
        }
        let mut body = json!({"endKept":id});
        endpoint
            .ask(&mut body)
            .await
            .is_ok_and(|reply| reply["ended"] == true)
    }
}

// A backend restart changes a live preview, but not the login to which a
// person saved a value. Another key pinned by the same profile never fits.
fn identity(server: &ProvenServer) -> Result<Server, TeamError> {
    let profile = &server.selected.profile;
    let ProfileTransport::Ssh {
        host, port, user, ..
    } = &profile.transport
    else {
        return Err(changed());
    };
    let input = serde_json::to_vec(&(host, port, user, &server.key.key_type, &server.key.blob))
        .map_err(|_| changed())?;
    Ok(Server {
        profile: profile.id.clone(),
        identity: format!("{:x}", Sha256::digest(input)),
        computer: format!("{user}@{host}:{port}"),
    })
}

struct Endpoint<'a> {
    state: &'a DureBackendTransportState,
    server: ProvenServer,
    root: &'a Path,
}

struct Form<'a> {
    binding: Option<&'a str>,
    project: Option<&'a str>,
    choice: Option<Choice>,
}

impl Endpoint<'_> {
    fn keeps(&self) -> bool {
        self.server
            .selected
            .profile
            .expected
            .capabilities
            .iter()
            .any(|c| c == SERVER_KEPT)
    }

    async fn ask(&self, body: &mut Value) -> Result<Value, TeamError> {
        let server = &self.server;
        let selected = &server.selected;
        let profile = &selected.profile.id;
        let proof = self.state.proven_servers();
        body["generation"] = json!(selected.profile.expected.generation);
        body["schemaVersion"] = json!(1);
        let current = || {
            selected_profile(self.root, &self.state.config, Some(profile))
                .is_ok_and(|now| selected.same_connection_identity(&now))
                && proof.borrow().get(profile).is_some_and(|live| {
                    live.key == server.key && selected.same_connection_identity(&live.selected)
                })
        };
        let reply = server_once(selected, &self.state.config, &server.key, body, current)
            .await
            .map_err(|error| match error.code() {
                "backend_transport_ssh_failed"
                    if error
                        .details
                        .as_ref()
                        .is_some_and(|d| d["serverKey"] == "refused") =>
                {
                    changed()
                }
                "backend_transport_ssh_failed"
                    if error
                        .details
                        .as_ref()
                        .is_some_and(|d| d["gateway"] == "unsupported") =>
                {
                    TeamError::hosting("server_update")
                }
                "backend_transport_generation_mismatch" | "backend_transport_peer_untrusted" => {
                    changed()
                }
                "team_refused"
                    if error
                        .details
                        .as_ref()
                        .is_some_and(|d| d["reasonCode"] == "preview_changed") =>
                {
                    changed()
                }
                _ => TeamError::unreachable(),
            })?;
        if reply["schemaVersion"] != 1 {
            return Err(TeamError::host_error());
        }
        Ok(reply)
    }

    // Never take the folder from a command. The app's project for this
    // agent must agree with the direct conversation on the verified server.
    async fn choices(&self, view: &mut Value, project: Option<&str>, reply: &Value) {
        let Some(project) = project.filter(|p| self.keeps() && matches_project(p, reply)) else {
            return;
        };
        let Ok(server) = identity(&self.server) else {
            return;
        };
        view["computer"] = json!(server.computer);
        view["project"] = json!(project);
        if let Ok(choices) = kept_values::choices(server, project.to_owned()).await {
            view["kept"] = choices;
        }
    }

    async fn card(&self, body: &mut Value, form: Form<'_>) -> Result<Value, TeamError> {
        let request = Request::deserialize(&*body).map_err(|_| TeamError::not_allowed())?;
        let stamp = binding(&self.server, &request.card)?;
        let inspect = matches!(request.action, ServerAction::Inspect {});
        if form.binding.is_some_and(|id| id != stamp) || form.binding.is_none() && !inspect {
            return Err(changed());
        }
        let seq = request.card.seq;
        if let ServerAction::Give {
            value,
            latest_start_ms,
            ..
        } = request.action
        {
            check_value(value, form.choice.as_ref())?;
            if let Some(choice) = form.choice {
                if !self.keeps() {
                    return Err(TeamError::hosting("server_update"));
                }
                let preview = self
                    .ask(&mut json!({"card":request.card,"action":{"inspect":{}}}))
                    .await?;
                let agent = recipient(&choice.shown, &preview, "agentName")?;
                let project = choice.shown.clone();
                let until = possible_expiry(latest_start_ms, None)?;
                return kept_values::give(
                    identity(&self.server)?,
                    project,
                    agent,
                    choice,
                    Wiped::new(body.take()),
                    until,
                    |mut sent| async move {
                        let reply = self.ask(&mut sent.0).await?;
                        shown(&reply, seq, &stamp)
                    },
                )
                .await;
            }
        } else if form.choice.is_some() {
            return Err(TeamError::not_allowed());
        }
        let reply = self.ask(body).await?;
        let mut view = shown(&reply, seq, &stamp)?;
        if inspect && view["ready"] == true {
            self.choices(&mut view, form.project, &reply).await;
        }
        Ok(view)
    }
}

fn matches_project(project: &str, reply: &Value) -> bool {
    reply["ready"] == true
        && reply["project"] == project
        && project.starts_with('/')
        && dure_team::decision::check_project(project).is_ok()
}

fn recipient(project: &str, reply: &Value, name: &str) -> Result<String, TeamError> {
    reply[name]
        .as_str()
        .filter(|agent| {
            matches_project(project, reply)
                && agent_ok(agent)
                && !dure_team::redact::holds_known_key(agent)
        })
        .map(str::to_owned)
        .ok_or_else(|| TeamError::hosting("kept_moved"))
}

fn check_value(value: Option<&str>, choice: Option<&Choice>) -> Result<(), TeamError> {
    let entry = choice.is_some_and(|c| c.entry.is_some());
    if value.is_some() == entry || value.is_some_and(|v| !value_ok(v.as_bytes())) {
        return Err(TeamError::not_allowed());
    }
    Ok(())
}

// An unconfirmed Once can start as late as the server admission cutoff.
// Keep the retry row for the whole allowed clock difference as well.
fn possible_expiry(latest: i64, deadline: Option<i64>) -> Result<u64, TeamError> {
    let until = deadline.unwrap_or_else(|| latest.saturating_add(3_600_000));
    let now = dure_backend_client::now_ms().map_err(|_| changed())?;
    if latest > now + 60_000 + MAX_CLOCK_SKEW_MS
        || until > now + 7 * 24 * 3_600_000 + MAX_CLOCK_SKEW_MS
    {
        return Err(TeamError::not_allowed());
    }
    u64::try_from(until.saturating_add(MAX_CLOCK_SKEW_MS)).map_err(|_| TeamError::not_allowed())
}

/// Only local words and the times of this exact card may be shown. Nothing
/// the server adds to its response becomes a label or a diagnostic.
fn shown(reply: &Value, seq: u64, stamp: &str) -> Result<Value, TeamError> {
    let bad = TeamError::host_error;
    if reply["schemaVersion"] == 1 && reply["refused"]["refused"] == "secret.no_room" {
        return Ok(json!({"binding":stamp,"ready":false,"cards":[],"noRoom":true}));
    }
    let now = moment(&reply["nowMs"])?;
    let ready = reply["ready"].as_bool().ok_or_else(bad)?;
    if reply["schemaVersion"] != 1 || reply.get("held").is_none() {
        return Err(bad());
    }
    let mut cards = Vec::new();
    let held = &reply["held"];
    if !held.is_null() {
        if ready {
            return Err(bad());
        }
        let card = held_card(held, seq)?;
        cards.push(card);
    }
    Ok(json!({"binding":stamp, "ready":ready, "cards":cards,"nowMs":now}))
}

fn moment(value: &Value) -> Result<i64, TeamError> {
    value
        .as_i64()
        .filter(|n| (1..=8_640_000_000_000_000).contains(n))
        .ok_or_else(TeamError::host_error)
}

fn held_card(held: &Value, seq: u64) -> Result<Value, TeamError> {
    let bad = TeamError::host_error;
    let time = |field: &str| moment(&held[field]);
    let state = held["state"].as_str().ok_or_else(bad)?;
    if held["seq"] != seq
        || !matches!(
            state,
            "held" | "time_up" | "taken_back" | "used" | "stopped"
        )
    {
        return Err(bad());
    }
    let mut card = json!({"seq": seq, "state": state, "givenAtMs": time("givenAtMs")?, "untilMs": time("untilMs")?});
    if held.get("endedAtMs").is_some() {
        card["endedAtMs"] = json!(time("endedAtMs")?);
    }
    Ok(card)
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::one_machine::tests::{both, home, server, FIRST};
    use super::*;
    use dure_backend_client::{pinned_keys_of, test_support::replace_catalog};

    fn card() -> Value {
        json!({"conversation":"dm", "agent":"agent-a", "seq":3, "message":"message-a",
            "name":"KEY", "folder":"/srv", "label":"Release key", "command":"./release"})
    }

    #[tokio::test]
    async fn an_old_profile_missing_proof_or_another_proved_key_never_dials() {
        let dir = home();
        let root = dir.path();
        let state = server(root, FIRST, &both());
        let mut request = json!({"card":card(),"action":{"inspect":{}}});
        let failed = async |body: &mut Value| {
            state
                .work_request_in(root, "remote", body)
                .await
                .unwrap_err()
                .because
        };
        assert_eq!(failed(&mut request).await, Some("server_update"));
        let catalog: Value =
            serde_json::from_slice(&std::fs::read(root.join("backend-profiles.json")).unwrap())
                .unwrap();
        let mut profile = catalog["profiles"][0].clone();
        profile["expected"]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!(SERVER_ONCE));
        replace_catalog(root, profile);
        assert_eq!(failed(&mut request).await, Some("secret_not_sent"));
        let selected = selected_profile(root, &state.config, Some("remote")).unwrap();
        let pins = pinned_keys_of(&selected).unwrap();
        let first = ProvenServer {
            selected: selected.clone(),
            key: pins[0].clone(),
        };
        let stamp = binding(&first, &ServerCard::deserialize(&card()).unwrap()).unwrap();
        state.proven.proved(&selected, &pins[1]);
        let mut give = json!({"binding":stamp, "card":card(), "action":{"give":{"submissionId":"first","latestStartMs":1,"value":"fixture-marker"}}});
        assert_eq!(failed(&mut give).await, Some("secret_not_sent"));
        state.proven.proved(&selected, &pins[0]);
        give["card"]["command"] = json!("other");
        assert_eq!(failed(&mut give).await, Some("secret_not_sent"));
        let mut saved = json!({"binding":stamp,"card":card(),"action":{"give":{"submissionId":"once","latestStartMs":1}},
            "choice":{"shown":"/project","entry":"one"}});
        assert_eq!(failed(&mut saved).await, Some("server_update"));
        assert!(!root.join("tried").exists());

        // The desktop distinguishes a changed host key from an unreachable
        // login and the usage exit of a gateway without this command.
        for (failure, reason) in [
            (
                "echo 'Host key verification failed.' >&2; exit 255",
                Some("secret_not_sent"),
            ),
            ("echo 'Permission denied (publickey).' >&2; exit 255", None),
            ("exit 255", None),
            ("exit 2", Some("server_update")),
            ("exit 1", None),
        ] {
            std::fs::write(root.join("ssh-fixture"), format!("#!/bin/sh\n{failure}\n")).unwrap();
            let mut inspect = json!({"card":card(), "action":{"inspect":{}}});
            assert_eq!(failed(&mut inspect).await, reason);
        }
    }

    #[test]
    fn the_reply_keeps_no_words_of_the_server() {
        let mut answer = json!({"schemaVersion":1,"nowMs":1,"ready":false,"held":{
            "seq":3,"state":"held","givenAtMs":1,"untilMs":2,"name":"foreign-marker"
        }, "extra":"foreign-marker"});
        let view = shown(&answer, 3, "bound").unwrap();
        assert!(!view.to_string().contains("foreign-marker"));
        assert!(shown(&answer, 4, "bound").is_err());
        answer["held"]["state"] = json!("unknown");
        assert!(shown(&answer, 3, "bound").is_err());
    }

    #[test]
    fn a_restart_keeps_the_login_but_a_new_key_or_account_never_does() {
        let dir = home();
        let root = dir.path();
        let state = server(root, FIRST, &both());
        let selected = selected_profile(root, &state.config, Some("remote")).unwrap();
        let pins = pinned_keys_of(&selected).unwrap();
        let mut proof = ProvenServer {
            selected,
            key: pins[0].clone(),
        };
        let saved = identity(&proof).unwrap();
        let stamp = binding(&proof, &card()).unwrap();
        proof.selected.profile.expected.generation = "another".into();
        assert_eq!(identity(&proof).unwrap(), saved);
        assert_ne!(binding(&proof, &card()).unwrap(), stamp);
        proof.key = pins[1].clone();
        assert_ne!(identity(&proof).unwrap(), saved);
        proof.key = pins[0].clone();
        let ProfileTransport::Ssh { user, .. } = &mut proof.selected.profile.transport else {
            panic!()
        };
        *user = "other".into();
        assert_ne!(identity(&proof).unwrap(), saved);
    }

    #[test]
    fn a_saved_choice_requires_the_same_project_and_has_no_typed_value() {
        let reply =
            json!({"ready":true,"agentName":"builder","project":"/repo","folder":"/elsewhere"});
        assert_eq!(recipient("/repo", &reply, "agentName").unwrap(), "builder");
        assert!(recipient("/elsewhere", &reply, "agentName").is_err());
        let choice = Choice {
            shown: "/repo".into(),
            entry: Some("one".into()),
            keep: None,
        };
        assert!(check_value(None, Some(&choice)).is_ok());
        assert!(check_value(Some("another"), Some(&choice)).is_err());
        assert!(check_value(None, None).is_err());
        let latest = dure_backend_client::now_ms().unwrap() + 60_000;
        assert_eq!(
            possible_expiry(latest, None).unwrap(),
            (latest + 3_600_000 + MAX_CLOCK_SKEW_MS) as u64
        );
        assert_eq!(
            possible_expiry(latest, Some(latest + 1)).unwrap(),
            (latest + 1 + MAX_CLOCK_SKEW_MS) as u64
        );
    }
}
