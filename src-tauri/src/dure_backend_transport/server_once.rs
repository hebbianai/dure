//! Desktop Work only. A form is bound to the proved login, backend generation
//! and the card checked there. Its binding stays on this computer.
use super::{app_root, DureBackendTransportState, ProvenServer};
use crate::team::commands::TeamError;
use dure_backend_client::{route_authority, selected_profile, server_once, SERVER_ONCE};
use dure_team::ask::{ServerAction, ServerCard};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    card: ServerCard,
    #[serde(borrow)]
    action: ServerAction<&'a str>,
    binding: Option<&'a str>,
}

fn changed() -> TeamError {
    // Refusal harm (access): a changed key can send the value to a different server under the same profile.
    TeamError::hosting("secret_not_sent")
}

fn binding(server: &ProvenServer, card: &ServerCard) -> Result<String, TeamError> {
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
        let request = Request::deserialize(&*body).map_err(|_| TeamError::not_allowed())?;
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
        let stamp = binding(&server, &request.card)?;
        if request.binding.is_some_and(|id| id != stamp)
            || request.binding.is_none() && !matches!(request.action, ServerAction::Inspect {})
        {
            return Err(changed());
        }
        if let ServerAction::Give { value, .. } = request.action {
            if !dure_hub_protocol::secret::value_ok(value.as_bytes()) {
                return Err(TeamError::not_allowed());
            }
        }
        let seq = request.card.seq;
        let fields = body.as_object_mut().ok_or_else(TeamError::not_allowed)?;
        fields.remove("binding");
        fields.insert(
            "generation".into(),
            json!(selected.profile.expected.generation),
        );
        fields.insert("schemaVersion".into(), json!(1));
        let current = || {
            selected_profile(root, &self.config, Some(profile))
                .is_ok_and(|now| selected.same_connection_identity(&now))
                && proof.borrow().get(profile).is_some_and(|live| {
                    live.key == server.key && selected.same_connection_identity(&live.selected)
                })
        };
        let reply = server_once(&selected, &self.config, &server.key, body, current)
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
        shown(&reply, seq, &stamp)
    }
}

/// Only local words and the times of this exact card may be shown. Nothing
/// the server adds to its response becomes a label or a diagnostic.
fn shown(reply: &Value, seq: u64, stamp: &str) -> Result<Value, TeamError> {
    let bad = TeamError::host_error;
    if reply["schemaVersion"] == 1 && reply["refused"]["refused"] == "secret.no_room" {
        return Ok(json!({"binding":stamp,"ready":false,"cards":[],"noRoom":true}));
    }
    let now = reply["nowMs"]
        .as_i64()
        .filter(|time| (1..=8_640_000_000_000_000).contains(time))
        .ok_or_else(bad)?;
    let ready = reply["ready"].as_bool().ok_or_else(bad)?;
    if reply["schemaVersion"] != 1 || reply.get("held").is_none() {
        return Err(bad());
    }
    let mut cards = Vec::new();
    let held = &reply["held"];
    if !held.is_null() {
        let time = |field: &str| {
            held[field]
                .as_i64()
                .filter(|t| (1..=8_640_000_000_000_000).contains(t))
                .ok_or_else(bad)
        };
        let state = held["state"].as_str().ok_or_else(bad)?;
        if ready
            || held["seq"] != seq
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
        cards.push(card);
    }
    Ok(json!({"binding":stamp, "ready":ready, "cards":cards,"nowMs":now}))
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
}
