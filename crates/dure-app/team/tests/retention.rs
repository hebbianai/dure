//! Retention: who sets it, which one holds, and what a sweep removes.

mod support;

use dure_team::conversation::{DeliveryState, Message, Range, Visibility};
use dure_team::file::Received;
use dure_team::host::{Answer, Command, Event, HostFacts, Query, Refusal, Reply};
use dure_team::id::{AttachmentId, ClientId, PrincipalId};
use dure_team::identity::MessageName;
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason};
use dure_team::retention::{
    MAX_PURGED_AT_ONCE, MIN_RETENTION_AGE_MS, Retention, UNATTACHED_FOR_MS,
};
use support::world::{NOW, World, caller, conversation, principal, row_on};

const HOUR: i64 = MIN_RETENTION_AGE_MS;

fn keeps(max_age_ms: Option<i64>, max_count: Option<u64>) -> Option<Retention> {
    Some(Retention {
        max_age_ms,
        max_count,
        hold: false,
    })
}

fn retention(id: Option<&str>, to: Option<Retention>) -> Command {
    Command::SetRetention {
        conversation: id.map(conversation),
        to,
    }
}

/// Mina's `bot`, seated in `general` and allowed to add files there: no person
/// posts any in a team yet.
fn uploader_bot(world: &mut World) -> PrincipalId {
    let bot = world.register("prn-mina", "bot", None);
    world.seat("prn-mina", "general", &bot).expect("seated");
    let uploads = row_on("r-bot-uploads", &bot, "agent.uploader", "general");
    world.host.policy_facts().add_row(uploads);
    bot
}

fn upload(client: &str) -> Command {
    Command::Upload {
        conversation: conversation("general"),
        name: "plan.png".to_string(),
        received: Received {
            media_type: "image/png".to_string(),
            bytes: 1_024,
            sha256: "ab".repeat(32),
        },
        client_id: ClientId::new(client).expect("valid"),
    }
}

fn uploaded(reply: Result<Reply, LinkRefusal>) -> AttachmentId {
    match reply {
        Ok(Reply::Uploaded { attachment }) => attachment,
        other => panic!("a kept file: {other:?}"),
    }
}

/// A post with one file.
fn carrying(world: &mut World, body: &str, file: &AttachmentId) -> Command {
    let mut post = world.message("general", None, body, &[]);
    if let Command::Post { attachments, .. } = &mut post {
        attachments.push(file.clone());
    }
    post
}

fn seqs(world: &World, person: &str, id: &str) -> Vec<u64> {
    let timeline = Query::Timeline {
        conversation: conversation(id),
        range: Range::Latest,
        limit: 200,
    };
    match world.ask(person, timeline) {
        Ok(Answer::Messages(page)) => page.messages.iter().map(|message| message.seq).collect(),
        other => panic!("a page of messages: {other:?}"),
    }
}

/// Sweeps until a sweep removes nothing more, and says how many sweeps
/// removed something.
fn sweep_all(world: &mut World, now_ms: i64) -> usize {
    let mut sweeps = 0;
    while world.host.sweep(&world.policy, now_ms) > 0 {
        sweeps += 1;
        assert!(sweeps < 50, "a sweep that never ends");
    }
    sweeps
}

/// Two open channels Theo joined. In each, one message an hour for five
/// hours, the first at `NOW`.
fn spoken() -> World {
    let mut world = World::harbor();
    for channel in ["general", "side"] {
        world.channel("prn-mina", channel, Visibility::Open);
        world.join("prn-theo", channel);
        for hour in 0..5 {
            let message = world.message(channel, None, &format!("hour {hour}"), &[]);
            world
                .run_at("prn-mina", NOW + hour * HOUR, message)
                .expect("posted");
        }
    }
    world
}

