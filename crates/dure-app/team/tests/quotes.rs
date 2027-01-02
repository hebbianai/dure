//! Verifiable single-message quotes (#5695): minting requires reading the
//! source conversation; resolving returns only the verified person-authored
//! message (and any question it directly settled), without granting access to
//! the rest of the conversation. In a team space it also identifies which
//! person spoke.

mod support;

use dure_team::ask::{Answers, AskAnswer, AskOption, AskResponse, Question};
use dure_team::conversation::{
    ConversationKind, Delivery, DeliveryState, PersonOrigin, Sender, Visibility,
};
use dure_team::file::Received;
use dure_team::host::feature::{EVERY, PERSONAL_FEATURES};
use dure_team::host::{Acting, Answer, AskTo, Caller, Change, Command, Query, Refusal, Reply};
use dure_team::id::{
    ClientId, DeliveryId, DeviceId, PrincipalId, PrincipalKind, QuoteId, ResourceId,
};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, DenyReason, Policy, PolicyFacts};
use dure_team::principal::{DeviceFacts, OrganizationKind, Standing};
use support::member::Team;
use support::world::{NOW, agent, conversation, home, org};

struct Personal {
    policy: Policy,
    host: MemoryHost,
    mina: PrincipalId,
    lead: PrincipalId,
    worker: PrincipalId,
    lead_dm: ResourceId,
    sent: u64,
}

fn local(person: &PrincipalId) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home("home-mina")),
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    }
}

fn personal() -> Personal {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org("org-mina")).with_features(PERSONAL_FEATURES);
    let founded = host
        .found_personal(&policy, NOW, "Personal")
        .expect("founded");
    let mina = founded.person;
    let register = |host: &mut MemoryHost, name: &str| {
        let cmd = Command::RegisterAgent {
            agent: agent(name),
            managers: Vec::new(),
        };
        let Ok(Reply::Agent { principal }) = host.run(&policy, &local(&mina), &cmd) else {
            panic!("agent {name} registered");
        };
        principal
    };
    let lead = register(&mut host, "lead");
    let worker = register(&mut host, "worker");
    let lead_dm = conversation("dm-lead");
    let open = Command::OpenDm {
        with: lead.clone(),
        via: None,
    };
    assert_eq!(
        host.run_naming(&policy, &local(&mina), &open, &lead_dm),
        Ok(Reply::Conversation {
            id: lead_dm.clone(),
        })
    );
    Personal {
        policy,
        host,
        mina,
        lead,
        worker,
        lead_dm,
        sent: 0,
    }
}

fn permission_choice() -> Question {
    let option = |id: &str, label: &str| AskOption {
        id: id.to_string(),
        label: label.to_string(),
        description_markdown: None,
    };
    Question {
        response: Some(AskResponse::Select {
            options: vec![option("1", "Approve"), option("2", "Deny")],
            min_selections: 1,
            max_selections: 1,
        }),
        permission: true,
        ..Question::default()
    }
}

impl Personal {
    fn person(&self) -> Caller {
        local(&self.mina)
    }

    fn as_agent(&self, principal: &PrincipalId) -> Caller {
        Caller {
            acting: Some(Acting {
                agent: principal.clone(),
                for_delivery: None,
            }),
            ..local(&self.mina)
        }
    }

    fn post(&mut self, caller: &Caller, body: &str, edit: impl FnOnce(&mut Command)) -> u64 {
        let origin = caller.acting.is_none().then_some(PersonOrigin::App);
        self.post_with_origin(caller, body, origin, edit)
    }

