use super::*;
use crate::host_pass::tests::{FakeHosts, OTHER, resting};

fn timeout_error() -> ClientError {
    ClientError::Io {
        operation: "wait for Hmux frame",
        source: std::io::ErrorKind::TimedOut.into(),
    }
}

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
                return Ok(FrameBody::AgentRuntimeState(
                    serde_json::from_value(crate::host_pass::tests::resting(1)).unwrap(),
                ));
            }
            assert_eq!(signal.state().healthy, seeded);
            assert_eq!(nudges.take().len(), usize::from(seeded));
            assert_eq!(timeout, if seeded { SILENCE } else { PROBE_BUDGET });
            Err(timeout_error())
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
        .reconcile(state, std::slice::from_ref(&target), &BTreeSet::new());
    let first = pass.subscriptions.slots[0].signal.clone();
    let mut replacement = state.descriptor.clone();
    replacement.generation = "local-v1-22222222222222222222222222222222".into();
    crate::write_descriptor(&state.canonical_descriptor_path, &replacement).unwrap();
    pass.subscriptions
        .reconcile(state, std::slice::from_ref(&target), &BTreeSet::new());
    assert!(first.state().closed);
    assert!(pass.subscriptions.slots.is_empty());
    crate::write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    pass.subscriptions
        .reconcile(state, &[target], &BTreeSet::new());
    assert_eq!(pass.subscriptions.slots.len(), 1);
    assert!(!pass.subscriptions.slots[0].signal.state().closed);
}

// The Host it publishes has a socket file as its address, as only Unix does.
#[cfg(unix)]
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
        .0
        .expect("both projections");
    // A new state arrives after the probe starts and before its answer.
    assert!(pass.subscriptions.prepare(&target, false).0.is_none());
    change();
    pass.subscriptions.remember(&target, &receipt, true);
    assert!(pass.subscriptions.prepare(&target, true).0.is_none());
    pass.subscriptions.remember(&target, &receipt, true);
    assert!(pass.subscriptions.prepare(&target, true).0.is_some());

    pass.working.push(target);
    assert!(!pass.needs_quick());
    signal.failed(Some((&nudges, "a-session")));
    assert!(pass.needs_quick());
    assert!(
        pass.subscriptions
            .prepare(&pass.working[0], true)
            .0
            .is_none()
    );
}

impl HostPass {
    // Feed real wire projections through listen. Wait for the next read so
    // each send gives the pass a chance to start a separate batch.
    pub(crate) async fn host_stream(
        &mut self,
        state: &ServiceState,
        agent: &AgentIdV1,
        nudges: &Nudges,
    ) -> impl Fn(FrameBody) + use<> {
        let _ = self.subscribed_host(state, agent, nudges).await;
        let slot = self.subscriptions.slots.last().unwrap();
        let signal = slot.signal.clone();
        let session = slot.fence.session_id.clone();
        let nudges = nudges.clone();
        let (send, frames) = std::sync::mpsc::channel();
        let (ready, read) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            signal.listen(&session, &nudges, |_| {
                ready.send(()).map_err(|_| timeout_error())?;
                frames.recv().map_err(|_| ClientError::Io {
                    operation: "read frame",
                    source: std::io::ErrorKind::UnexpectedEof.into(),
                })
            });
        });
        read.recv().unwrap();
        move |frame| {
            send.send(frame).unwrap();
            read.recv().unwrap();
        }
    }
}

#[tokio::test]
async fn identity_always_nudges_even_after_a_revision_only_frame() {
    use hmux_session_protocol::{
        ProviderConversationIdentityProjection, ProviderConversationIdentitySource,
    };
    let hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let send = pass.host_stream(&hosts.state, &agent, &nudges).await;
    let slot = &pass.subscriptions.slots[0];
    let runtime = |rev| FrameBody::AgentRuntimeState(serde_json::from_value(resting(rev)).unwrap());
    send(runtime(1));
    assert!(nudges.take().contains_key("a-session"));
    slot.signal.state().changed = false;
    send(runtime(2));
    assert!(slot.signal.state().changed);
    assert!(!nudges.waits());
    send(FrameBody::ProviderConversationIdentity(
        ProviderConversationIdentityProjection {
            fence: slot.fence.clone(),
            revision: 1,
            observed_through_output_seq: 9,
            provider_id: OTHER.into(),
            conversation_id: "next".into(),
            source: ProviderConversationIdentitySource::ProviderEvent,
        },
    ));
    assert!(nudges.take().contains_key("a-session"));
}

#[tokio::test]
async fn a_working_agent_above_the_limit_keeps_the_quick_pace_while_the_seed_waits() {
    let mut hosts = FakeHosts::new().await;
    let mut all = Vec::new();
    for name in ["a", "b"] {
        let agent = hosts.add(name, OTHER).await;
        let mut runtime = resting(1);
        runtime["activity"] = "working".into();
        hosts.show(name, runtime);
        let authority = hosts
            .state
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap();
        all.push(authority_fence(&authority).unwrap());
    }
    all.splice(1..1, (1..LIMIT).map(fence));
    let state = &hosts.state;
    let mut pass = HostPass::default();
    let occupied = pass.subscriptions.due(all);
    assert_eq!(occupied.len(), LIMIT);
    let nudges = Nudges::default();
    occupied[0].signal.changed("a-session", &nudges);
    pass.read_nudged(state, &mut [&mut ProviderConversations], &nudges)
        .await
        .unwrap();
    let mut reader = crate::host_pass::tests::between_reader();
    pass.read(state, &mut [&mut reader]).await.unwrap();
    pass.read_working(state, &mut [&mut reader]).await.unwrap();
    assert_eq!(hosts.probes(), [vec!["a", "b"], vec!["b"]]);
}

