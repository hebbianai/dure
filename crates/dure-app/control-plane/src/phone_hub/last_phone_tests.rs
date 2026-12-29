//! Removing the last phone turns the phone connection off (#2485): the relay
//! link ends once that phone had its moment to hear so, and pairing a phone
//! turns it on again.

use super::host_hub::{link_runs, paced, refused, status_of, turn_on_host, turned_on_long_ago};
use super::*;
use dure_phone_hub::own_boxes::UnderWay;
use std::sync::atomic::{AtomicBool, Ordering};

async fn revoke(hub: &PhoneHubService, phone: &Phone) {
    let body = json!({ "schemaVersion": 1, "deviceId": phone.field("deviceId") });
    assert_eq!(operation(hub, REVOKE, body).await["revoked"], true);
}

/// The person removes their phones one after the other. The connection stays
/// for the one that is left and ends after the last, also for the next backend.
/// The relay stays on record, so pairing again works here and now.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn removing_the_last_phone_ends_the_connection() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay).await;
    let (first, last) = (Phone::pair(&service).await, Phone::pair(&service).await);

    revoke(&service, &first).await;
    turned_on_long_ago(&service).await;
    paced(&service).await;
    last.catalog().await;

    revoke(&service, &last).await;
    turned_on_long_ago(&service).await;
    paced(&service).await;
    let off = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(off["relay"]["running"], false);
    assert_eq!(
        off["relay"]["endpoint"], relay,
        "a team may still be founded"
    );
    assert_eq!(off["home"], "hosted", "the computer's identity stays");
    service.shutdown().await;

    let next = hosting(dure_home.path()).await;
    paced(&next).await;
    assert!(!link_runs(&next).await, "an update finds no phone either");
    let body = json!({ "schemaVersion": 1, "label": "My phone" });
    let code = operation(&next, DRAW_CODE, body).await;
    assert_eq!(code["relayEndpoint"], relay);
    wait_registered(&next).await;
    let again = Phone::redeeming(&code, "My phone").await.unwrap();
    turned_on_long_ago(&next).await;
    paced(&next).await;
    again.catalog().await;
    next.shutdown().await;
}

/// The phone that was removed as the last one comes back within the moment the
/// link stays, and hears that it was removed. A phone this computer never knew
/// is not let in, and hears nothing that it could take for that.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn the_last_phone_hears_that_it_was_removed() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    revoke(&service, &phone).await;
    assert_eq!(
        status_of(&service).await["untoldPhones"][0]["deviceId"],
        phone.field("deviceId")
    );
    paced(&service).await;

    let removed = HelloError::Frame(FrameError::Closed).to_string();
    assert_eq!(phone.refused().await, removed);
    until("it is struck off", async || {
        status_of(&service).await["untoldPhones"] == json!([])
    })
    .await;
    let stranger = phone.holding("a token nobody gave out");
    assert_ne!(stranger.refused().await, removed);
    service.shutdown().await;
}

/// Turning the hub on begins a pairing, which an app may do in two steps. The
/// link waits that long for the code or the phone, and no longer: neither keeps
/// the other's time.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hub_turned_on_waits_for_its_phone_and_no_longer() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    paced(&service).await;
    assert!(link_runs(&service).await, "a code may still be drawn");
    let waits = async |service: &PhoneHubService| {
        let hosting = service.hosting.lock().await;
        hosting.as_ref().expect("hosting").wanted_until.is_some()
    };
    assert!(waits(&service).await);
    let phone = Phone::pair(&service).await;
    assert!(!waits(&service).await, "the phone keeps the link up now");
    revoke(&service, &phone).await;
    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(!link_runs(&service).await);
    service.shutdown().await;
}

/// An app that hands its paired phones over turns the hub on for no pairing.
/// Removing the last of them right after ends that wait too.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn removing_the_last_phone_ends_the_wait_for_another() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let relay = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    turn_on(&service, relay["relay"]["endpoint"].as_str().unwrap()).await;
    revoke(&service, &phone).await;
    {
        let hosting = service.hosting.lock().await;
        let hosting = hosting.as_ref().expect("hosting");
        assert!(hosting.wanted_until.is_none());
        assert!(hosting.last_words_until.is_some(), "it still hears of it");
    }
    service.shutdown().await;
}