    fn post_with_origin(
        &mut self,
        caller: &Caller,
        body: &str,
        origin: Option<PersonOrigin>,
        edit: impl FnOnce(&mut Command),
    ) -> u64 {
        self.sent += 1;
        let mut command = Command::Post {
            conversation: self.lead_dm.clone(),
            thread: None,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("c-{}", self.sent)).expect("client id"),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        };
        edit(&mut command);
        let reply = match origin {
            Some(origin) => self
                .host
                .run_from_person(&self.policy, caller, &command, origin),
            None => self.host.run(&self.policy, caller, &command),
        };
        let Ok(Reply::Posted { seq, .. }) = reply else {
            panic!("posted: {reply:?}");
        };
        seq
    }

    fn quote(&mut self, caller: &Caller, seq: u64) -> Result<QuoteId, Refusal> {
        let command = Command::Quote {
            conversation: self.lead_dm.clone(),
            seq,
        };
        match self.host.run(&self.policy, caller, &command)? {
            Reply::Quoted { id } => Ok(id),
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    fn resolve(
        &self,
        caller: &Caller,
        id: &QuoteId,
    ) -> Result<dure_team::quote::ResolvedQuote, Refusal> {
        let query = Query::Quote { id: id.clone() };
        match self.host.ask(&self.policy, caller, &query)? {
            Answer::Quote(resolved) => Ok(*resolved),
            other => panic!("unexpected answer: {other:?}"),
        }
    }
}

#[test]
fn another_agent_verifies_a_persons_message_without_access_to_the_rest_of_the_dm() {
    let mut ws = personal();
    let person = ws.person();
    let lead = ws.as_agent(&ws.lead);
    let worker = ws.as_agent(&ws.worker);

    let secret_msg = ws.post(&person, "Private note not to share.", |_| {});
    let approved_msg = ws.post(
        &person,
        "Yes, deploy staging and let worker run it.",
        |_| {},
    );
    let agent_msg = ws.post(&lead, "Got it, relaying to worker.", |_| {});

    // Worker cannot read lead's DM or mint quotes from it.
    assert_eq!(
        ws.host.ask(
            &ws.policy,
            &worker,
            &Query::Messages {
                conversation: ws.lead_dm.clone(),
                range: dure_team::conversation::Range::Latest,
                limit: 20,
            }
        ),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(
        ws.quote(&worker, approved_msg),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // Lead cannot quote its own non-question message.
    assert_eq!(
        ws.quote(&lead, agent_msg),
        Err(Refusal::InvalidQuote("not_a_person".into()))
    );

    // Lead mints a quote of the person's message; repeating returns the same id.
    let quote_id = ws.quote(&lead, approved_msg).expect("quote minted");
    assert_eq!(ws.quote(&lead, approved_msg), Ok(quote_id.clone()));
    assert!(quote_id.as_str().starts_with("quo-"));

    // Worker resolves the single quoted message without reading lead's DM.
    let resolved = ws.resolve(&worker, &quote_id).expect("quote resolved");
    assert_eq!(resolved.id, quote_id);
    assert_eq!(resolved.author.principal, ws.mina);
    assert!(resolved.author.kind.is(PrincipalKind::PERSON));
    assert_eq!(resolved.author.handle, None);
    assert_eq!(resolved.author.display_name, None);
    assert!(!resolved.author.signed);
    assert_eq!(resolved.body, "Yes, deploy staging and let worker run it.");
    assert_eq!(resolved.created_at_ms, NOW);
    assert_eq!(resolved.edited_at_ms, None);
    assert_eq!(resolved.place.organization_kind, OrganizationKind::Personal);
    assert_eq!(resolved.place.conversation_kind, ConversationKind::Dm);
    assert_eq!(resolved.place.with_agent, Some(agent("lead")));
    assert_eq!(resolved.question, None);

    // Worker still cannot read secret_msg or any other message in lead's DM.
    assert_eq!(
        ws.quote(&worker, secret_msg),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(
        ws.resolve(
            &worker,
            &QuoteId::new("quo-00000000000000000000000000000000").expect("id")
        ),
        Err(Refusal::UnknownQuote)
    );
}

#[test]
fn answered_permission_question_resolves_paired_question_and_answer_from_either_seq() {
    let mut ws = personal();
    let person = ws.person();
    let lead = ws.as_agent(&ws.lead);
    let worker = ws.as_agent(&ws.worker);

    let q_seq = ws.post(&lead, "May we deploy v2 to staging?", |cmd| {
        if let Command::Post { ask, .. } = cmd {
            *ask = Some(Box::new(permission_choice()));
        }
    });
    // Cannot quote before the person answers.
    assert_eq!(
        ws.quote(&lead, q_seq),
        Err(Refusal::InvalidQuote("not_answered".into()))
    );

    let a_seq = ws.post(&person, "", |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: q_seq,
                value: Some(AskAnswer::Select {
                    option_ids: vec!["1".to_string()],
                }),
            }));
        }
    });

    // Quoting either the question or the person's answer yields the same quote id.
    let from_question = ws.quote(&lead, q_seq).expect("quoted via question");
    let from_answer = ws.quote(&lead, a_seq).expect("quoted via answer");
    assert_eq!(from_question, from_answer);

    let resolved = ws.resolve(&worker, &from_question).expect("resolved");
    assert_eq!(resolved.body, "Approve");
    assert!(resolved.author.kind.is(PrincipalKind::PERSON));
    let question = resolved.question.expect("paired question");
    assert!(question.permission);
    assert_eq!(question.body, "May we deploy v2 to staging?");
    assert_eq!(question.asked_by, ws.lead);
    assert_eq!(question.asked_by_agent, Some(agent("lead")));
    assert_eq!(
        question.answer,
        Some(AskAnswer::Select {
            option_ids: vec!["1".to_string()]
        })
    );
}