#[test]
fn only_who_manages_the_organization_sets_how_long_messages_are_kept() {
    let mut world = spoken();
    let a_day = keeps(Some(24 * HOUR), None);
    assert_eq!(
        world.run("prn-theo", retention(None, a_day)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    let mut unattested = caller("prn-mina");
    unattested.context.attested = Attested::No;
    assert_eq!(
        world
            .host
            .run(&world.policy, &unattested, &retention(None, a_day)),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );
    let written = world.host.written();
    for (command, refusal) in [
        (
            retention(Some("nowhere"), a_day),
            Refusal::UnknownConversation,
        ),
        (
            retention(None, keeps(Some(HOUR - 1), None)),
            Refusal::InvalidRetention("age_too_short".into()),
        ),
        (
            retention(Some("general"), keeps(None, Some(0))),
            Refusal::InvalidRetention("keeps_nothing".into()),
        ),
    ] {
        assert_eq!(
            world.run("prn-mina", command.clone()),
            Err(refusal),
            "{command:?}"
        );
    }
    assert_eq!(world.host.written(), written);

    // Setting writes the retention, and one count against what one
    // person changes. Setting the same again, or removing what is not
    // set, writes nothing.
    assert_eq!(
        world.run("prn-mina", retention(None, a_day)),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written + 2);
    assert_eq!(
        world.run("prn-mina", retention(None, a_day)),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.run("prn-mina", retention(Some("side"), None)),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written + 2);

    // Everyone who lists a conversation sees how long its messages are
    // kept: its own retention, or else the organization's.
    let two = keeps(None, Some(2));
    world
        .run("prn-mina", retention(Some("side"), two))
        .expect("set");
    for person in ["prn-theo", "prn-vera"] {
        let kept: Vec<Option<Retention>> = world
            .listed(person)
            .iter()
            .map(|listed| listed.retention)
            .collect();
        assert_eq!(kept, [a_day, two], "{person}");
    }
    world
        .run("prn-mina", retention(None, None))
        .expect("removed");
    let kept: Vec<Option<Retention>> = world
        .listed("prn-theo")
        .iter()
        .map(|listed| listed.retention)
        .collect();
    assert_eq!(kept, [None, two]);
}

#[test]
fn a_sweep_removes_what_the_retention_no_longer_keeps() {
    let mut world = spoken();
    // Nothing is set: nothing is ever removed.
    assert_eq!(sweep_all(&mut world, NOW + 1_000 * HOUR), 0);

    // The organization keeps three hours. Five hours and a moment after
    // the first message, the first two of each conversation are older.
    world
        .run("prn-mina", retention(None, keeps(Some(3 * HOUR), None)))
        .expect("set");
    let now = NOW + 4 * HOUR + 1;
    assert_eq!(sweep_all(&mut world, now), 1);
    for channel in ["general", "side"] {
        assert_eq!(seqs(&world, "prn-theo", channel), [3, 4, 5], "{channel}");
    }
    // Exactly as old as it may be is kept, and a moment older is not.
    assert_eq!(sweep_all(&mut world, NOW + 5 * HOUR), 0);
    assert_eq!(sweep_all(&mut world, NOW + 5 * HOUR + 1), 1);
    assert_eq!(seqs(&world, "prn-theo", "general"), [4, 5]);

    // A conversation's own retention holds there in place of the
    // organization's: this one keeps its newest message only, and that one
    // everything.
    world
        .run("prn-mina", retention(Some("general"), keeps(None, Some(1))))
        .expect("set");
    world
        .run(
            "prn-mina",
            retention(Some("side"), Some(Retention::default())),
        )
        .expect("set");
    assert_eq!(sweep_all(&mut world, NOW + 100 * HOUR), 1);
    assert_eq!(seqs(&world, "prn-theo", "general"), [5]);
    assert_eq!(seqs(&world, "prn-theo", "side"), [4, 5]);

    // What is gone is gone for everyone, and the conversation says up to
    // where. A new message takes the next number: none is used twice.
    let general = world
        .host
        .conversation(&conversation("general"))
        .expect("the conversation");
    assert_eq!((general.purged_through, general.last_seq), (4, 5));
    assert_eq!(world.host.message(&conversation("general"), 4), None);
    let next = world.message("general", None, "after the sweep", &[]);
    assert_eq!(
        world.run_at("prn-mina", NOW + 100 * HOUR, next),
        Ok(Reply::Posted {
            seq: 6,
            not_delivered: Vec::new(),
        })
    );
}

#[test]
fn a_hold_stops_all_removal_until_it_is_lifted() {
    let mut world = spoken();
    let held = Some(Retention {
        max_age_ms: Some(HOUR),
        max_count: Some(1),
        hold: true,
    });
    world.run("prn-mina", retention(None, held)).expect("set");
    assert_eq!(sweep_all(&mut world, NOW + 100 * HOUR), 0);
    assert_eq!(seqs(&world, "prn-theo", "general"), [1, 2, 3, 4, 5]);
    // A conversation's own hold holds there, whatever its organization
    // removes.
    let side_held = Some(Retention {
        hold: true,
        ..Retention::default()
    });
    world
        .run("prn-mina", retention(Some("side"), side_held))
        .expect("held");
    world
        .run("prn-mina", retention(None, keeps(None, Some(1))))
        .expect("the hold is lifted");
    assert_eq!(sweep_all(&mut world, NOW + 100 * HOUR), 1);
    assert_eq!(seqs(&world, "prn-theo", "general"), [5]);
    assert_eq!(seqs(&world, "prn-theo", "side"), [1, 2, 3, 4, 5]);

    // And the organization's hold holds every conversation, one that set
    // something for itself too: a hold stops all removal.
    world
        .run("prn-mina", retention(Some("side"), keeps(None, Some(1))))
        .expect("set");
    world
        .run(
            "prn-mina",
            retention(
                None,
                Some(Retention {
                    hold: true,
                    ..Retention::default()
                }),
            ),
        )
        .expect("held");
    assert_eq!(sweep_all(&mut world, NOW + 100 * HOUR), 0);
    assert_eq!(seqs(&world, "prn-theo", "side"), [1, 2, 3, 4, 5]);
    // Whoever reads the conversation is told it is held.
    let listed = world.listed("prn-theo");
    let side = listed
        .iter()
        .find(|listed| listed.conversation.id == conversation("side"))
        .expect("listed");
    assert_eq!(
        side.retention,
        Some(Retention {
            max_age_ms: None,
            max_count: Some(1),
            hold: true,
        })
    );
    // Lifted, the conversation's own holds again.
    world
        .run("prn-mina", retention(None, None))
        .expect("lifted");
    assert_eq!(sweep_all(&mut world, NOW + 100 * HOUR), 1);
    assert_eq!(seqs(&world, "prn-theo", "side"), [5]);
}

#[test]
fn a_sweep_removes_a_batch_at_a_time_and_tells_who_reads() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    let many = 2 * MAX_PURGED_AT_ONCE + 10;
    for nth in 0..many {
        world.post("prn-mina", "general", None, &format!("message {nth}"), &[]);
    }
    world.post("prn-mina", "plans", None, "one", &[]);
    world.post("prn-mina", "plans", None, "two", &[]);
    let cursor = world.host.log_head();
    world
        .run("prn-mina", retention(None, keeps(None, Some(1))))
        .expect("set");

    // Three sweeps for the long conversation: two full batches, then the
    // rest. The short one is done in the first.
    assert_eq!(world.host.sweep(&world.policy, NOW), 4);
    let general = |world: &World| {
        world
            .host
            .conversation(&conversation("general"))
            .expect("the conversation")
            .purged_through
    };
    assert_eq!(general(&world), MAX_PURGED_AT_ONCE);
    assert_eq!(world.host.sweep(&world.policy, NOW), 2);
    assert_eq!(general(&world), 2 * MAX_PURGED_AT_ONCE);
    assert_eq!(world.host.sweep(&world.policy, NOW), 2);
    assert_eq!(general(&world), many - 1);
    assert_eq!(world.host.sweep(&world.policy, NOW), 0);

    // Whoever reads a conversation is told up to where its messages are
    // gone, and nobody else is.
    let purged = |world: &World, person: &str| -> Vec<String> {
        let watched = match world.ask(
            person,
            Query::Watch {
                after: cursor,
                limit: 200,
            },
        ) {
            Ok(Answer::Watched(watched)) => watched,
            other => panic!("watched: {other:?}"),
        };
        watched
            .events
            .iter()
            .filter_map(|sent| match &sent.event {
                Event::Purged {
                    conversation,
                    through,
                } => Some(format!("{conversation} {through}")),
                _ => None,
            })
            .collect()
    };
    let last = many - 1;
    assert_eq!(
        purged(&world, "prn-mina"),
        [
            format!("general {MAX_PURGED_AT_ONCE}"),
            "plans 1".to_string(),
            format!("general {}", 2 * MAX_PURGED_AT_ONCE),
            format!("general {last}"),
        ]
    );
    assert_eq!(purged(&world, "prn-theo").len(), 3);
    // What was removed unread is no longer counted as unread.
    let unread: Vec<u64> = world
        .listed("prn-theo")
        .iter()
        .map(|listed| listed.unread)
        .collect();
    assert_eq!(unread, [1]);
}

#[test]
fn whoever_had_nothing_left_to_read_after_a_sweep_has_read_what_they_write() {
    let mut world = spoken();
    let unread = |world: &World| {
        world
            .listed("prn-theo")
            .iter()
            .find(|listed| listed.conversation.id == conversation("general"))
            .expect("listed")
            .unread
    };
    // Theo read the first three of five. Then all five are swept away.
    let read = Command::MarkRead {
        conversation: conversation("general"),
        seq: 3,
    };
    world.run("prn-theo", read).expect("marked");
    assert_eq!(unread(&world), 2);
    world
        .run(
            "prn-mina",
            retention(Some("general"), keeps(Some(HOUR), None)),
        )
        .expect("set");
    assert_eq!(sweep_all(&mut world, NOW + 100 * HOUR), 1);
    assert_eq!(seqs(&world, "prn-theo", "general"), [0u64; 0]);
    assert_eq!(unread(&world), 0);
    // What was removed unread is not there to read any more. So he had
    // read everything, and what he writes himself is read too.
    let own = world.message("general", None, "anyone here?", &[]);
    world
        .run_at("prn-theo", NOW + 100 * HOUR, own)
        .expect("posted");
    assert_eq!(unread(&world), 0);
    // Someone else's message after that is unread, as ever.
    let theirs = world.message("general", None, "here", &[]);
    world
        .run_at("prn-mina", NOW + 100 * HOUR, theirs)
        .expect("posted");
    assert_eq!(unread(&world), 1);
}

#[test]
fn a_sweep_removes_with_a_message_everything_it_carried() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    uploader_bot(&mut world);
    let attachment = uploaded(world.as_agent("prn-mina", "bot", NOW, upload("u-1")));
    // A message with a file, a reaction, a delivery and a follower of its
    // thread.
    let mut post = carrying(&mut world, "the plan", &attachment);
    if let Command::Post { mentions, .. } = &mut post {
        mentions.push(lead.clone());
    }
    world
        .as_agent("prn-mina", "bot", NOW, post)
        .expect("posted");
    let react = Command::React {
        conversation: conversation("general"),
        seq: 1,
        emoji: "👍".to_string(),
        on: true,
    };
    world.run("prn-mina", react).expect("given");
    world.post("prn-mina", "general", Some(1), "a reply", &[]);
    world.post("prn-mina", "general", None, "the newest", &[]);
    assert_eq!(world.host.stored_kibibytes(&principal("prn-mina")), 1);
    // One to the lead it names, and one of the reply to the bot that began the
    // thread.
    assert_eq!(world.host.deliveries().count(), 2);

    world
        .run("prn-mina", retention(None, keeps(None, Some(1))))
        .expect("set");
    assert_eq!(sweep_all(&mut world, NOW), 1);
    assert_eq!(seqs(&world, "prn-theo", "general"), [3]);
    // The file and its bytes and who followed the thread are gone with
    // it. The delivery made of it has lost its copy of the text and stays
    // as a record: the lead's turn may still name it as what it started
    // with, and is not left unable to act.
    assert_eq!(
        world.host.upload(&conversation("general"), &attachment),
        None
    );
    assert_eq!(world.host.stored_kibibytes(&principal("prn-mina")), 0);
    let kept: Vec<String> = world
        .host
        .deliveries()
        .map(|delivery| format!("{} {:?}", delivery.seq, delivery.body))
        .collect();
    assert_eq!(kept, ["1 \"\"", "2 \"\""]);
    // It had not been sent yet. With its message gone there is no text to
    // deliver and no thread to answer in: it is closed, not sent empty.
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let states: Vec<DeliveryState> = world
        .host
        .deliveries()
        .map(|delivery| delivery.state)
        .collect();
    assert_eq!(states, [DeliveryState::Cancelled; 2]);
    assert_eq!(
        world
            .host
            .follows(&principal("prn-mina"), &conversation("general"), 1),
        None
    );
    // And a reply to what is gone has nothing to reply to.
    let late = world.message("general", Some(1), "too late", &[]);
    assert_eq!(world.run("prn-theo", late), Err(Refusal::UnknownMessage));
}

