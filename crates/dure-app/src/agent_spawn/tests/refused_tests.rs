use super::*;

fn failed(
    stage: AgentSpawnStageV1,
    code: &str,
    sent: Option<bool>,
) -> AgentSpawnJournalEventBodyV1 {
    AgentSpawnJournalEventBodyV1::StageFailed {
        stage,
        attempt: 1,
        error_code: code.into(),
        error_detail: None,
        may_have_written: sent,
    }
}

#[test]
fn only_a_journal_that_proves_it_says_that_the_cloud_took_nothing() {
    let mut cloud = create_agent_spawn_plan_v1(draft()).unwrap();
    cloud.request.worktree = AgentSpawnWorktreePolicyV1::Cloud {
        environment_id: None,
    };
    let here = create_agent_spawn_plan_v1(draft()).unwrap();
    let why = |plan: &AgentSpawnPlanV1, bodies: &[AgentSpawnJournalEventBodyV1]| {
        let planned = AgentSpawnJournalEventBodyV1::Planned {
            plan: Box::new(plan.clone()),
        };
        let events: Vec<_> = std::iter::once(&planned)
            .chain(bodies)
            .zip(1..)
            .map(|(body, sequence)| event(plan, sequence, body.clone()))
            .collect();
        refused_cloud_start_v1(&events).map(|start| (start.code.to_owned(), start.own_messages))
    };
    let prompt = AgentSpawnStageV1::StructuredPromptDelivery;
    let limit = "cloud_usage_limit";
    let refused = failed(prompt, limit, Some(false));
    let again = AgentSpawnJournalEventBodyV1::RetryAuthorized {
        stage: prompt,
        failed_attempt: 1,
    };
    let removed = AgentSpawnJournalEventBodyV1::Terminated {
        outcome: AgentSpawnTerminalOutcomeV1::Failed,
        error_code: "agent_spawn_discarded".into(),
    };
    let proven = Some((limit.to_owned(), 1));

    assert_eq!(why(&cloud, &[]), None);
    assert_eq!(why(&cloud, std::slice::from_ref(&refused)), proven);
    assert_eq!(why(&here, std::slice::from_ref(&refused)), None);
    for sent in [None, Some(true)] {
        assert_eq!(why(&cloud, &[failed(prompt, limit, sent)]), None);
    }
    // Before its prompt a start has sent nothing, so any message is another's.
    let launch = failed(
        AgentSpawnStageV1::StructuredLaunch,
        "cloud_cli_missing",
        None,
    );
    assert_eq!(
        why(&cloud, &[launch]),
        Some(("cloud_cli_missing".to_owned(), 0))
    );
    let other = failed(prompt, "agent_conversation_store_failed", Some(false));
    assert_eq!(why(&cloud, &[other]), None);
    // Its agent's removal changes nothing; another attempt does.
    assert_eq!(why(&cloud, &[refused.clone(), removed]), proven);
    assert_eq!(why(&cloud, &[refused.clone(), again.clone()]), None);
    let unclear = failed(prompt, "agent_spawn_structured_prompt_failed", None);
    assert_eq!(why(&cloud, &[refused, again, unclear]), None);
}