#[test]
fn agent_cannot_forge_a_permission_answer_with_set_ask_or_orphaned_deleted_question() {
    let mut ws = personal();
    let person = ws.person();
    let lead = ws.as_agent(&ws.lead);
    let worker = ws.as_agent(&ws.worker);

    // Two open questions so a bare person reply doesn't automatically answer either.
    let q1 = ws.post(&lead, "Delete production database?", |cmd| {
        if let Command::Post { ask, .. } = cmd {
            *ask = Some(Box::new(permission_choice()));
        }
    });
    let _q2 = ws.post(&lead, "Use blue button?", |cmd| {
        if let Command::Post { ask, .. } = cmd {
            *ask = Some(Box::new(permission_choice()));
        }
    });
    let bare_yes = ws.post(&person, "Yes", |_| {});

    // Lead retroactively marks q1 answered by `bare_yes`.
    assert_eq!(
        ws.host.run(
            &ws.policy,
            &lead,
            &Command::SetAsk {
                conversation: ws.lead_dm.clone(),
                seq: q1,
                to: AskTo::Answered { by: bare_yes },
            }
        ),
        Ok(Reply::Done)
    );
    // Quoting q1 is refused because the person never directly answered q1.
    assert_eq!(
        ws.quote(&lead, q1),
        Err(Refusal::InvalidQuote("not_answered_directly".into()))
    );
    // Quoting `bare_yes` still works as a plain message with NO paired permission question.
    let plain_id = ws.quote(&lead, bare_yes).expect("plain message quoted");
    let plain = ws.resolve(&worker, &plain_id).expect("resolved");
    assert_eq!(plain.body, "Yes");
    assert_eq!(plain.question, None);

    // Deleting a question invalidates quoting its card answer (cannot misrepresent "Approve").
    let q3 = ws.post(&lead, "Delete temp cache?", |cmd| {
        if let Command::Post { ask, .. } = cmd {
            *ask = Some(Box::new(permission_choice()));
        }
    });
    let a3 = ws.post(&person, "", |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: q3,
                value: Some(AskAnswer::Select {
                    option_ids: vec!["1".to_string()],
                }),
            }));
        }
    });
    let q3_quote = ws.quote(&lead, a3).expect("quoted before delete");
    assert_eq!(
        ws.host.run(
            &ws.policy,
            &lead,
            &Command::Delete {
                conversation: ws.lead_dm.clone(),
                seq: q3,
                signed: None,
            }
        ),
        Ok(Reply::Done)
    );
    assert_eq!(
        ws.resolve(&worker, &q3_quote),
        Err(Refusal::InvalidQuote("question_deleted".into()))
    );
}