#[test]
fn a_file_no_message_carries_is_removed_after_a_day() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    uploader_bot(&mut world);
    let kept = |world: &World| world.host.stored_kibibytes(&principal("prn-mina"));
    let attachment = uploaded(world.as_agent("prn-mina", "bot", NOW, upload("u-1")));
    world.run("prn-mina", upload("u-2")).expect("uploaded");
    let post = carrying(&mut world, "carried", &attachment);
    world
        .as_agent("prn-mina", "bot", NOW, post)
        .expect("posted");
    assert_eq!(kept(&world), 2);

    // A day after it was received it is still there. A moment later it is
    // gone, and the one a message carries is not.
    assert_eq!(sweep_all(&mut world, NOW + UNATTACHED_FOR_MS), 0);
    assert_eq!(sweep_all(&mut world, NOW + UNATTACHED_FOR_MS + 1), 1);
    assert_eq!(kept(&world), 1);
    assert_eq!(sweep_all(&mut world, NOW + 100 * UNATTACHED_FOR_MS), 0);

    // A hold stops this removal too.
    world.run("prn-mina", upload("u-3")).expect("uploaded");
    let held = Some(Retention {
        hold: true,
        ..Retention::default()
    });
    world.run("prn-mina", retention(None, held)).expect("held");
    assert_eq!(sweep_all(&mut world, NOW + 100 * UNATTACHED_FOR_MS), 0);
    assert_eq!(kept(&world), 2);
}

