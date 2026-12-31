//! Giving ahead uses the same checked login as answering a card. Only
//! the native side can attach a saved ID or ask to revoke one.
use super::*;
use dure_team::id::{AgentRef, ClientId, ResourceId};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    conversation: ResourceId,
    agent_id: AgentRef,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Give<'a> {
    target: Target,
    label: &'a str,
    value: Option<&'a str>,
    deadline_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Card {
    conversation: ResourceId,
    seq: u64,
    until: Option<bool>,
}

impl Endpoint<'_> {
    pub(super) async fn offer(&self, body: &mut Value, form: Form<'_>) -> Result<Value, TeamError> {
        let bad = TeamError::not_allowed;
        if !self.keeps() {
            return Err(TeamError::hosting("server_update"));
        }
        let len = body.as_object().ok_or_else(bad)?.len();
        if body["schemaVersion"] != 1 {
            return Err(bad());
        }
        if len == 4 && body.get("sendFirst").is_some() {
            return self.send_first(body, form).await;
        }
        if len != 2 || form.choice.is_some() {
            return Err(bad());
        }
        if let Some(check) = body.get("checkOffer") {
            if check.as_object().map(|fields| fields.len()) != Some(2) {
                return Err(bad());
            }
            let target = Target::deserialize(&check["target"]).map_err(|_| bad())?;
            ClientId::deserialize(&check["submissionId"]).map_err(|_| bad())?;
            let stamp = binding(&self.server, &(&target, form.project.ok_or_else(changed)?))?;
            if form.binding != Some(&stamp) {
                return Err(changed());
            }
            let reply = self.ask(body).await?;
            let seq = reply.get("seq").ok_or_else(TeamError::host_error)?;
            if !seq.is_null() && !seq.as_u64().is_some_and(|n| n > 0) {
                return Err(TeamError::host_error());
            }
            return Ok(json!({"schemaVersion":1,"nowMs":moment(&reply["nowMs"])?,"seq":seq}));
        }
        if let Some(preview) = body.get("preview") {
            let target = Target::deserialize(preview).map_err(|_| bad())?;
            let project = form.project.ok_or_else(changed)?;
            let stamp = binding(&self.server, &(&target, project))?;
            let reply = self.ask(body).await?;
            if let Some(reason) = refusal(&reply) {
                return Ok(reason);
            }
            let agent = recipient(project, &reply, "agent")?;
            let now = moment(&reply["nowMs"])?;
            let mut view =
                json!({"schemaVersion":1,"binding":stamp,"ready":true,"agent":agent,"nowMs":now});
            self.choices(&mut view, Some(project), &reply).await;
            return Ok(view);
        }
        let take = body.get("takeBack").is_some();
        let card =
            Card::deserialize(&body[if take { "takeBack" } else { "offer" }]).map_err(|_| bad())?;
        let stamp = binding(&self.server, &(&card.conversation, card.seq))?;
        if take {
            if card.until.is_some() || form.binding != Some(&stamp) {
                return Err(changed());
            }
            let reply = self.ask(body).await?;
            return Ok(json!({"schemaVersion":1,"takenBack":reply["takenBack"]==true}));
        }
        read_offer(&self.ask(body).await?, card.seq, &stamp)
    }

    async fn send_first(&self, body: &mut Value, form: Form<'_>) -> Result<Value, TeamError> {
        let bad = TeamError::not_allowed;
        let give = Give::deserialize(&body["sendFirst"]).map_err(|_| bad())?;
        let submission = ClientId::deserialize(&body["submissionId"]).map_err(|_| bad())?;
        let latest = body["latestStartMs"].as_i64().ok_or_else(bad)?;
        let project = form.project.ok_or_else(changed)?;
        let stamp = binding(&self.server, &(&give.target, project))?;
        if form.binding != Some(&stamp) || !label_ok(give.label) {
            return Err(changed());
        }
        check_value(give.value, form.choice.as_ref())?;
        let until = possible_expiry(latest, give.deadline_ms)?;
        let preview = self.ask(&mut json!({"preview":give.target})).await?;
        if let Some(reason) = refusal(&preview) {
            return Ok(reason);
        }
        let agent = recipient(project, &preview, "agent")?;
        let send = |mut sent: Wiped| async move {
            let reply = self.ask(&mut sent.0).await?;
            if let Some(reason) = refusal(&reply) {
                return Ok(reason);
            }
            let key = if reply.get("accepted").is_some() {
                "accepted"
            } else {
                "unconfirmed"
            };
            let card = &reply[key];
            let seq = card["seq"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or_else(TeamError::host_error)?;
            if card["conversation"] != give.target.conversation.as_str()
                || (key == "accepted" && card["submissionId"] != submission.as_str())
            {
                return Err(TeamError::host_error());
            }
            Ok(
                json!({"schemaVersion":1,(key):{"conversation":give.target.conversation,"seq":seq,"submissionId":submission}}),
            )
        };
        let mut sent = Wiped::new(body.take());
        if let Some(choice) = form.choice {
            kept_values::give(
                self.state,
                identity(&self.server)?,
                (project.to_owned(), agent),
                choice,
                sent,
                until,
                send,
            )
            .await
        } else {
            sent.0["kept"] = json!({"project":project});
            send(sent).await
        }
    }
}