#[test]
fn live_edits_and_deletions_are_reflected_when_resolving_a_quote() {
    let mut ws = personal();
    let person = ws.person();
    let lead = ws.as_agent(&ws.lead);
    let worker = ws.as_agent(&ws.worker);

    let seq = ws.post(&person, "Deploy to staging.", |_| {});
    let id = ws.quote(&lead, seq).expect("quoted");

    // Verified edit (e.g. from paired phone) updates live resolved text and keeps it quotable.
    let edit_caller = Caller {
        context: Context {
            now_ms: NOW + 5_000,
            ..person.context.clone()
        },
        ..person.clone()
    };
    assert_eq!(
        ws.host.run_from_person(
            &ws.policy,
            &edit_caller,
            &Command::Edit {
                conversation: ws.lead_dm.clone(),
                seq,
                body: "Hold off on staging.".to_string(),
                signed: None,
            },
            PersonOrigin::Phone,
        ),
        Ok(Reply::Done)
    );
    let updated = ws.resolve(&worker, &id).expect("resolved after edit");
    assert_eq!(updated.body, "Hold off on staging.");
    assert_eq!(updated.edited_at_ms, Some(NOW + 5_000));
    assert_eq!(updated.author.origin, Some(PersonOrigin::Phone));

    // An unverified edit (counting as the person, without verified app/phone
    // connection) clears the origin so forged edits can never be quoted.
    assert_eq!(
        ws.host.run(
            &ws.policy,
            &edit_caller,
            &Command::Edit {
                conversation: ws.lead_dm.clone(),
                seq,
                body: "Deploy everything now.".to_string(),
                signed: None,
            }
        ),
        Ok(Reply::Done)
    );
    assert_eq!(
        ws.resolve(&worker, &id),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );
    assert_eq!(
        ws.quote(&lead, seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );

    // Deleting the message prevents resolving retracted words.
    assert_eq!(
        ws.host.run(
            &ws.policy,
            &person,
            &Command::Delete {
                conversation: ws.lead_dm.clone(),
                seq,
                signed: None,
            }
        ),
        Ok(Reply::Done)
    );
    assert_eq!(
        ws.resolve(&worker, &id),
        Err(Refusal::InvalidQuote("deleted".into()))
    );
}

#[test]
fn team_space_quote_is_disabled_by_default_and_hides_private_channel_when_enabled() {
    let mut team = Team::founded("mina");
    team.without_hurry();
    team.add("theo", "organization.member");
    team.add("sam", "organization.member");

    // Team spaces do not offer messages.quote.v1 by default (#1286).
    let missing_quote = Refusal::FeatureMissing {
        feature: "messages.quote.v1".to_string(),
    };
    assert_eq!(
        team.run(
            "mina",
            &Command::Quote {
                conversation: conversation("any"),
                seq: 1,
            },
        ),
        Err(missing_quote.clone())
    );
    assert_eq!(
        team.ask(
            "mina",
            &Query::Quote {
                id: QuoteId::new("quo-00000000000000000000000000000000").expect("id"),
            },
        ),
        Err(missing_quote)
    );

    // Keep the underlying team-space attribution and private-channel redaction
    // behavior verified when a host explicitly enables EVERY feature.
    team.host = team.host.with_features(EVERY);

    // Private channel for mina and theo (sam is NOT in it).
    let secret = conversation("secret-ops");
    let create_private = Command::CreateChannel {
        name: "secret-ops".to_string(),
        visibility: Visibility::Private,
        client_id: ClientId::new("c-priv").expect("id"),
    };
    assert_eq!(
        team.host.run_naming(
            &team.policy,
            &team.caller("mina", Attested::Present),
            &create_private,
            &secret
        ),
        Ok(Reply::Conversation { id: secret.clone() })
    );
    assert_eq!(
        team.run(
            "mina",
            &Command::AddMember {
                conversation: secret.clone(),
                person: team.id("theo"),
            }
        ),
        Ok(Reply::Done)
    );

    // Open channel everyone can see.
    let releases = conversation("releases");
    let create_open = Command::CreateChannel {
        name: "releases".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-open").expect("id"),
    };
    assert_eq!(
        team.host.run_naming(
            &team.policy,
            &team.caller("mina", Attested::Present),
            &create_open,
            &releases
        ),
        Ok(Reply::Conversation {
            id: releases.clone()
        })
    );

    let channel_post = |conv: &ResourceId, cid: &str, body: &str| Command::Post {
        conversation: conv.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(cid).expect("id"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };

    // Mina posts in private channel; theo quotes it for sam.
    let Ok(Reply::Posted { seq: priv_seq, .. }) = team.run(
        "mina",
        &channel_post(&secret, "c-p1", "Approved for production rollout."),
    ) else {
        panic!("mina posted");
    };
    let Ok(Reply::Quoted { id: priv_quote }) = team.run(
        "theo",
        &Command::Quote {
            conversation: secret.clone(),
            seq: priv_seq,
        },
    ) else {
        panic!("theo minted quote");
    };

    // Sam cannot read secret-ops directly, nor mint quotes from it.
    assert_eq!(
        team.run(
            "sam",
            &Command::Quote {
                conversation: secret.clone(),
                seq: priv_seq,
            }
        ),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );

    // Sam resolves the quote and sees WHICH person spoke (mina), signed, without leaking private channel name.
    let Ok(Answer::Quote(resolved)) = team.ask(
        "sam",
        &Query::Quote {
            id: priv_quote.clone(),
        },
    ) else {
        panic!("sam resolved quote");
    };
    assert_eq!(resolved.body, "Approved for production rollout.");
    assert_eq!(resolved.author.principal, team.id("mina"));
    assert_eq!(
        resolved.author.handle.as_ref().map(|h| h.as_str()),
        Some("mina")
    );
    assert_eq!(resolved.author.display_name.as_deref(), Some("mina"));
    assert_eq!(
        resolved.author.role.as_ref().map(|r| r.as_str()),
        Some("organization.owner")
    );
    assert_eq!(resolved.author.standing, Some(Standing::Active));
    assert!(resolved.author.signed);
    assert_eq!(resolved.place.organization_kind, OrganizationKind::Team);
    assert_eq!(resolved.place.conversation_kind, ConversationKind::Channel);
    assert_eq!(resolved.place.channel_name, None);

    // Open channel includes its channel name; theo joins before posting.
    assert_eq!(
        team.run(
            "theo",
            &Command::Join {
                conversation: releases.clone(),
            }
        ),
        Ok(Reply::Done)
    );
    let Ok(Reply::Posted { seq: open_seq, .. }) = team.run(
        "theo",
        &channel_post(&releases, "c-o1", "Tagging v1.2 now."),
    ) else {
        panic!("theo posted");
    };
    let Ok(Reply::Quoted { id: open_quote }) = team.run(
        "theo",
        &Command::Quote {
            conversation: releases,
            seq: open_seq,
        },
    ) else {
        panic!("theo quoted open");
    };
    let Ok(Answer::Quote(open_resolved)) = team.ask(
        "sam",
        &Query::Quote {
            id: open_quote.clone(),
        },
    ) else {
        panic!("sam resolved open quote");
    };
    assert_eq!(open_resolved.author.principal, team.id("theo"));
    assert_eq!(
        open_resolved.author.handle.as_ref().map(|h| h.as_str()),
        Some("theo")
    );
    assert_eq!(
        open_resolved.author.role.as_ref().map(|r| r.as_str()),
        Some("organization.member")
    );
    assert_eq!(
        open_resolved.place.channel_name.as_deref(),
        Some("releases")
    );

    // If the author (theo) later leaves/is removed, the quote still resolves
    // with `standing: Removed` so receivers know they are a former member.
    let remove_theo = team.removal("mina", "theo");
    assert_eq!(team.run("mina", &remove_theo), Ok(Reply::Done));
    let Ok(Answer::Quote(former)) = team.ask("sam", &Query::Quote { id: open_quote }) else {
        panic!("sam resolved quote from former member");
    };
    assert_eq!(former.author.standing, Some(Standing::Removed));

    // Once sam is removed from the organization, sam can no longer resolve the quote.
    let remove_sam = team.removal("mina", "sam");
    assert_eq!(team.run("mina", &remove_sam), Ok(Reply::Done));
    assert!(matches!(
        team.ask(
            "sam",
            &Query::Quote {
                id: priv_quote.clone()
            }
        ),
        Err(Refusal::Revoked { .. })
    ));

    // B1: an unknown non-member principal cannot resolve quotes.
    let outsider = Caller {
        principal: PrincipalId::new("prn-outsider").expect("id"),
        device: None,
        home: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    };
    assert_eq!(
        team.host.ask(
            &team.policy,
            &outsider,
            &Query::Quote {
                id: priv_quote.clone()
            }
        ),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );

    // B1: an active member calling from a revoked or expired device cannot
    // resolve quotes in a team space.
    let mut mina_caller = team.caller("mina", Attested::No);
    let revoked_device = DeviceId::new("dev-mina-revoked").expect("id");
    let live_device = mina_caller.device.clone().expect("mina device");
    let mut revoked_facts = team
        .host
        .policy_facts()
        .device(&live_device)
        .expect("mina device facts");
    revoked_facts.standing = Standing::Removed;
    team.host
        .policy_facts()
        .add_device(revoked_device.clone(), revoked_facts.clone());
    mina_caller.device = Some(revoked_device);
    assert_eq!(
        team.host.ask(
            &team.policy,
            &mina_caller,
            &Query::Quote {
                id: priv_quote.clone()
            }
        ),
        Err(Refusal::Denied(DenyReason::Device))
    );

    let expired_device = DeviceId::new("dev-mina-expired").expect("id");
    let expired_facts = DeviceFacts {
        standing: Standing::Active,
        expires_at_ms: Some(NOW),
        ..revoked_facts
    };
    team.host
        .policy_facts()
        .add_device(expired_device.clone(), expired_facts);
    mina_caller.device = Some(expired_device);
    assert_eq!(
        team.host
            .ask(&team.policy, &mina_caller, &Query::Quote { id: priv_quote }),
        Err(Refusal::Denied(DenyReason::Device))
    );
}

#[test]
fn quote_resolution_enforces_standing_and_expiry_for_principals_agents_and_managers() {
    let mut world = personal();
    let seq = world.post(&world.person(), "Deploy to staging.", |_| {});
    let quote_id = world
        .quote(&world.as_agent(&world.lead), seq)
        .expect("lead minted quote");

    // Unknown principal cannot resolve in a personal workspace.
    let stranger = Caller {
        principal: PrincipalId::new("prn-stranger").expect("id"),
        device: None,
        home: Some(home("home-mina")),
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    };
    assert_eq!(
        world.host.ask(
            &world.policy,
            &stranger,
            &Query::Quote {
                id: quote_id.clone()
            }
        ),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );

    // Removed agent cannot resolve.
    let mut worker_facts = world
        .host
        .policy_facts()
        .principal(&world.worker)
        .expect("worker facts");
    worker_facts.standing = Standing::Removed;
    world
        .host
        .policy_facts()
        .add_principal(world.worker.clone(), worker_facts.clone());
    assert_eq!(
        world.resolve(&world.as_agent(&world.worker), &quote_id),
        Err(Refusal::Denied(DenyReason::Standing))
    );

    // Expired agent cannot resolve.
    worker_facts.standing = Standing::Active;
    worker_facts.expires_at_ms = Some(NOW);
    world
        .host
        .policy_facts()
        .add_principal(world.worker.clone(), worker_facts.clone());
    assert_eq!(
        world.resolve(&world.as_agent(&world.worker), &quote_id),
        Err(Refusal::Denied(DenyReason::Standing))
    );

    // Restore worker, give it a manager, and remove the manager: ManagerCeiling denies resolution.
    worker_facts.expires_at_ms = None;
    world
        .host
        .policy_facts()
        .add_principal(world.worker.clone(), worker_facts);
    let set_mgr = Command::SetManagers {
        agent: world.worker.clone(),
        managers: vec![world.lead.clone()],
    };
    assert_eq!(
        world.host.run(&world.policy, &world.person(), &set_mgr),
        Ok(Reply::Done)
    );
    assert!(
        world
            .resolve(&world.as_agent(&world.worker), &quote_id)
            .is_ok()
    );

    let mut lead_facts = world
        .host
        .policy_facts()
        .principal(&world.lead)
        .expect("lead facts");
    lead_facts.standing = Standing::Removed;
    world
        .host
        .policy_facts()
        .add_principal(world.lead.clone(), lead_facts.clone());
    assert_eq!(
        world.resolve(&world.as_agent(&world.worker), &quote_id),
        Err(Refusal::Denied(DenyReason::ManagerCeiling))
    );

    // Restore lead as active manager, then run worker on behalf of an
    // unauthorized requester (`for_delivery`): Requester denies resolution.
    lead_facts.standing = Standing::Active;
    world
        .host
        .policy_facts()
        .add_principal(world.lead.clone(), lead_facts);
    let delivery_id = DeliveryId::new("dlv-outsider").expect("id");
    let outsider_id = PrincipalId::new("prn-outsider").expect("id");
    world.host.apply(vec![Change::AddDelivery(Delivery {
        id: delivery_id.clone(),
        home: home("home-mina"),
        agent: agent("worker"),
        principal: world.worker.clone(),
        conversation: world.lead_dm.clone(),
        seq,
        thread: seq,
        sender: Sender {
            author: outsider_id.clone(),
            kind: PrincipalKind::new(PrincipalKind::PERSON).expect("kind"),
            requester: outsider_id,
            through: Vec::new(),
        },
        update: None,
        body: String::new(),
        state: DeliveryState::Taken,
        created_at_ms: NOW,
    })]);
    let worker_for_outsider = Caller {
        acting: Some(Acting {
            agent: world.worker.clone(),
            for_delivery: Some(delivery_id),
        }),
        ..local(&world.mina)
    };
    assert_eq!(
        world.resolve(&worker_for_outsider, &quote_id),
        Err(Refusal::Denied(DenyReason::Requester))
    );
}

#[test]
fn word_answered_question_cannot_be_stripped_by_deleting_or_reopening_the_question() {
    let mut world = personal();

    // Case 1: agent deletes its word-answered question after the person says "Yes, go ahead".
    let q_delete = world.post(
        &world.as_agent(&world.lead),
        "May I run prettier on README.md?",
        |cmd| {
            if let Command::Post { ask, .. } = cmd {
                *ask = Some(Box::new(Question::default()));
            }
        },
    );
    let a_delete = world.post(&world.person(), "Yes, go ahead", |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: q_delete,
                value: None,
            }));
        }
    });
    let quote_before = world
        .quote(&world.as_agent(&world.lead), a_delete)
        .expect("quoted before delete");
    let resolved_before = world
        .resolve(&world.as_agent(&world.worker), &quote_before)
        .expect("resolved before delete");
    assert_eq!(
        resolved_before.question.as_ref().map(|q| q.body.as_str()),
        Some("May I run prettier on README.md?")
    );

    let delete_q = Command::Delete {
        conversation: world.lead_dm.clone(),
        seq: q_delete,
        signed: None,
    };
    assert_eq!(
        world
            .host
            .run(&world.policy, &world.as_agent(&world.lead), &delete_q),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.resolve(&world.as_agent(&world.worker), &quote_before),
        Err(Refusal::InvalidQuote("question_deleted".into()))
    );
    assert_eq!(
        world.quote(&world.as_agent(&world.lead), a_delete),
        Err(Refusal::InvalidQuote("question_deleted".into()))
    );

    // Case 2: agent reopens/withdraws its word-answered question via SetAsk.
    let q_reopen = world.post(
        &world.as_agent(&world.lead),
        "May I reformat docs/notes.md?",
        |cmd| {
            if let Command::Post { ask, .. } = cmd {
                *ask = Some(Box::new(Question::default()));
            }
        },
    );
    let a_reopen = world.post(&world.person(), "Sure, go for it", |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: q_reopen,
                value: None,
            }));
        }
    });
    let quote_reopen = world
        .quote(&world.as_agent(&world.lead), a_reopen)
        .expect("quoted before reopen");
    let reopen = Command::SetAsk {
        conversation: world.lead_dm.clone(),
        seq: q_reopen,
        to: AskTo::Open,
    };
    assert_eq!(
        world
            .host
            .run(&world.policy, &world.as_agent(&world.lead), &reopen),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.resolve(&world.as_agent(&world.worker), &quote_reopen),
        Err(Refusal::InvalidQuote("not_answered".into()))
    );
    assert_eq!(
        world.quote(&world.as_agent(&world.lead), a_reopen),
        Err(Refusal::InvalidQuote("not_answered".into()))
    );
}