#[test]
fn ten_quiet_minutes_with_successful_resyncs_keep_one_stream() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut hosts = rt.block_on(FakeHosts::new());
    let agent = rt.block_on(hosts.add("a", OTHER));
    let mut runtime = resting(1);
    runtime["terminal_epoch"] = "a-terminal".into();
    hosts.show("a", runtime.clone());
    let nudges = Nudges::default();
    let mut pass = HostPass::default();
    let _ = rt.block_on(pass.subscribed_host(&hosts.state, &agent, &nudges));
    let signal = pass.subscriptions.slots[0].signal.clone();
    let mut seed = Some(FrameBody::AgentRuntimeState(
        serde_json::from_value(runtime).unwrap(),
    ));
    let mut waited = false;
    let mut continued = false;
    let _clock = rt.enter();
    signal.listen("a-session", &nudges, |timeout| {
        if let Some(seed) = seed.take() {
            return Ok(seed);
        }
        if waited {
            assert!(timeout > RESYNC && timeout < SILENCE);
            continued = true;
            return Err(timeout_error());
        }
        assert_eq!(timeout, SILENCE);
        waited = true;
        nudges.take();
        rt.block_on(async {
            for tick in 0..=40 {
                if tick > 0 {
                    tokio::time::pause();
                    tokio::time::advance(PASS_INTERVAL).await;
                    tokio::time::resume();
                }
                pass.read(&hosts.state, &mut [&mut ProviderConversations])
                    .await
                    .unwrap();
            }
        });
        assert_eq!(hosts.probes(), [["a"], ["a"], ["a"]]);
        Err(timeout_error())
    });
    assert!(
        continued,
        "a timeout after successful probes must continue the same read loop"
    );
}

#[tokio::test]
async fn broken_streams_with_unanswered_hosts_only_cost_listed_probes() {
    use crate::host_pass::tests::{between_reader, probed};
    let mut hosts = FakeHosts::new().await;
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let mut reader = between_reader();
    for index in 0..30 {
        let name = format!("lost-{index}");
        let agent = hosts.add(&name, OTHER).await;
        if index < 20 {
            let status = if index < 10 {
                "stale_transport"
            } else {
                "incompatible_protocol"
            };
            hosts.answer(&name, probed(&name, status));
        }
        let seed = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
        seed();
        let slot = pass.subscriptions.slots.last().unwrap();
        slot.signal.failed(Some((&nudges, &slot.fence.session_id)));
    }
    pass.read_nudged(&hosts.state, &mut [&mut reader], &nudges)
        .await
        .unwrap();
    assert_eq!(hosts.probes().len(), 1, "one disconnect check");
    for _ in 0..4 {
        pass.read(&hosts.state, &mut [&mut reader]).await.unwrap();
        for _ in 0..2 {
            pass.read_working(&hosts.state, &mut [&mut reader])
                .await
                .unwrap();
        }
    }
    let probes = hosts.probes();
    assert_eq!(probes.len(), 4);
    assert!(probes.iter().all(|batch| batch.len() == 30));
    assert_eq!(pass.subscriptions.changes().len(), 30);
}

#[tokio::test]
async fn a_confirmed_absence_clears_the_missed_reading_retry() {
    use crate::host_pass::tests::{between_reader, probed};
    for status in ["not_found", "exited"] {
        let mut hosts = FakeHosts::new().await;
        let agent = hosts.add("a", OTHER).await;
        let mut pass = HostPass::default();
        let nudges = Nudges::default();
        let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
        let mut reader = between_reader();
        change();
        pass.read_nudged(&hosts.state, &mut [&mut reader], &nudges)
            .await
            .unwrap();
        assert!(pass.needs_quick());
        hosts.answer("a", probed("a", status));
        pass.read_working(&hosts.state, &mut [&mut reader])
            .await
            .unwrap();
        assert!(!pass.subscriptions.slots[0].retry);
        assert!(!pass.needs_quick());
        pass.read_working(&hosts.state, &mut [&mut reader])
            .await
            .unwrap();
        assert_eq!(hosts.probes(), [["a"], ["a"]]);
    }
}

#[tokio::test]
async fn program_status_alone_invalidates_replay_without_nudging() {
    let hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let mut pass = HostPass::default();
    let nudges = Nudges::default();
    let send = pass.host_stream(&hosts.state, &agent, &nudges).await;
    let runtime = |value| FrameBody::AgentRuntimeState(serde_json::from_value(value).unwrap());
    send(runtime(resting(1)));
    assert!(nudges.take().contains_key("a-session"));
    pass.subscriptions.slots[0].signal.state().changed = false;
    let mut next = resting(2);
    next["program_status"] = serde_json::json!({"state": "idle", "message": "ready"});
    send(runtime(next.clone()));
    assert!(pass.subscriptions.changes().contains("a-session"));
    assert!(!nudges.waits());
    next["revision"] = "3".into();
    next["attention"] = "input_required".into();
    next["attention_id"] = "ask".into();
    send(runtime(next));
    assert!(nudges.take().contains_key("a-session"));
}

#[test]
fn a_nudge_that_comes_while_the_agents_are_listed_stays_queued() {
    let nudges = Nudges::default();
    nudges.nudge("ended");
    let queued = nudges.queued();
    nudges.nudge("just-moved-to");
    nudges.retain_listed(&[], &queued);
    assert_eq!(
        nudges.take().into_keys().collect::<Vec<_>>(),
        ["just-moved-to"]
    );
}
