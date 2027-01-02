use super::*;

fn identity(request: &ManagedCreateRequest) -> ManagedCreateReconcileRequest {
    ManagedCreateReconcileRequest::new(
        request.idempotency_key(),
        request.session_id(),
        request.workspace_id(),
    )
    .unwrap()
}

#[test]
fn identity_reconciliation_completes_the_ready_host_after_a_broker_crash() {
    let fixture = RefreshFixture::new("released-chat");
    let request = with_another_permission_mode(&fixture.request);
    run_crashing_managed_create(
        &fixture.discovery_root,
        &fixture.cwd,
        &request,
        "after_host_launch_packet_write",
    );
    let launch = identity(&request);
    let started = wait_for_ready(&fixture, &launch);
    let result = fixture.creator().reconcile_identity(launch).unwrap();
    let ManagedCreateIdentityResolution::Existing(live) = result else {
        panic!("expected the exact Ready generation, got {result:?}");
    };
    assert_eq!(
        live.session().descriptor().fence().unwrap(),
        started.fence().unwrap()
    );
    assert_eq!(live.receipt().permission_mode(), request.permission_mode());
    let competitor = fixture
        .switched()
        .with_conversation_identity(request.conversation_identity().unwrap().clone())
        .unwrap();
    let error = fixture.creator().create(competitor).unwrap_err();
    assert_eq!(
        error.code(),
        hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE
    );
    assert_eq!(fixture.lifecycle(&started), SessionLifecycle::Ready);
    fixture.release(&started);
}

#[test]
fn a_new_launcher_passes_the_reserved_successor_without_rewriting_it() {
    let fixture = RefreshFixture::new("reserved-chat");
    let root = &fixture.discovery_root;
    let original = fixture.request.clone();
    let source = identity(&original);
    run_crashing_managed_create(
        root,
        &fixture.cwd,
        &original,
        "after_create_reservation_before_absence_checkpoint",
    );
    let creator = fixture.creator();
    assert!(matches!(
        creator.reconcile_identity(source.clone()).unwrap(),
        ManagedCreateIdentityResolution::AbandonedBeforeCompletion
    ));
    let (cut, _) = run_managed_create_advance(
        root,
        &fixture.cwd,
        &original,
        Some("after_successor_persist_before_target_create"),
    );
    assert_eq!(cut.code(), Some(86));
    let reserved = chain_tip(&fixture, &source);
    assert_ne!(reserved, source);
    let mut changed = serde_json::to_value(&original).unwrap();
    changed["command"]
        .as_array_mut()
        .unwrap()
        .push("--quiet".into());
    let changed = serde_json::from_value(changed).unwrap();
    let managed_create_ledger::ManagedCreateSuccessorChainResolution::Pending { chain } =
        managed_create_ledger::prepare_chain_reconciliation(root, &source).unwrap()
    else {
        panic!("expected the reserved successor");
    };
    assert_eq!(chain.effective(), &reserved);
    assert!(matches!(
        creator.reconcile_identity(reserved.clone()).unwrap(),
        ManagedCreateIdentityResolution::AbandonedBeforeCompletion
    ));
    let result = creator.create_or_reconcile_and_advance(changed);
    let session = advanced(result.unwrap());
    assert_ne!(session.session_id, reserved.session_id());
    assert!(matches!(
        reconcile_identity(root, &reserved).unwrap(),
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion
    ));
    fixture.release(&session);
}

#[test]
fn a_late_broker_returns_the_receipt_recovered_while_it_waited() {
    let fixture = RefreshFixture::new("late-chat");
    let marker = fixture.state.path().join("broker-paused");
    let request = ManagedCreateAdvanceRequest::new(fixture.request.clone()).unwrap();
    let launch = identity(&fixture.request);
    let live = thread::scope(|scope| {
        let broker = scope.spawn(|| {
            run_advance_broker(
                &fixture.discovery_root,
                &fixture.cwd,
                &request,
                &[(
                    "HMUX_TEST_MANAGED_CREATE_RECEIPT_PAUSE_MARKER",
                    marker.as_os_str(),
                )],
            )
        });
        let deadline = Instant::now() + STATE_WAIT;
        while !marker.exists() {
            assert!(Instant::now() < deadline, "the broker never reached Ready");
            thread::sleep(Duration::from_millis(10));
        }
        let result = fixture.creator().reconcile_identity(launch);
        fs::write(marker.with_extension("resume"), []).unwrap();
        let (status, reply) = broker.join().unwrap();
        assert!(status.success());
        let ManagedCreateIdentityResolution::Existing(live) = result.unwrap() else {
            panic!("the Ready generation was not adopted");
        };
        let Some(ManagedCreateAdvanceBrokerResponse::Current(receipt)) = reply else {
            panic!("the late broker did not return its original generation");
        };
        assert_eq!(receipt.as_ref(), live.receipt());
        assert_eq!(receipt.outcome(), ManagedCreateOutcome::Reused);
        live
    });
    fixture.release(live.session().descriptor());
}

#[test]
fn an_exit_exposes_the_successor_reserved_before_the_source_retired() {
    let fixture = RefreshFixture::new("exited-before-retirement");
    let root = &fixture.discovery_root;
    let source = fixture.source();
    let launch = identity(&fixture.request);
    fixture.programs.let_go();
    fixture.wait_for_exited(&source);
    // The Host releases the lifetime lock after publishing Exited.
    wait_for_exact_process_absence(&source.host_process, "original Host");
    fixture.programs.hold();
    let old = with_another_permission_mode(&fixture.request);
    let (cut, _) = run_managed_create_advance(
        root,
        &fixture.cwd,
        &old,
        Some("after_successor_intent_before_source_retirement"),
    );
    assert_eq!(cut.code(), Some(86));
    let chain = managed_create_ledger::prepare_chain_reconciliation(root, &launch).unwrap();
    assert!(chain.reconcile_completed_exit(root).unwrap());
    let managed_create_ledger::ManagedCreateSuccessorChainResolution::Pending { chain } =
        managed_create_ledger::prepare_chain_reconciliation(root, &launch).unwrap()
    else {
        panic!("expected the original successor reservation");
    };
    assert_ne!(chain.effective(), &launch);
    let creator = fixture.creator();
    assert!(matches!(
        creator
            .reconcile_identity(chain.effective().clone())
            .unwrap(),
        ManagedCreateIdentityResolution::AbandonedBeforeCompletion
    ));
    let next = advanced(
        creator
            .create_or_reconcile_and_advance(fixture.request.clone())
            .unwrap(),
    );
    assert_ne!(next.session_id, source.session_id);
    assert_ne!(next.session_id, chain.effective().session_id());
    fixture.release(&next);
}