#[test]
fn secrets_empty_deleted_answers_and_reply_thread_context() {
    let mut world = personal();

    // Secret prompt cannot be quoted via either question or answer.
    // `AskResponse::Secret` and `AskAnswer::Secret { given: true }` require
    // `held == true` (`run_held`), and card answers must have an empty body.
    let secret_q_cmd = Command::Post {
        conversation: world.lead_dm.clone(),
        thread: None,
        body: "Enter the deploy API token".to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new("c-secret-q").expect("id"),
        ask: Some(Box::new(Question {
            response: Some(AskResponse::Secret {
                label: "API token".to_string(),
                name: "DEPLOY_TOKEN".to_string(),
                command: "deploy.sh".to_string(),
                folder: "/work/app".to_string(),
            }),
            ..Question::default()
        })),
        answers: None,
        replaces: None,
        signed: None,
    };
    let Ok(Reply::Posted { seq: secret_q, .. }) =
        world
            .host
            .run_held(&world.policy, &world.as_agent(&world.lead), &secret_q_cmd)
    else {
        panic!("secret question posted");
    };
    let secret_a_cmd = Command::Post {
        conversation: world.lead_dm.clone(),
        thread: None,
        body: String::new(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new("c-secret-a").expect("id"),
        ask: None,
        answers: Some(Box::new(Answers {
            seq: secret_q,
            value: Some(AskAnswer::Secret { given: true }),
        })),
        replaces: None,
        signed: None,
    };
    let Ok(Reply::Posted { seq: secret_a, .. }) =
        world
            .host
            .run_held(&world.policy, &world.person(), &secret_a_cmd)
    else {
        panic!("secret answer posted");
    };
    assert_eq!(
        world.quote(&world.as_agent(&world.lead), secret_q),
        Err(Refusal::InvalidQuote("secret".into()))
    );
    assert_eq!(
        world.quote(&world.as_agent(&world.lead), secret_a),
        Err(Refusal::InvalidQuote("secret".into()))
    );

    // Attachment-only person message (empty text body) cannot be quoted.
    let upload = Command::Upload {
        conversation: world.lead_dm.clone(),
        name: "note.txt".to_string(),
        received: Received {
            bytes: 4,
            sha256: "0".repeat(64),
            media_type: "text/plain".to_string(),
        },
        client_id: ClientId::new("c-upload").expect("id"),
    };
    let Ok(Reply::Uploaded { attachment }) =
        world.host.run(&world.policy, &world.person(), &upload)
    else {
        panic!("attachment uploaded");
    };
    let empty_seq = world.post(&world.person(), "", |cmd| {
        if let Command::Post { attachments, .. } = cmd {
            *attachments = vec![attachment];
        }
    });
    assert_eq!(
        world.quote(&world.as_agent(&world.lead), empty_seq),
        Err(Refusal::InvalidQuote("empty".into()))
    );

    // Quoting a question after the person deleted their answer returns InvalidQuote("deleted"), not UnknownMessage.
    let perm_q = world.post(
        &world.as_agent(&world.lead),
        "Allow rotating staging key?",
        |cmd| {
            if let Command::Post { ask, .. } = cmd {
                *ask = Some(Box::new(permission_choice()));
            }
        },
    );
    let perm_a = world.post(&world.person(), "", |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: perm_q,
                value: Some(AskAnswer::Select {
                    option_ids: vec!["1".to_string()],
                }),
            }));
        }
    });
    let delete_a = Command::Delete {
        conversation: world.lead_dm.clone(),
        seq: perm_a,
        signed: None,
    };
    assert_eq!(
        world.host.run(&world.policy, &world.person(), &delete_a),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.quote(&world.as_agent(&world.lead), perm_q),
        Err(Refusal::InvalidQuote("deleted".into()))
    );

    // Thread reply and plain reply surface in_thread / is_reply markers without leaking the target.
    let root = world.post(
        &world.as_agent(&world.lead),
        "Should we wait for QA?",
        |_| {},
    );
    let thread_reply = world.post(&world.person(), "Yes, wait for QA.", |cmd| {
        if let Command::Post { thread, .. } = cmd {
            *thread = Some(root);
        }
    });
    let thread_quote = world
        .quote(&world.as_agent(&world.lead), thread_reply)
        .expect("quoted thread reply");
    let resolved_thread = world
        .resolve(&world.as_agent(&world.worker), &thread_quote)
        .expect("resolved thread reply");
    assert!(resolved_thread.place.in_thread);
    assert!(!resolved_thread.place.is_reply);

    let plain_reply = world.post(&world.person(), "Sounds good.", |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: root,
                value: None,
            }));
        }
    });
    let reply_quote = world
        .quote(&world.as_agent(&world.lead), plain_reply)
        .expect("quoted plain reply");
    let resolved_reply = world
        .resolve(&world.as_agent(&world.worker), &reply_quote)
        .expect("resolved plain reply");
    assert!(!resolved_reply.place.in_thread);
    assert!(resolved_reply.place.is_reply);
    assert!(resolved_reply.question.is_none());
}

