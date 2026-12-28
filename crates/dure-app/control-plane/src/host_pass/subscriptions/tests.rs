use super::*;

fn fence(index: usize) -> SessionFence {
    SessionFence {
        workspace_id: "workspace".into(),
        session_id: format!("session-{index}"),
        runner_principal: "principal".into(),
        runner_instance: "instance".into(),
        channel_epoch: 1,
        host_instance_id: "host".into(),
        terminal_epoch: "terminal".into(),
    }
}

#[tokio::test(start_paused = true)]
async fn refused_and_broken_streams_nudge_once_and_back_off_even_after_a_seed() {
    let mut owner = Subscriptions::default();
    let nudges = Nudges::default();
    let mut attempt = owner.due(vec![fence(0)]).pop().unwrap();
    for wait in [15, 30, 60, 120, 240, 300, 300] {
        let signal = &attempt.signal;
        if wait > 15 {
            signal.changed("session-0", &nudges);
            assert!(signal.state().healthy);
            assert_eq!(nudges.take().len(), 1);
        }
        signal.failed(Some((&nudges, "session-0")));
        assert!(!signal.state().healthy);
        assert_eq!(nudges.take().len(), 1);
        drop(attempt);
        tokio::time::advance(Duration::from_secs(wait - 1)).await;
        assert!(owner.due(vec![fence(0)]).is_empty());
        assert!(nudges.take().is_empty());
        tokio::time::advance(Duration::from_secs(1)).await;
        attempt = owner.due(vec![fence(0)]).pop().unwrap();
    }
}

#[test]
fn removal_rehost_and_handover_retire_old_observers_even_during_attach() {
    let mut owner = Subscriptions::default();
    let nudges = Nudges::default();
    let mut next = fence(0);
    next.host_instance_id = "successor".into();
    let old = owner.due(vec![fence(0), fence(0)]).pop().unwrap();
    assert!(owner.due(vec![fence(0)]).is_empty());
    let replacement = owner.due(vec![next.clone()]).pop().unwrap();
    old.signal.changed("session-0", &nudges);
    assert!(!nudges.waits());
    assert!(old.signal.state().closed);
    assert!(owner.due(Vec::new()).is_empty());
    assert!(replacement.signal.state().closed);
    let before = owner.due(vec![next.clone()]).pop().unwrap();
    owner.clear();
    assert!(before.signal.state().closed);
    assert_eq!(owner.due(vec![next]).len(), 1);
}

#[test]
fn a_full_set_is_stable_across_rotations_and_releases_capacity_on_close() {
    let mut owner = Subscriptions::default();
    let mut all = (0..=LIMIT).map(fence).collect::<Vec<_>>();
    let mut running = owner.due(all.clone());
    assert_eq!(running.len(), LIMIT);
    all.rotate_left(1);
    assert!(owner.due(all.clone()).is_empty());
    all.pop();
    assert!(owner.due(all.clone()).is_empty(), "still closing");
    drop(running.remove(0));
    let admitted = owner.due(all);
    assert_eq!(admitted.len(), 1);
    assert_eq!(admitted[0].fence, fence(LIMIT));
}

#[test]
fn silence_before_or_after_the_seed_and_a_broken_read_restore_polling() {
    for seeded in [false, true] {
        let nudges = Nudges::default();
        let signal = Signal::default();
        let mut seed = seeded;
        signal.listen("s", &nudges, |timeout| {
            if std::mem::take(&mut seed) {
                assert_eq!(timeout, PROBE_BUDGET);
                return Some(FrameBody::AgentRuntimeState(
                    serde_json::from_value(crate::host_pass::tests::resting(1)).unwrap(),
                ));
            }
            assert_eq!(signal.state().healthy, seeded);
            assert_eq!(nudges.take().len(), usize::from(seeded));
            assert_eq!(timeout, if seeded { SILENCE } else { PROBE_BUDGET });
            None
        });
        assert!(!signal.state().healthy);
        assert_eq!(nudges.take().len(), 1);
    }
}