/// A phone list that can't be read counts as one with a phone: a read error
/// never cuts anybody off.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_phone_list_that_cannot_be_read_keeps_the_link() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let list = dure_home.path().join("phone-hub/hub-devices.json");
    let good = std::fs::read(&list).unwrap();
    service.kept_layout().await.unwrap().publish(work_sidebar());
    service.kept_layout().await.unwrap().flush();
    turned_on_long_ago(&service).await;
    std::fs::remove_file(&list).unwrap();
    paced(&service).await;
    assert!(
        link_runs(&service).await,
        "a list that is gone for a moment"
    );
    crate::private_record::write_bytes(&list, b"{").unwrap();
    paced(&service).await;
    assert!(link_runs(&service).await);
    assert!(
        dure_home
            .path()
            .join("phone-hub/screen-layout.json")
            .exists()
    );
    operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    paced(&service).await;
    assert!(link_runs(&service).await, "also once its home reads broken");

    crate::private_record::write_bytes(&list, &good).unwrap();
    phone.catalog().await;
    service.shutdown().await;
}

/// Team chat has a link and a switch of its own: members still reach this
/// computer when its last phone goes.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn team_chat_stays_when_the_last_phone_goes() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_teams(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    // Members reach it once it hosts an organization.
    operation(&service, team_ops::CREATE, create_request("c-harbor")).await;
    let phone = Phone::pair(&service).await;
    let team_runs = async |service: &PhoneHubService| {
        let hosting = service.hosting.lock().await;
        hosting.as_ref().unwrap().team_link.status().running
    };
    assert!(team_runs(&service).await);

    revoke(&service, &phone).await;
    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(!link_runs(&service).await);
    operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert!(team_runs(&service).await);
    service.shutdown().await;
}

/// What was saved for phones goes with the last one, and the hub goes by none of
/// it when the next backend starts. The open app's sidebar and choices are not
/// asked for again: the next phone gets them.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn what_was_saved_for_phones_goes_with_the_last_one() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    let rules = AlertRules {
        agent_messages: true,
    };
    screen.publish_alert_rules(rules);
    screen.publish_layout(work_sidebar());
    let kept = service.kept_layout().await.unwrap();
    until("the hub took both", async || {
        let hosting = service.hosting.lock().await;
        kept.layout().get() == work_sidebar() && hosting.as_ref().unwrap().alerts.rules() == rules
    })
    .await;
    kept.flush();
    let saved = || {
        ["screen-layout.json", "alerts.json", "box-access.json"]
            .map(|name| dure_home.path().join("phone-hub").join(name).exists())
    };
    assert_eq!(saved(), [true, true, false], "no server is in the sidebar");

    revoke(&service, &phone).await;
    kept.flush();
    assert_eq!(saved(), [false; 3]);

    let next = Phone::pair(&service).await;
    kept.flush();
    assert_eq!(saved(), [true, true, false], "nothing was told twice");
    let layout = next.catalog().await.layout;
    assert_eq!(layout, work_sidebar().to_catalog_layout());
    drop(screen);
    revoke(&service, &next).await;
    service.shutdown().await;

    // As an update finds a computer whose last phone went before it.
    let stale = crate::private_record::write_bytes;
    let home = dure_home.path().join("phone-hub");
    stale(&home.join("screen-layout.json"), b"{}").unwrap();
    stale(&home.join("alerts.json"), b"{}").unwrap();
    let updated = hosting(dure_home.path()).await;
    updated.kept_layout().await.unwrap().flush();
    assert_eq!(saved(), [false; 3]);
    updated.shutdown().await;
}

