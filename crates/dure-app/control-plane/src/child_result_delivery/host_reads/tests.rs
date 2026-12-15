//! Child-result delivery's reader over a real pass, a real store and a
//! scripted `hmux` ([`FakeHosts`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dure_app::AgentIdV1;

use super::*;
use crate::host_pass::HostPass;
use crate::host_pass::tests::{FakeHosts, OTHER, RECOVERING, resting};

/// The runtime the Host of `name` shows at `revision`, as delivery holds it.
fn at(name: &str, revision: u32) -> (AgentIdV1, HostRuntime) {
    (
        AgentIdV1::new(name).unwrap(),
        HostRuntime {
            terminal_epoch: format!("{name}-terminal"),
            revision: Some(revision.to_string()),
        },
    )
}

fn due(names: &[&str]) -> Due {
    Due::These(
        names
            .iter()
            .map(|name| AgentIdV1::new(*name).unwrap())
            .collect::<BTreeSet<_>>(),
    )
}

fn working(revision: u32) -> serde_json::Value {
    let mut state = resting(revision);
    state["activity"] = "working".into();
    state
}

async fn pass(hosts: &FakeHosts, pass: &mut HostPass, reader: &mut ChildHostReader) {
    pass.read(&hosts.state, &mut [reader as &mut dyn HostReader])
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
        hosts.show(name, resting(1));
    }
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    // Before any pass completed, nothing vouches.
    assert_eq!(children.take_due(), Due::Every);

    children.hold(BTreeMap::from([at("a", 1), at("b", 1)]));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    // It reads only the Hosts of the children delivery keeps.
    assert_eq!(hosts.probes(), vec![vec!["a".to_owned(), "b".to_owned()]]);
    assert_eq!(children.take_due(), due(&[]));
    assert!(!woken(&children).await);
}

#[tokio::test]
async fn a_new_revision_or_a_host_the_pass_cannot_read_makes_the_inspection_due() {
    let mut hosts = FakeHosts::new().await;
    for name in ["a", "b", "c"] {
        hosts.add(name, OTHER).await;
        hosts.show(name, resting(1));
    }
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([at("a", 1), at("b", 1), at("c", 1)]));
    hosts.show("a", resting(2));
    hosts.silence("b");
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    assert!(woken(&children).await);
    assert_eq!(children.take_due(), due(&["a", "b"]));
    // Once taken, nothing is due until a read finds more.
    assert_eq!(children.take_due(), due(&[]));
}

#[tokio::test]
async fn a_child_held_after_the_pass_listed_is_inspected_again_after_it() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", resting(1));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    // The pass offers nothing while delivery holds nothing, so it reads no
    // Host for it.
    assert!(!reader.widens(&hosts.state));
    children.hold(BTreeMap::from([at("a", 1)]));
    reader.finish(true);
    assert_eq!(children.take_due(), due(&["a"]));
}

#[tokio::test]
async fn a_working_child_read_changed_between_two_passes_is_due_at_once() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", working(2));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([at("a", 2)]));
    let mut host_pass = HostPass::default();
    pass(&hosts, &mut host_pass, &mut reader).await;
    assert_eq!(children.take_due(), due(&[]));
    hosts.probes();

    // Its turn ends before the next pass: the quick read sees it.
    hosts.show("a", resting(3));
    host_pass
        .read_working(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
        .await
        .unwrap();
    assert_eq!(hosts.probes(), vec![vec!["a".to_owned()]]);
    assert!(woken(&children).await);
    assert_eq!(children.take_due(), due(&["a"]));
}

#[tokio::test]
async fn a_child_delivery_stops_holding_drops_its_due_inspection() {
    let mut hosts = FakeHosts::new().await;
    hosts.add("a", OTHER).await;
    hosts.show("a", resting(2));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([at("a", 1)]));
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
    hosts.show("a", resting(1));
    let children = Arc::new(ChildHosts::default());
    let mut reader = children.reader();
    children.hold(BTreeMap::from([at("a", 1)]));
    pass(&hosts, &mut HostPass::default(), &mut reader).await;
    // A read between two passes vouches for nothing.
    reader.finish(false);
    tokio::time::pause();
    tokio::time::advance(VOUCHES_FOR - Duration::from_secs(1)).await;
    assert_eq!(children.take_due(), due(&[]));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(children.take_due(), Due::Every);
}
