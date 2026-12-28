//! Child-result delivery's reader over a real pass, a real store and a
//! scripted `hmux` ([`FakeHosts`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dure_app::AgentIdV1;
use serde_json::{Value, json};

use super::*;
use crate::host_pass::HostPass;
use crate::host_pass::tests::{FakeHosts, OTHER, RECOVERING};

/// What the Host of `name` publishes about its agent, at `revision`.
fn state(name: &str, revision: u32, activity: &str, turns: u32) -> Value {
    json!({
        "terminal_epoch": format!("{name}-terminal"),
        "revision": revision.to_string(),
        "observed_through_output_seq": "9",
        "turn_completed_count": turns.to_string(),
        "lifecycle": "running",
        "activity": activity,
        "attention": "none",
        "attention_id": null,
        "background_work": false,
    })
}

/// Delivery's exact inspection of the Host of `name`, showing `runtime`.
fn kept(name: &str, runtime: Value) -> (AgentIdV1, HmuxSessionInspection) {
    let inspection = serde_json::from_value(json!({
        "schema_version": 1,
        "session_id": format!("{name}-session"),
        "workspace_id": format!("{name}-workspace"),
        "session_class": "managed",
        "lifecycle": "ready",
        "provider_id": OTHER,
        "runner_principal": format!("{name}-runner"),
        "runner_instance": format!("{name}-instance"),
        "channel_epoch": "1",
        "host_instance_id": format!("{name}-host"),
        "terminal_epoch": format!("{name}-terminal"),
        "output_seq": "9",
        "health": "healthy",
        "agentRuntimeState": runtime,
        "controllerInputPending": false,
    }))
    .unwrap();
    (AgentIdV1::new(name).unwrap(), inspection)
}

fn due(names: &[&str]) -> Due {
    Due::These(
        names
            .iter()
            .map(|name| AgentIdV1::new(*name).unwrap())
            .collect::<BTreeSet<_>>(),
    )
}

fn names(names: &[&str]) -> Vec<Vec<String>> {
    vec![names.iter().map(|name| (*name).to_owned()).collect()]
}

async fn pass(hosts: &FakeHosts, pass: &mut HostPass, reader: &mut ChildHostReader) {
    pass.read(&hosts.state, &mut [reader as &mut dyn HostReader])
        .await
        .unwrap();
}

async fn quick_read(hosts: &FakeHosts, pass: &mut HostPass, reader: &mut ChildHostReader) {
    pass.read_working(&hosts.state, &mut [reader as &mut dyn HostReader])
        .await
        .unwrap();
}

/// Whether delivery was woken since it last waited.
async fn woken(children: &ChildHosts) -> bool {
    tokio::time::timeout(Duration::ZERO, children.became_due())
        .await
        .is_ok()
}

#[tokio::test]
async fn a_complete_pass_vouches_for_the_inspections_it_read_unchanged() {
    let mut hosts = FakeHosts::new().await;
    // A child need not be one of recovery's candidates.
    for (name, provider) in [("a", RECOVERING), ("b", OTHER), ("c", OTHER)] {
        hosts.add(name, provider).await;
        hosts.show(name, state(name, 1, "waiting", 1));
    }
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    // Before any pass completed, nothing vouches.
    assert_eq!(children.take_due(), Due::Every);

    children.hold(BTreeMap::from([
        kept("a", state("a", 1, "waiting", 1)),
        kept("b", state("b", 1, "waiting", 1)),
    ]));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    // It reads only the Hosts of the children delivery keeps.
    assert_eq!(hosts.probes(), names(&["a", "b"]));
    assert_eq!(children.take_due(), due(&[]));
    assert!(!woken(&children).await);
}

#[tokio::test]
async fn another_outcome_or_a_host_the_pass_cannot_read_makes_the_inspection_due() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b", "c"] {
        hosts.add(name, OTHER).await;
    }
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(
        ["a", "b", "c"]
            .into_iter()
            .map(|name| kept(name, state(name, 2, "working", 0)))
            .collect(),
    );
    // a finished its turn, b's Host is gone, and c only made progress: the
    // Host's revision moved, but not its outcome.
    hosts.show("a", state("a", 3, "waiting", 1));
    hosts.show("c", state("c", 7, "working", 0));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    assert!(woken(&children).await);
    assert_eq!(children.take_due(), due(&["a", "b"]));
    // Once taken, nothing is due until a read finds more.
    assert_eq!(children.take_due(), due(&[]));
}