/// A copied home's phones come once the person turns it on there. Until then
/// nothing that was saved for them is deleted, but how servers are reached is
/// the first computer's.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_copied_home_keeps_what_was_saved_for_its_phones() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    Phone::pair(&service).await;
    service.kept_layout().await.unwrap().publish(work_sidebar());
    service.shutdown().await;
    let copy = host_hub::copied(dure_home.path());
    let home = copy.path().join("phone-hub");
    let servers =
        json!({ "box_access_version": 1, "boxes": [{ "id": "vault", "auth": "password" }] });
    crate::private_record::write(&home.join("box-access.json"), &servers).unwrap();

    let service = hosting(copy.path()).await;
    paced(&service).await;
    service.kept_boxes().await.unwrap().flush();
    assert!(home.join("screen-layout.json").exists());
    assert!(!home.join("box-access.json").exists());
    turn_on(&service, &relay()).await;
    let kept = service.kept_layout().await.unwrap();
    kept.flush();
    assert_eq!(kept.layout().get(), work_sidebar());
    service.shutdown().await;
}

/// A request that is refused begins nothing.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hub_that_may_not_be_turned_on_waits_for_no_phone() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    turned_on_long_ago(&service).await;
    let host = json!({ "schemaVersion": 1, "relayEndpoint": relay(), "host": true });
    service.dispatch(ENABLE, &host).await.unwrap_err();
    paced(&service).await;
    assert!(!link_runs(&service).await);
    service.shutdown().await;
}

/// What was turned off with the last phone stays off when the phone list is then
/// lost or damaged, for the next host too. Pairing turns it on again.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_list_lost_after_the_last_phone_turns_nothing_on() {
    let dure_home = tempfile::tempdir().unwrap();
    let home = dure_home.path().join("phone-hub");
    let (list, note) = (
        home.join("hub-devices.json"),
        home.join("hub-no-phone.json"),
    );
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    assert!(!note.exists());
    service.kept_layout().await.unwrap().publish(work_sidebar());
    revoke(&service, &phone).await;
    assert!(note.exists());
    turned_on_long_ago(&service).await;
    let empty = std::fs::read(&list).unwrap();

    for damaged in [None, Some(b"{".as_slice())] {
        std::fs::remove_file(&list).unwrap();
        if let Some(bytes) = damaged {
            crate::private_record::write_bytes(&list, bytes).unwrap();
        }
        paced(&service).await;
        assert!(!link_runs(&service).await, "{damaged:?}");
        service.kept_layout().await.unwrap().publish(work_sidebar());
        service.kept_layout().await.unwrap().flush();
        assert!(!home.join("screen-layout.json").exists(), "{damaged:?}");
        crate::private_record::write_bytes(&list, &empty).unwrap();
    }
    service.shutdown().await;

    // The next host goes by the note: a crash may have left what was kept.
    std::fs::remove_file(&list).unwrap();
    let left = [home.join("screen-layout.json"), home.join("alerts.json")];
    let noted = std::fs::read(&note).unwrap();
    for with_note in [false, true] {
        std::fs::remove_file(&note).unwrap_or_default();
        if with_note {
            crate::private_record::write_bytes(&note, &noted).unwrap();
        }
        for file in &left {
            crate::private_record::write_bytes(file, b"{}").unwrap();
        }
        let service = hosting(dure_home.path()).await;
        paced(&service).await;
        service.kept_layout().await.unwrap().flush();
        assert!(!link_runs(&service).await);
        for file in &left {
            assert_eq!(file.exists(), !with_note, "{}", file.display());
        }
        service.shutdown().await;
    }
    crate::private_record::write_bytes(&list, &empty).unwrap();

    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    assert!(!note.exists(), "a phone is paired");
    std::fs::remove_file(&list).unwrap();
    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(link_runs(&service).await, "now a lost list ends nothing");
    service.shutdown().await;
}