/// A thread outlives its first message. A mark of it stays, with nothing in it
/// but what the replies name it by, so that whoever wrote one can change it
/// and, above all, delete it. The mark goes with the last of them.
#[test]
fn a_thread_goes_on_when_its_first_message_is_swept_away() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    for person in ["prn-theo", "prn-zoe"] {
        world.join(person, "general");
    }
    let general = conversation("general");
    let zoe = principal("prn-zoe");
    let alone = world.post("prn-mina", "general", None, "nobody replies", &[]);
    let root = world.post("prn-theo", "general", None, "the launch?", &[&zoe]);
    // Theo began it and does not want to hear more of it.
    let no_more = Command::FollowThread {
        conversation: general.clone(),
        seq: root,
        on: false,
    };
    world.run("prn-theo", no_more).expect("said");
    let react = Command::React {
        conversation: general.clone(),
        seq: root,
        emoji: "+1".to_string(),
        on: true,
    };
    world.run("prn-zoe", react).expect("given");
    let early = world.post("prn-mina", "general", Some(root), "soon", &[]);
    let reply = world.post("prn-zoe", "general", Some(root), "on the ninth", &[]);
    let before = world.host.message(&general, root).expect("the first one");
    world
        .run("prn-mina", retention(None, keeps(None, Some(1))))
        .expect("set");
    sweep_all(&mut world, NOW + 5);

    assert_eq!(world.host.message(&general, alone), None);
    assert_eq!(world.host.message(&general, early), None);
    let mark = world.host.message(&general, root).expect("a mark");
    let only_its_name = Message {
        replies: 1,
        ..Message {
            body: String::new(),
            mentions: Vec::new(),
            reactions: Vec::new(),
            deleted_at_ms: Some(NOW + 5),
            sent_at_ms: None,
            signed: None,
            ..before.clone()
        }
    };
    assert_eq!(mark, only_its_name);
    assert_eq!(MessageName::of(&mark), MessageName::of(&before));
    let follows = world.host.follows(&principal("prn-theo"), &general, root);
    assert_eq!(follows, Some(false));
    // It is where the thread is found.
    assert_eq!(seqs(&world, "prn-theo", "general"), [root]);

    // Zoe's app signs over the mark what it signed over the message.
    let edit = Command::Edit {
        conversation: general.clone(),
        seq: reply,
        body: "on the tenth".to_string(),
        signed: None,
    };
    assert_eq!(world.run("prn-zoe", edit), Ok(Reply::Done));
    let delete = Command::Delete {
        conversation: general.clone(),
        seq: reply,
        signed: None,
    };
    assert_eq!(world.run("prn-zoe", delete.clone()), Ok(Reply::Done));
    let deleted = world.host.message(&general, reply).expect("its place");
    assert_eq!(deleted.body, "");
    assert!(deleted.signed.is_some(), "her word that she deleted it");
    // Nobody changes the mark, its author included.
    let mut its_own = delete;
    if let Command::Delete { seq, .. } = &mut its_own {
        *seq = root;
    }
    assert_eq!(world.run("prn-theo", its_own), Err(Refusal::UnknownMessage));

    // Another reply, and the thread is kept for that one.
    let later = world.post("prn-theo", "general", Some(root), "noted", &[]);
    sweep_all(&mut world, NOW + 9);
    assert_eq!(world.host.message(&general, reply), None);
    let mark = world.host.message(&general, root).expect("a mark");
    assert_eq!((mark.replies, mark.deleted_at_ms), (1, Some(NOW + 5)));
    world.post("prn-mina", "general", None, "something else", &[]);
    sweep_all(&mut world, NOW + 9);
    assert_eq!(world.host.message(&general, later), None);
    assert_eq!(world.host.message(&general, root), None);
}