#[tokio::test]
async fn a_state_the_host_could_not_publish_is_no_evidence() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    let mut foreign = state("a", 2, "working", 0);
    foreign["terminal_epoch"] = "another-terminal".into();
    hosts.show("a", foreign);
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([kept("a", state("a", 2, "working", 0))]));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    assert_eq!(children.take_due(), due(&["a"]));
}

#[tokio::test]
async fn a_child_held_after_the_pass_listed_is_inspected_again_after_it() {
    let hosts = FakeHosts::new().await;
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    // The pass offers nothing while delivery holds nothing, so it reads no
    // Host for it.
    assert!(!reader.widens(&hosts.state));
    children.hold(BTreeMap::from([kept("a", state("a", 1, "waiting", 1))]));
    reader.finish(true);
    assert_eq!(children.take_due(), due(&["a"]));
}

#[tokio::test]
async fn a_working_child_is_read_at_the_quick_pace_and_its_new_outcome_is_due_at_once() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", state("a", 2, "working", 0));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([kept("a", state("a", 2, "working", 0))]));
    let mut host_pass = HostPass::default();
    pass(&hosts, &mut host_pass, &mut reader).await;
    hosts.probes();

    // Progress between two passes changes no outcome.
    hosts.show("a", state("a", 3, "working", 0));
    quick_read(&hosts, &mut host_pass, &mut reader).await;
    assert_eq!(hosts.probes(), names(&["a"]));
    assert_eq!(children.take_due(), due(&[]));

    // Its turn ends before the next pass: the next quick read sees it.
    hosts.show("a", state("a", 4, "waiting", 1));
    quick_read(&hosts, &mut host_pass, &mut reader).await;
    assert_eq!(hosts.probes(), names(&["a"]));
    assert!(woken(&children).await);
    assert_eq!(children.take_due(), due(&["a"]));
}

#[tokio::test]
async fn delivery_reads_no_nudged_session_and_nothing_between_passes_while_it_holds_nothing() {
    let hosts = FakeHosts::new().await;
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    assert!(!reader.reads_between(&hosts.state, Between::Quick));
    assert!(!reader.reads_working());
    children.hold(BTreeMap::from([kept("a", state("a", 1, "waiting", 1))]));
    assert!(reader.reads_between(&hosts.state, Between::Quick));
    assert!(reader.reads_working());
    // A nudge is the phone hub's watch's to read.
    assert!(!reader.reads_between(&hosts.state, Between::Nudged));
}

#[tokio::test]
async fn a_child_delivery_stops_holding_drops_its_due_inspection() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", state("a", 2, "waiting", 1));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([kept("a", state("a", 1, "working", 0))]));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    children.hold(BTreeMap::new());
    assert_eq!(children.take_due(), due(&[]));
    // Holding nothing, the pass reads no child Host.
    assert!(!reader.widens(&hosts.state));
}

#[tokio::test]
async fn a_pass_vouches_only_for_three_of_its_intervals() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", state("a", 1, "waiting", 1));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([kept("a", state("a", 1, "waiting", 1))]));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    // A read between two passes vouches for nothing.
    reader.finish(false);
    tokio::time::pause();
    tokio::time::advance(VOUCHES_FOR - Duration::from_secs(1)).await;
    assert_eq!(children.take_due(), due(&[]));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(children.take_due(), Due::Every);
}

#[tokio::test]
async fn a_subscribed_child_finishes_on_the_change_without_waiting_for_a_quick_read() {
    let mut hosts = FakeHosts::new().await;
    let agent = hosts.add("a", OTHER).await;
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    let working = state("a", 2, "working", 0);
    children.hold(BTreeMap::from([kept("a", working.clone())]));
    hosts.show("a", working);
    let mut host_pass = HostPass::default();
    pass(&hosts, &mut host_pass, &mut reader).await;
    assert_eq!(children.take_due(), due(&[]));
    let nudges = crate::host_pass::Nudges::default();
    let change = host_pass
        .subscribed_host(&hosts.state, &agent, &nudges)
        .await;
    hosts.show("a", state("a", 3, "waiting", 1));
    change();
    host_pass
        .read_nudged(&hosts.state, &mut [&mut reader], &nudges)
        .await
        .unwrap();
    assert!(woken(&children).await);
    assert_eq!(children.take_due(), due(&["a"]));
}