/// The list may also be lost while the last phone still hears of its removal. A
/// request then finds the home broken, which keeps no link up for nobody.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_home_that_breaks_after_the_last_phone_still_ends_its_link() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    revoke(&service, &phone).await;
    std::fs::remove_file(dure_home.path().join("phone-hub/hub-devices.json")).unwrap();
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["home"], "broken");
    assert!(link_runs(&service).await, "it still hears of it");
    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(!link_runs(&service).await);
    service.shutdown().await;
}

/// A phone that an older backend paired left its note. The list says it better.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_note_that_a_phone_outdates_goes() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    Phone::pair(&service).await;
    service.shutdown().await;
    let note = dure_home.path().join("phone-hub/hub-no-phone.json");
    crate::private_record::write(&note, &json!({ "no_phone_version": 1 })).unwrap();
    let service = hosting(dure_home.path()).await;
    assert!(!note.exists());
    assert!(link_runs(&service).await);
    service.shutdown().await;
}

/// A home whose folder others may read is broken until that is put right. A
/// phone that pairs meanwhile, over the link its code keeps up, is not cut off.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_pairs_while_the_home_is_broken_stays() {
    use std::os::unix::fs::PermissionsExt as _;
    let dure_home = tempfile::tempdir().unwrap();
    let home = dure_home.path().join("phone-hub");
    let mode = |mode| std::fs::set_permissions(&home, std::fs::Permissions::from_mode(mode));
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let label = json!({ "schemaVersion": 1, "label": "My phone" });
    let code = operation(&service, DRAW_CODE, label).await;
    mode(0o755).unwrap();
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["home"], "broken");
    let phone = Phone::redeeming(&code, "My phone").await.unwrap();
    turned_on_long_ago(&service).await;
    // A code that was used counts until its time is over, too.
    service
        .hosting
        .lock()
        .await
        .as_mut()
        .expect("hosting")
        .codes = Arc::default();
    paced(&service).await;
    assert!(link_runs(&service).await);
    mode(0o700).unwrap();
    phone.catalog().await;
    service.shutdown().await;
}

/// A home that lost its record says nothing of its relay. That ends nothing for
/// a paired phone, and keeps nothing for nobody.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_record_that_is_lost_cuts_nobody_off() {
    let dure_home = tempfile::tempdir().unwrap();
    let home = dure_home.path().join("phone-hub");
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let kept = service.kept_layout().await.unwrap();
    kept.publish(work_sidebar());
    kept.flush();
    std::fs::remove_file(home.join("hub-autostart.json")).unwrap();
    operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    paced(&service).await;
    kept.flush();
    assert!(link_runs(&service).await);
    assert!(home.join("screen-layout.json").exists());
    phone.catalog().await;

    revoke(&service, &phone).await;
    turned_on_long_ago(&service).await;
    paced(&service).await;
    kept.flush();
    assert!(!link_runs(&service).await);
    assert!(!home.join("screen-layout.json").exists());
    service.shutdown().await;
}

/// What the hub has under way with a server, and whether it was ended.
async fn under_way(hub: &PhoneHubService) -> (UnderWay, Arc<AtomicBool>) {
    let ended = Arc::new(AtomicBool::new(false));
    let end = Arc::clone(&ended);
    let hosting = hub.hosting.lock().await;
    let reach = &hosting.as_ref().expect("hosting").reach;
    let held = reach.begins(move || end.store(true, Ordering::SeqCst));
    (held.expect("reaching"), ended)
}