/// The same for a thread that an agent began, which nobody signed. The file it
/// came with is gone.
#[test]
fn a_thread_that_an_agent_began_goes_on_too() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-zoe", "general");
    let general = conversation("general");
    let bot = uploader_bot(&mut world);
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    let attachment = uploaded(world.as_agent("prn-mina", "bot", NOW, upload("u-1")));
    let mut post = carrying(&mut world, "ready to ship?", &attachment);
    if let Command::Post { mentions, .. } = &mut post {
        mentions.push(lead);
    }
    world
        .as_agent("prn-mina", "bot", NOW, post)
        .expect("posted");
    let reply = world.post("prn-zoe", "general", Some(1), "yes, do it", &[]);
    world
        .run("prn-mina", retention(None, keeps(None, Some(1))))
        .expect("set");
    sweep_all(&mut world, NOW);
    let mark = world.host.message(&general, 1).expect("a mark");
    assert_eq!((mark.author, mark.device), (bot, None));
    assert_eq!((mark.body.as_str(), mark.attachments.len()), ("", 0));
    // Nor does what was delivered of it keep the text.
    let of_it = world.host.deliveries().find(|delivery| delivery.seq == 1);
    assert_eq!(of_it.expect("to the lead").body, "");
    assert_eq!(world.host.upload(&general, &attachment), None);
    let edit = Command::Edit {
        conversation: general.clone(),
        seq: reply,
        body: "no, wait".to_string(),
        signed: None,
    };
    assert_eq!(world.run("prn-zoe", edit), Ok(Reply::Done));
    let delete = Command::Delete {
        conversation: general,
        seq: reply,
        signed: None,
    };
    assert_eq!(world.run("prn-zoe", delete), Ok(Reply::Done));
}