#[tokio::test]
async fn losing_mutation_authority_drops_slots_until_the_backend_takes_it_again() {
    let hosts = crate::host_pass::tests::FakeHosts::new().await;
    let state = &hosts.state;
    let mut pass = HostPass::default();
    let agent = hosts.add("a", crate::host_pass::tests::OTHER).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    let target = Target {
        agent_id: agent,
        authority,
        readers: vec![],
    };
    let nudges = Nudges::default();
    pass.subscriptions.nudges = Some(nudges);
    pass.subscriptions
        .reconcile(state, std::slice::from_ref(&target));
    let first = pass.subscriptions.slots[0].signal.clone();
    let mut replacement = state.descriptor.clone();
    replacement.generation = "local-v1-22222222222222222222222222222222".into();
    crate::write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    pass.subscriptions
        .reconcile(state, std::slice::from_ref(&target));
    assert!(first.state().closed);
    assert!(pass.subscriptions.slots.is_empty());
    crate::write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    pass.subscriptions.reconcile(state, &[target]);
    assert_eq!(pass.subscriptions.slots.len(), 1);
    assert!(!pass.subscriptions.slots[0].signal.state().closed);
}

#[test]
fn only_an_exact_advertised_host_is_asked_and_a_refusal_nudges_the_pass() {
    use crate::managed_create_recovery_test_support::publish_completed_successor_with_capabilities;
    for (advertised, exact) in [(false, true), (true, false), (true, true)] {
        let root = tempfile::tempdir().unwrap();
        let discovery = root.path().join("hosts");
        let capabilities = [
            AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
            hmux_session_protocol::AGENT_RUNTIME_STATE_CAPABILITY,
        ];
        let (_lock, _) = publish_completed_successor_with_capabilities(
            &discovery,
            "workspace",
            "session",
            "host-pass",
            "codex",
            if advertised { &capabilities } else { &[] },
        );
        let mut fence = LocalSessionCatalog::new(&discovery)
            .find(&SessionSelector::new("session", Some("workspace".into())))
            .unwrap()
            .fence()
            .unwrap();
        if !exact {
            fence.channel_epoch += 1;
        }
        let mut owner = Subscriptions::default();
        let attempt = owner.due(vec![fence]).pop().unwrap();
        let signal = attempt.signal.clone();
        let nudges = Nudges::default();
        attempt.run(discovery, nudges.clone());
        let state = signal.state();
        assert!(!state.healthy);
        assert_eq!(nudges.take().len(), usize::from(advertised && exact));
        assert_eq!(state.retry_at.is_some(), advertised);
    }
}

#[tokio::test]
async fn missing_identity_a_racing_change_or_a_disconnect_prevents_replay() {
    use crate::host_pass::tests::{FakeHosts, OTHER, resting};
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let mut runtime = resting(1);
    runtime["terminal_epoch"] = "a-terminal".into();
    hosts.show("a", runtime);
    let target = Target {
        authority: hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap(),
        agent_id: agent,
        readers: vec![],
    };
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let change = pass
        .subscribed_host(&hosts.state, &target.agent_id, &nudges)
        .await;
    let signal = pass.subscriptions.slots[0].signal.clone();
    signal.state().identity = false;
    change();
    for _ in 0..2 {
        pass.read(&hosts.state, &mut [&mut ProviderConversations])
            .await
            .unwrap();
        assert_eq!(hosts.probes().len(), 1);
    }
    signal.state().identity = true;
    pass.read(&hosts.state, &mut [&mut ProviderConversations])
        .await
        .unwrap();
    let receipt = pass
        .subscriptions
        .prepare(&target, true)
        .expect("both projections");
    // A new state arrives after the probe starts and before its answer.
    assert!(pass.subscriptions.prepare(&target, false).is_none());
    change();
    pass.subscriptions.remember(&target, &receipt);
    assert!(pass.subscriptions.prepare(&target, true).is_none());
    pass.subscriptions.remember(&target, &receipt);
    assert!(pass.subscriptions.prepare(&target, true).is_some());

    pass.working.push(target);
    assert!(!pass.needs_quick());
    signal.failed(Some((&nudges, "a-session")));
    assert!(pass.needs_quick());
    assert!(pass.subscriptions.prepare(&pass.working[0], true).is_none());
}