/// What is under way with a server ends when the last phone goes, not before, and
/// when the connection is turned off or the backend stops.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn what_is_under_way_with_a_server_ends_with_the_last_phone() {
    let is = |ended: &Arc<AtomicBool>| ended.load(Ordering::SeqCst);
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let (first, last) = (Phone::pair(&service).await, Phone::pair(&service).await);
    let (_held, ended) = under_way(&service).await;
    revoke(&service, &first).await;
    paced(&service).await;
    assert!(!is(&ended), "a phone is left");
    revoke(&service, &last).await;
    assert!(is(&ended), "nobody is left");

    // One that came and went before the hub looked again.
    let short = Phone::pair(&service).await;
    let (_held, ended) = under_way(&service).await;
    service.hosting.lock().await.as_mut().unwrap().no_phone = true;
    revoke(&service, &short).await;
    assert!(is(&ended), "nobody is left");

    // One that left the list by another way, which the hub sees as it looks.
    let other = Phone::pair(&service).await;
    paced(&service).await;
    let (_held, ended) = under_way(&service).await;
    let registry = super::test_support::phone_registry(&service).await;
    let device = other.field("deviceId");
    assert!(registry.revoke(device).unwrap().is_some());
    assert!(!is(&ended));
    paced(&service).await;
    assert!(is(&ended), "nobody is left");

    Phone::pair(&service).await;
    let (_held, ended) = under_way(&service).await;
    operation(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    assert!(is(&ended), "turned off");
    service.shutdown().await;

    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    Phone::pair(&service).await;
    let (_held, ended) = under_way(&service).await;
    service.shutdown().await;
    assert!(is(&ended), "the backend stops");
}

/// The person removes a server's backend (#2245): its own hub gives up every
/// phone, whichever computer paired it, and every code that may still bring one,
/// in one step. Who has not heard of it yet is named until they have, so the
/// person can be told whose phone still lists the server. The server's identity
/// stays, and a phone can be paired again.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn turning_a_hosts_own_hub_off_removes_every_phone() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    let relay = relay();
    turn_on_host(&service, &relay).await;
    let draw = async |label: &str| {
        let body = json!({ "schemaVersion": 1, "label": label });
        operation(&service, DRAW_CODE, body).await
    };
    let mut phones = Vec::new();
    for name in ["Pixel", "iPhone"] {
        let code = draw(name).await;
        phones.push(Phone::redeeming(&code, name).await.unwrap());
    }
    wait_registered(&service).await;
    phones[0].catalog().await;
    let open = draw("Tablet").await;

    let give_up = json!({ "schemaVersion": 1, "host": true });
    let off = operation(&service, DISABLE, give_up.clone()).await;
    assert_eq!(off["devices"], 0);
    assert_eq!(off["hostHub"], true, "the server's identity stays");
    let named = |status: &Value| -> Vec<String> {
        let untold = status["untoldPhones"].as_array().unwrap();
        let label = |phone: &Value| phone["label"].as_str().unwrap().to_owned();
        untold.iter().map(label).collect()
    };
    assert_eq!(named(&off), ["Pixel", "iPhone"]);
    assert!(
        Phone::redeeming(&open, "Tablet").await.is_err(),
        "a code drawn before brings nobody"
    );

    // One comes back and hears of it. A stranger strikes nobody off.
    paced(&service).await;
    let removed = HelloError::Frame(FrameError::Closed).to_string();
    phones[0].holding("a token nobody gave out").refused().await;
    assert_eq!(phones[0].refused().await, removed);
    until("the one that heard is struck off", async || {
        named(&status_of(&service).await) == ["iPhone"]
    })
    .await;

    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(!link_runs(&service).await);
    // Asked again, it is off already, and the other still has not heard.
    let again = operation(&service, DISABLE, give_up).await;
    assert_eq!(named(&again), ["iPhone"]);

    turn_on_host(&service, &relay).await;
    let code = draw("Pixel").await;
    wait_registered(&service).await;
    let back = Phone::redeeming(&code, "Pixel").await.unwrap();
    back.catalog().await;
    service.shutdown().await;
}