/// A reply that was deleted still names its thread, until it goes itself. A
/// thread with the same number in another channel keeps nothing here.
#[test]
fn a_mark_stays_for_the_replies_of_its_own_thread_and_no_others() {
    let mut world = World::harbor();
    for channel in ["general", "side"] {
        world.channel("prn-mina", channel, Visibility::Open);
        world.join("prn-zoe", channel);
        world.post("prn-mina", channel, None, "a question", &[]);
        world.post("prn-zoe", channel, Some(1), "an answer", &[]);
    }
    // Over there the thread goes on for longer than anything lasts here.
    for _ in 0..3 {
        world.post("prn-zoe", "side", Some(1), "and another", &[]);
    }
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: 2,
        signed: None,
    };
    world.run("prn-zoe", delete.clone()).expect("deleted");
    let sweeps = |world: &mut World, id: &str, newest: u64| {
        let kept = retention(Some(id), keeps(None, Some(newest)));
        world.run("prn-mina", kept).expect("set");
        sweep_all(world, NOW);
    };
    sweeps(&mut world, "general", 1);
    let general = conversation("general");
    assert!(world.host.message(&general, 1).is_some(), "a mark");
    // A new message, and the deleted reply goes. The other thread is whole.
    world.post("prn-mina", "general", None, "something else", &[]);
    sweep_all(&mut world, NOW);
    assert_eq!(world.host.message(&general, 1), None);
    let side = world.host.message(&conversation("side"), 1);
    assert_eq!(side.expect("the question").body, "a question");
}

