use std::time::Duration;

use dure_app::{AgentIdV1, ClientLinkDestinationV1};
use tokio::time::Instant;

use crate::client_link::{Budgets, Kind, Rates, RelayRecipients};

fn agent(id: &str) -> AgentIdV1 {
    AgentIdV1::new(id).unwrap()
}

#[test]
fn a_profile_takes_a_burst_then_one_each_period() {
    let start = Instant::now();
    let mut budgets = Budgets::new(Rates::STANDARD, start);
    for _ in 0..20 {
        assert_eq!(budgets.profile_ready_at(start), start);
        budgets.spend_profile(start);
    }
    assert_eq!(
        budgets.profile_ready_at(start),
        start + Duration::from_secs(5)
    );
    let later = start + Duration::from_secs(5);
    assert_eq!(budgets.profile_ready_at(later), later);
    budgets.spend_profile(later);
    assert_eq!(
        budgets.profile_ready_at(later),
        start + Duration::from_secs(10)
    );
}

#[test]
fn a_profile_spends_no_more_than_its_day() {
    let start = Instant::now();
    let mut budgets = Budgets::new(Rates::STANDARD, start);
    let hour = start + Duration::from_secs(60 * 60);
    let mut spent = 0;
    // Spending whenever the budget allows, for an hour: the short bucket
    // alone would allow 20 + 720.
    let mut now = budgets.profile_ready_at(start);
    while now < hour {
        budgets.spend_profile(now);
        spent += 1;
        now = budgets.profile_ready_at(now);
    }
    // The day's 500, and the one every 172.8 s the day gives back.
    assert!((500..=521).contains(&spent), "spent {spent}");
}

/// One agent's hour allows more in a day than its backend's day does: the
/// backend's day bounds what a single agent gets too.
#[test]
fn a_profiles_day_bounds_a_single_recipient() {
    let start = Instant::now();
    let mut budgets = Budgets::new(Rates::STANDARD, start);
    let one = agent("agent-one");
    let day = start + Duration::from_secs(24 * 60 * 60);
    let mut given = 0;
    let mut now = start;
    while now < day {
        budgets.spend_profile(now);
        budgets.spend_recipient(Kind::Message, &one, now);
        given += 1;
        now = budgets
            .profile_ready_at(now)
            .max(budgets.recipient_ready_at(Kind::Message, &one, now));
    }
    // The day's 500 and the 500 a day gives back; the agent's own hour
    // alone would allow 120 + 2,880.
    assert!((500..=1_000).contains(&given), "given {given}");
}

#[test]
fn a_recipient_takes_six_a_minute_and_120_an_hour() {
    let start = Instant::now();
    let mut budgets = Budgets::new(Rates::STANDARD, start);
    let one = agent("agent-one");
    for _ in 0..6 {
        assert_eq!(
            budgets.recipient_ready_at(Kind::Message, &one, start),
            start
        );
        budgets.spend_recipient(Kind::Message, &one, start);
    }
    assert_eq!(
        budgets.recipient_ready_at(Kind::Message, &one, start),
        start + Duration::from_secs(10)
    );
    // Another recipient has its own.
    let two = agent("agent-two");
    assert_eq!(
        budgets.recipient_ready_at(Kind::Message, &two, start),
        start
    );
    let hour = start + Duration::from_secs(60 * 60);
    let mut given = 6;
    let mut now = budgets.recipient_ready_at(Kind::Message, &one, start);
    while now < hour {
        budgets.spend_recipient(Kind::Message, &one, now);
        given += 1;
        now = budgets.recipient_ready_at(Kind::Message, &one, now);
    }
    // The hour's 120, and the one every 30 s the hour gives back; the
    // minute's alone would allow 6 + 360.
    assert!((120..=240).contains(&given), "given {given}");
}

#[test]
fn a_parents_child_results_have_their_own_budget() {
    let start = Instant::now();
    let mut budgets = Budgets::new(Rates::STANDARD, start);
    let parent = agent("agent-parent");
    // Its messages spent: its children's results still go, 20 at once.
    for _ in 0..6 {
        budgets.spend_recipient(Kind::Message, &parent, start);
    }
    assert!(budgets.recipient_ready_at(Kind::Message, &parent, start) > start);
    for _ in 0..20 {
        assert_eq!(
            budgets.recipient_ready_at(Kind::ChildResult, &parent, start),
            start
        );
        budgets.spend_recipient(Kind::ChildResult, &parent, start);
    }
    assert_eq!(
        budgets.recipient_ready_at(Kind::ChildResult, &parent, start),
        start + Duration::from_secs(5)
    );
    // And its results spent leave its messages as they were.
    assert_eq!(
        budgets.recipient_ready_at(Kind::Message, &parent, start),
        start + Duration::from_secs(10)
    );
}

#[test]
fn a_page_read_past_the_budget_is_paid_for_before_the_next() {
    let start = Instant::now();
    let mut budgets = Budgets::new(Rates::STANDARD, start);
    // 20 at once, then a page of 16 with nothing left.
    for _ in 0..36 {
        budgets.spend_profile(start);
    }
    assert_eq!(
        budgets.profile_ready_at(start),
        start + Duration::from_secs(5 * 17)
    );
    let paid = start + Duration::from_secs(5 * 17);
    assert_eq!(budgets.profile_ready_at(paid), paid);
}

/// An agent on B is known by B's place, not by the backend its profile
/// expects, which every backend names alike: one name at two places is
/// two budgets, and one place is one budget whatever its profile
/// expects.
#[test]
fn an_agent_on_b_is_known_by_bs_place() {
    let start = Instant::now();
    let mut recipients = RelayRecipients::new(Rates::STANDARD);
    let at = |host: &str, backend_id: &str| ClientLinkDestinationV1 {
        host: host.into(),
        port: 22,
        user: "dev".into(),
        endpoint: "unix /home/dev/.dure/backend.sock".into(),
        backend_id: backend_id.into(),
    };
    let one = agent("agent-b-1");
    for _ in 0..6 {
        assert_eq!(
            recipients.ready_at(&at("gpu.example.test", "dure-local"), &one, start),
            start
        );
        recipients.spend(&at("gpu.example.test", "dure-local"), &one, start);
    }
    assert!(recipients.ready_at(&at("gpu.example.test", "dure-local"), &one, start) > start);
    assert!(recipients.ready_at(&at("gpu.example.test", "elsewhere"), &one, start) > start);
    assert_eq!(
        recipients.ready_at(&at("ci.example.test", "dure-local"), &one, start),
        start
    );
}

/// A relay given before B was updated and one given after it name two
/// sockets of one Dure home: the agent there has one budget for both.
#[test]
fn an_agent_on_b_has_one_budget_across_an_update_of_b() {
    let start = Instant::now();
    let mut recipients = RelayRecipients::new(Rates::STANDARD);
    let serving = |generation: &str| ClientLinkDestinationV1 {
        host: "gpu.example.test".into(),
        port: 22,
        user: "dev".into(),
        endpoint: format!(
            "unix /tmp/d.1000/b.aaaaaaaaaaaaaaaa/{}",
            dure_app::generation_socket_name(generation)
        ),
        backend_id: "dure-local".into(),
    };
    let one = agent("agent-b-1");
    for _ in 0..6 {
        recipients.spend(&serving("local-v1-before"), &one, start);
    }
    assert!(recipients.ready_at(&serving("local-v1-after"), &one, start) > start);
}