#[test]
fn only_messages_proved_from_app_or_phone_can_be_quoted() {
    let mut ws = personal();
    let person = ws.person();
    let lead = ws.as_agent(&ws.lead);
    let worker = ws.as_agent(&ws.worker);

    // App-origin message can be quoted and reports origin: App.
    let app_seq = ws.post_with_origin(
        &person,
        "Ship staging from desktop.",
        Some(PersonOrigin::App),
        |_| {},
    );
    let app_id = ws.quote(&lead, app_seq).expect("app message quoted");
    let app_resolved = ws.resolve(&worker, &app_id).expect("app quote resolved");
    assert_eq!(app_resolved.author.origin, Some(PersonOrigin::App));

    // Phone-origin message can be quoted and reports origin: Phone.
    let phone_seq = ws.post_with_origin(
        &person,
        "Ship staging from phone.",
        Some(PersonOrigin::Phone),
        |_| {},
    );
    let phone_id = ws.quote(&lead, phone_seq).expect("phone message quoted");
    let phone_resolved = ws
        .resolve(&worker, &phone_id)
        .expect("phone quote resolved");
    assert_eq!(phone_resolved.author.origin, Some(PersonOrigin::Phone));

    // Unverified person message (e.g. CLI, older message, or unproved build)
    // still posts cleanly, but cannot be quoted even though it counts as the person.
    let unverified_seq = ws.post_with_origin(&person, "Unverified person words.", None, |_| {});
    assert_eq!(
        ws.quote(&lead, unverified_seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );

    // Editing an unverified message from a verified app never promotes it to quotable.
    assert_eq!(
        ws.host.run_from_person(
            &ws.policy,
            &person,
            &Command::Edit {
                conversation: ws.lead_dm.clone(),
                seq: unverified_seq,
                body: "Edited from verified desktop.".to_string(),
                signed: None,
            },
            PersonOrigin::App,
        ),
        Ok(Reply::Done)
    );
    assert_eq!(
        ws.quote(&lead, unverified_seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );

    // Same for an unverified answer to a permission question: cannot be quoted
    // via either the question seq or the answer seq.
    let q_seq = ws.post(&lead, "Run production migration?", |cmd| {
        if let Command::Post { ask, .. } = cmd {
            *ask = Some(Box::new(permission_choice()));
        }
    });
    let unverified_a_seq = ws.post_with_origin(&person, "", None, |cmd| {
        if let Command::Post { answers, .. } = cmd {
            *answers = Some(Box::new(Answers {
                seq: q_seq,
                value: Some(AskAnswer::Select {
                    option_ids: vec!["1".to_string()],
                }),
            }));
        }
    });
    assert_eq!(
        ws.quote(&lead, q_seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );
    assert_eq!(
        ws.quote(&lead, unverified_a_seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );

    // A teammate's question forwarded by the signed app into the owner's DM
    // (`question-org-...`, #5686) carries the teammate's words, not the owner's,
    // so it must not get a verified person origin and cannot be quoted even
    // when posted (or later edited) from the signed app.
    let forwarded_seq = ws.post_with_origin(
        &person,
        "Question from a teammate: can you ship this?",
        Some(PersonOrigin::App),
        |cmd| {
            if let Command::Post { client_id, .. } = cmd {
                *client_id = ClientId::new("question-org-trial-1-0").expect("client id");
            }
        },
    );
    assert_eq!(
        ws.quote(&lead, forwarded_seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );
    assert_eq!(
        ws.host.run_from_person(
            &ws.policy,
            &person,
            &Command::Edit {
                conversation: ws.lead_dm.clone(),
                seq: forwarded_seq,
                body: "Edited forwarded question.".to_string(),
                signed: None,
            },
            PersonOrigin::App,
        ),
        Ok(Reply::Done)
    );
    assert_eq!(
        ws.quote(&lead, forwarded_seq),
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );
}