/// What retention left goes by its own time. A mark of a message from a clock
/// that was ahead keeps nothing after it.
#[test]
fn a_mark_holds_up_no_removal_by_age() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let ahead = world.message("general", None, "the clock is ahead", &[]);
    world
        .run_at("prn-mina", NOW + 100 * HOUR, ahead)
        .expect("posted");
    world.post("prn-theo", "general", Some(1), "a reply", &[]);
    world.post("prn-theo", "general", None, "the third", &[]);
    let both = retention(None, keeps(Some(MIN_RETENTION_AGE_MS), Some(2)));
    world.run("prn-mina", both).expect("set");
    sweep_all(&mut world, NOW);
    let general = conversation("general");
    assert!(world.host.message(&general, 1).is_some(), "a mark");
    sweep_all(&mut world, NOW + MIN_RETENTION_AGE_MS + HOUR);
    for seq in 1..=3 {
        assert_eq!(world.host.message(&general, seq), None, "{seq}");
    }
}

/// Sending a reply again says where it is, also when the message it replies
/// to was swept away since.
#[test]
fn a_reply_that_is_sent_again_is_posted_once_though_its_root_is_gone() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let root = world.post("prn-mina", "general", None, "a question", &[]);
    let reply = world.message("general", Some(root), "an answer", &[]);
    let first = world.run("prn-mina", reply.clone()).expect("posted");
    world
        .run("prn-mina", retention(None, keeps(None, Some(1))))
        .expect("set");
    sweep_all(&mut world, NOW);
    let root = world.host.message(&conversation("general"), root);
    assert_eq!(root.expect("a mark").body, "");
    let written = world.host.written();
    assert_eq!(world.run("prn-mina", reply), Ok(first));
    assert_eq!(world.host.written(), written);
}
