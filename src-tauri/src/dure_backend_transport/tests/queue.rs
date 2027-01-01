use super::*;

#[test]
fn restoring_an_issue_requires_progress_and_keeps_queue_and_batch_capabilities() {
    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let queue = "agent_spawn.queue.v1";
    let progress = "work_claim.progress.v1";
    let batch = "agent_runtime.inbox_wake_policy.v1";
    let enqueue = "agent_spawn.queue.enqueue";
    selected.profile.expected.capabilities.push(queue.into());
    let mut body = json!({"start":{"providerId":"codex"}});
    let plain = SupportedOperation::parse(enqueue, &body).unwrap();
    assert_eq!(
        plain.required(&selected, &body).unwrap(),
        required_capabilities(&selected, queue).unwrap()
    );
    body["issue"] = json!("8");
    assert_eq!(launch_choice_capability("agent_spawn.start", &body), None);
    let error = plain.required(&selected, &body).unwrap_err();
    assert_eq!(error.details, Some(json!({"capability":progress})));
    selected.profile.expected.capabilities.push(progress.into());
    selected.profile.expected.capabilities.push(batch.into());
    for batched in [false, true] {
        if batched {
            body["start"]["notifyBatchMs"] = json!(600_000);
        }
        let operation = SupportedOperation::parse(enqueue, &body).unwrap();
        let required = operation.required(&selected, &body).unwrap();
        assert!(required.contains(&queue));
        assert!(required.contains(&progress));
        assert_eq!(required.contains(&batch), batched);
    }
}

#[test]
fn an_auto_start_in_line_needs_provider_choice_even_without_an_issue() {
    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let queue = "agent_spawn.queue.v1";
    let choice = "agent_spawn.provider_choice.v1";
    let progress = "work_claim.progress.v1";
    let batch = "agent_runtime.inbox_wake_policy.v1";
    let enqueue = "agent_spawn.queue.enqueue";
    selected.profile.expected.capabilities.push(queue.into());
    let mut body = json!({"start":{"providerId":"auto"}});
    let operation = SupportedOperation::parse(enqueue, &body).unwrap();
    let error = operation.required(&selected, &body).unwrap_err();
    assert_eq!(error.details, Some(json!({"capability":choice})));
    selected.profile.expected.capabilities.push(choice.into());
    let required = operation.required(&selected, &body).unwrap();
    assert!(required.contains(&queue));
    assert!(required.contains(&choice));
    assert!(!required.contains(&progress));
    assert!(!required.contains(&batch));

    selected.profile.expected.capabilities.push(batch.into());
    selected.profile.expected.capabilities.push(progress.into());
    body["start"]["notifyBatchMs"] = json!(600_000);
    body["issue"] = json!("8");
    let operation = SupportedOperation::parse(enqueue, &body).unwrap();
    let required = operation.required(&selected, &body).unwrap();
    for capability in [queue, choice, progress, batch] {
        assert!(required.contains(&capability));
    }

    body["start"]["workLevel"] = json!({"kind":"medium"});
    let level = "agent_spawn.work_level.v1";
    let queued_level = "agent_spawn.queue.work_level.v1";
    let operation = SupportedOperation::parse(enqueue, &body).unwrap();
    for capability in [level, queued_level] {
        let error = operation.required(&selected, &body).unwrap_err();
        assert_eq!(error.details, Some(json!({"capability":capability})));
        selected.profile.expected.capabilities.push(capability.into());
    }
    let required = operation.required(&selected, &body).unwrap();
    for capability in [queue, choice, progress, batch, level, queued_level] {
        assert!(required.contains(&capability));
    }
}