fn refusal(reply: &Value) -> Option<Value> {
    let reason = reply["refused"]["refused"].as_str()?;
    let name = reason.strip_prefix("secret.")?;
    let _: dure_hub_protocol::secret::Refusal = serde_json::from_value(json!(name)).ok()?;
    Some(json!({"schemaVersion":1,"refused":{"refused":reason}}))
}

// Rebuild only the fields a Work offer can show. No arbitrary server
// diagnostics, extra fields or control characters reach the window.
fn read_offer(reply: &Value, seq: u64, stamp: &str) -> Result<Value, TeamError> {
    let bad = TeamError::host_error;
    let offer = &reply["offer"];
    let label = offer["label"]
        .as_str()
        .filter(|s| label_ok(s))
        .ok_or_else(bad)?;
    let mut safe = json!({"label":dure_team::redact::redact(label).text});
    match offer["source"].as_str() {
        Some("computer") => safe["source"] = json!("computer"),
        Some("phone") => {
            let name = offer["phoneName"]
                .as_str()
                .filter(|s| agent_ok(s))
                .ok_or_else(bad)?;
            safe["source"] = json!("phone");
            safe["phoneName"] = json!(dure_team::redact::redact(name).text);
        }
        _ => return Err(bad()),
    }
    let command = |value: &Value| {
        let text = value
            .as_str()
            .filter(|s| command_ok("KEY", s, "/"))
            .ok_or_else(bad)?;
        Ok::<_, TeamError>(dure_team::redact::redact(text).text)
    };
    let timed = offer.get("uses").is_some();
    if timed {
        let uses = offer["uses"].as_array().ok_or_else(bad)?;
        let mut history = Vec::new();
        for item in uses {
            history
                .push(json!({"atMs":moment(&item["atMs"])?,"command":command(&item["command"])?}));
        }
        safe["uses"] = Value::Array(history);
        safe["earlier"] = json!(offer["earlier"].as_u64().ok_or_else(bad)?);
    } else if !offer["command"].is_null() {
        safe["command"] = json!(command(&offer["command"])?);
    }
    let cards = reply["cards"]
        .as_array()
        .filter(|list| list.len() <= 1)
        .ok_or_else(bad)?;
    let mut held = Vec::new();
    if let Some(card) = cards.first() {
        let mut read = held_card(card, seq)?;
        if timed {
            if card["timed"] != true {
                return Err(bad());
            }
            read["timed"] = json!(true);
        }
        held.push(read);
    }
    Ok(
        json!({"schemaVersion":1,"nowMs":moment(&reply["nowMs"])?,"offer":safe,"cards":held,"binding":stamp}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_offer_keeps_only_its_own_status_and_checked_history() {
        let mut reply = json!({"nowMs":2,"offer":{"label":"Deploy","source":"computer","uses":[{"atMs":2,"command":"publish","extra":"marker"}],"earlier":0,"extra":"marker"},
            "cards":[{"seq":4,"givenAtMs":1,"untilMs":3,"timed":true,"state":"held","extra":"marker"}]});
        let view = read_offer(&reply, 4, "bound").unwrap();
        assert_eq!(view["nowMs"], 2);
        assert_eq!(view["binding"], "bound");
        assert_eq!(view["offer"]["uses"][0]["command"], "publish");
        assert_eq!(view["cards"][0]["timed"], true);
        assert!(!view.to_string().contains("marker"));
        assert!(read_offer(&reply, 5, "bound").is_err());
        reply["offer"]["label"] = json!("a\nb");
        assert!(read_offer(&reply, 4, "bound").is_err());
    }
}