/// A hub that can't write to its disk cuts its phones off all the same. The next
/// backend would let them in again, so the answer is an error until that is
/// saved, for one phone and for all of them.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_removal_that_is_not_saved_holds_and_is_an_error() {
    for everyone in [false, true] {
        let dure_home = tempfile::tempdir().unwrap();
        let service = hosting(dure_home.path()).await;
        turn_on_host(&service, &relay()).await;
        let body = json!({ "schemaVersion": 1, "label": "Pixel" });
        let code = operation(&service, DRAW_CODE, body).await;
        let phone = Phone::redeeming(&code, "Pixel").await.unwrap();
        wait_registered(&service).await;
        phone.catalog().await;

        // No write of the list begins while this is no file.
        let lock = dure_home.path().join("phone-hub/hub-devices.lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        let (remove, body) = if everyone {
            (DISABLE, json!({ "schemaVersion": 1, "host": true }))
        } else {
            let device_id = phone.field("deviceId");
            (REVOKE, json!({ "schemaVersion": 1, "deviceId": device_id }))
        };
        for _ in 0..2 {
            assert_eq!(
                refused(&service, remove, body.clone()).await,
                REMOVAL_UNSAVED
            );
        }
        phone.refused().await;
        let devices = async |hub: &PhoneHubService| {
            let listed = operation(hub, DEVICES, json!({ "schemaVersion": 1 })).await;
            listed["devices"].as_array().unwrap().len()
        };
        assert_eq!(devices(&service).await, 0);

        std::fs::remove_dir(&lock).unwrap();
        operation(&service, remove, body).await;
        service.shutdown().await;
        let next = hosting(dure_home.path()).await;
        assert_eq!(devices(&next).await, 0);
        next.shutdown().await;
    }
}

/// Off is off: a server's own hub that was turned on for a code nobody drew
/// waits no longer.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn turning_a_hosts_own_hub_off_ends_the_wait_for_a_code() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on_host(&service, &relay()).await;
    paced(&service).await;
    assert!(link_runs(&service).await);
    let give_up = json!({ "schemaVersion": 1, "host": true });
    operation(&service, DISABLE, give_up).await;
    paced(&service).await;
    assert!(!link_runs(&service).await);
    service.shutdown().await;
}

/// A hub says that its phones are gone only where it could look. Each request
/// names whose hub it means, so an app's switch never gives up a server's phones.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn phones_are_given_up_only_where_they_are_known() {
    let give_up = json!({ "schemaVersion": 1, "host": true });
    let switch = json!({ "schemaVersion": 1 });
    let relay = relay();

    let nothing = tempfile::tempdir().unwrap();
    let service = hosting(nothing.path()).await;
    let status = operation(&service, DISABLE, give_up.clone()).await;
    assert_eq!(status["home"], "absent");
    turn_on(&service, &relay).await;
    Phone::pair(&service).await;
    assert_eq!(refused(&service, DISABLE, give_up.clone()).await, APP_HOME);
    assert_eq!(status_of(&service).await["devices"], 1);
    service.shutdown().await;

    let server = tempfile::tempdir().unwrap();
    let service = hosting(server.path()).await;
    turn_on_host(&service, &relay).await;
    let body = json!({ "schemaVersion": 1, "label": "Pixel" });
    let code = operation(&service, DRAW_CODE, body).await;
    Phone::redeeming(&code, "Pixel").await.unwrap();
    paced(&service).await;
    assert_eq!(refused(&service, DISABLE, switch).await, HOST_HOME);
    assert_eq!(status_of(&service).await["devices"], 1);

    // Its list is lost while it runs, then the whole home can't be read.
    let list = server.path().join("phone-hub/hub-devices.json");
    let kept = std::fs::read(&list).unwrap();
    std::fs::remove_file(&list).unwrap();
    assert_eq!(
        refused(&service, DISABLE, give_up.clone()).await,
        PHONES_UNKNOWN
    );
    service.shutdown().await;
    let broken = hosting(server.path()).await;
    assert_eq!(status_of(&broken).await["home"], "broken");
    assert_eq!(
        refused(&broken, DISABLE, give_up.clone()).await,
        "phone_hub_identity_broken"
    );
    // Put right since, and not read again until now.
    crate::private_record::write_bytes(&list, &kept).unwrap();
    let off = operation(&broken, DISABLE, give_up).await;
    assert_eq!(
        (off["home"].clone(), off["devices"].clone()),
        (json!("hosted"), json!(0))
    );
    assert_eq!(off["untoldPhones"][0]["label"], "Pixel");
    broken.shutdown().await;
}
