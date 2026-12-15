use super::*;
use crate::{Cli, Command};
use clap::Parser;
use std::fs::File;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

const HOUR: Duration = Duration::from_secs(60 * 60);

fn base() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// A clock well past every fixture install, so nothing counts as recent.
fn later() -> SystemTime {
    base() + 24 * HOUR
}

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

fn new_store() -> (TempDir, Store) {
    let temp = TempDir::new().unwrap();
    fs::create_dir(temp.path().join("versions")).unwrap();
    let store = Store::open(temp.path()).unwrap().unwrap();
    (temp, store)
}

/// A build folder shaped the way `scripts/install-hmux.sh` writes one.
fn install(store: &Store, build_id: &str, installed_at: SystemTime) -> PathBuf {
    let folder = store.versions.join(build_id);
    fs::create_dir_all(folder.join("bin")).unwrap();
    fs::write(
        folder.join("install.json"),
        format!("{{\n  \"schemaVersion\": 1,\n  \"buildId\": \"{build_id}\"\n}}\n"),
    )
    .unwrap();
    fs::write(folder.join("bin/hmux"), b"cli").unwrap();
    fs::write(folder.join("bin/hmux-runtime"), b"runtime").unwrap();
    File::open(&folder)
        .unwrap()
        .set_modified(installed_at)
        .unwrap();
    folder
}

fn link(store: &Store, name: &str, build_id: &str) {
    symlink(format!("versions/{build_id}"), store.root.join(name)).unwrap();
}

fn policy(retain: usize) -> Policy {
    Policy {
        retain,
        max_versions: DEFAULT_MAX_VERSIONS,
        max_bytes: DEFAULT_MAX_BYTES,
        recent_install: RECENT_INSTALL,
    }
}

fn removals(plan: &Plan) -> Vec<&str> {
    plan.removals()
        .map(|build| build.build_id.as_str())
        .collect()
}

fn kept(plan: &Plan, build_id: &str) -> Vec<Keep> {
    plan.builds
        .iter()
        .find(|build| build.build_id == build_id)
        .unwrap()
        .keep
        .iter()
        .copied()
        .collect()
}

fn no_sessions() -> Result<SessionKeeps, Box<dyn Error>> {
    Ok(SessionKeeps::default())
}

#[test]
fn keeps_the_linked_builds_and_the_builds_sessions_need_and_removes_the_rest() {
    let (_temp, store) = new_store();
    for (index, build_id) in [
        "current-build",
        "previous-build",
        "ready-build",
        "live-build",
        "exited-build",
        "stale-build",
    ]
    .into_iter()
    .enumerate()
    {
        install(&store, build_id, base() - seconds(index as u64));
    }
    link(&store, "current", "current-build");
    link(&store, "previous", "previous-build");
    let mut sessions = SessionKeeps::default();
    // A Ready receipt whose Host is gone: its rehost runs this build's hooks.
    sessions
        .observe("ready-build", true, HostProcess::Absent)
        .unwrap();
    // A Starting or Exited session counts only while its Host runs.
    sessions
        .observe("live-build", false, HostProcess::Live)
        .unwrap();
    sessions
        .observe("exited-build", false, HostProcess::Absent)
        .unwrap();
    sessions
        .observe("never-installed", true, HostProcess::Live)
        .unwrap();

    let plan = plan_prune(&store, &sessions, &policy(0), later()).unwrap();

    assert_eq!(removals(&plan), ["exited-build", "stale-build"]);
    assert_eq!(kept(&plan, "current-build"), [Keep::Current]);
    assert_eq!(kept(&plan, "previous-build"), [Keep::Previous]);
    assert_eq!(kept(&plan, "ready-build"), [Keep::DurableReadyReceipt]);
    assert_eq!(kept(&plan, "live-build"), [Keep::LiveHost]);
    assert_eq!(plan.current.as_deref(), Some("current-build"));
    assert_eq!(plan.previous.as_deref(), Some("previous-build"));
    assert!(!plan.budget_unmet);
}

#[test]
fn a_host_that_cannot_be_checked_keeps_its_build_without_counting_as_live() {
    let mut sessions = SessionKeeps::default();
    sessions
        .observe("ready-build", true, HostProcess::Unknown)
        .unwrap();
    sessions
        .observe("starting-build", false, HostProcess::Unknown)
        .unwrap();

    assert_eq!(
        sessions.0["ready-build"],
        BTreeSet::from([
            Keep::DurableReadyReceipt,
            Keep::ProcessLivenessIndeterminate
        ])
    );
    assert_eq!(
        sessions.0["starting-build"],
        BTreeSet::from([Keep::ProcessLivenessIndeterminate])
    );
}

#[test]
fn an_unsafe_build_id_stops_the_prune_only_when_its_session_keeps_it() {
    let mut sessions = SessionKeeps::default();
    sessions
        .observe("../unsafe", false, HostProcess::Absent)
        .unwrap();
    assert!(sessions.0.is_empty());

    let error = sessions
        .observe("../unsafe", true, HostProcess::Absent)
        .unwrap_err();
    assert!(error.to_string().contains("not safe"), "{error}");
}

#[test]
fn retention_keeps_the_most_recently_installed_unused_builds() {
    let (_temp, store) = new_store();
    for index in 0..80_u64 {
        install(
            &store,
            &format!("build-{index:02}"),
            base() + seconds(index),
        );
    }
    link(&store, "current", "build-79");
    link(&store, "previous", "build-78");

    let plan = plan_prune(&store, &SessionKeeps::default(), &policy(2), later()).unwrap();

    assert_eq!(plan.builds.len(), 80);
    assert_eq!(removals(&plan).len(), 76);
    assert_eq!(kept(&plan, "build-77"), [Keep::Retention]);
    assert_eq!(kept(&plan, "build-76"), [Keep::Retention]);
    assert!(removals(&plan).contains(&"build-75"));
    assert!(!plan.budget_unmet);
}

#[test]
fn retention_never_takes_the_kept_builds_past_a_budget() {
    let (_temp, store) = new_store();
    install(&store, "current-build", base());
    install(&store, "previous-build", base() - seconds(1));
    install(&store, "stale-build", base() - seconds(2));
    link(&store, "current", "current-build");
    link(&store, "previous", "previous-build");
    let one_version = Policy {
        max_versions: 1,
        ..policy(2)
    };

    let plan = plan_prune(&store, &SessionKeeps::default(), &one_version, later()).unwrap();

    assert_eq!(removals(&plan), ["stale-build"]);
    assert!(
        plan.budget_unmet,
        "current and previous alone exceed one version"
    );

    let (_temp, store) = new_store();
    let current = install(&store, "current-build", base());
    let newer = install(&store, "newer-unused", base() - seconds(1));
    install(&store, "older-unused", base() - seconds(2));
    link(&store, "current", "current-build");
    let two_builds_of_bytes = Policy {
        max_bytes: tree_bytes(&current).unwrap() + tree_bytes(&newer).unwrap(),
        ..policy(2)
    };

    let plan = plan_prune(
        &store,
        &SessionKeeps::default(),
        &two_builds_of_bytes,
        later(),
    )
    .unwrap();

    assert_eq!(kept(&plan, "newer-unused"), [Keep::Retention]);
    assert_eq!(removals(&plan), ["older-unused"]);
    assert!(!plan.budget_unmet);
}

#[test]
fn a_build_an_install_placed_or_verified_within_the_hour_stays() {
    let (_temp, store) = new_store();
    install(&store, "current-build", base() - 3 * HOUR);
    install(&store, "just-installed", base());
    install(&store, "dated-ahead", base() + HOUR);
    install(&store, "installed-earlier", base() - 2 * HOUR);
    link(&store, "current", "current-build");

    let plan = plan_prune(
        &store,
        &SessionKeeps::default(),
        &policy(0),
        base() + 30 * seconds(60),
    )
    .unwrap();

    assert_eq!(kept(&plan, "just-installed"), [Keep::RecentInstall]);
    assert_eq!(kept(&plan, "dated-ahead"), [Keep::RecentInstall]);
    assert_eq!(removals(&plan), ["installed-earlier"]);
}

#[test]
fn a_link_that_names_no_installed_build_stops_the_prune() {
    let (temp, store) = new_store();
    install(&store, "current-build", base());
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, store.root.join("current")).unwrap();

    let error = plan_prune(&store, &SessionKeeps::default(), &policy(0), later())
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("not an installed build"),
        "{error}"
    );

    let (_temp, store) = new_store();
    install(&store, "current-build", base());
    fs::create_dir(store.root.join("previous")).unwrap();

    let error = plan_prune(&store, &SessionKeeps::default(), &policy(0), later())
        .err()
        .unwrap();
    assert!(error.to_string().contains("not a symlink"), "{error}");
}

#[test]
fn a_folder_the_installer_did_not_write_stops_the_prune() {
    let (_temp, store) = new_store();
    let folder = install(&store, "named-build", base());
    fs::write(
        folder.join("install.json"),
        "{\"schemaVersion\": 1, \"buildId\": \"other-build\"}",
    )
    .unwrap();
    let error = plan_prune(&store, &SessionKeeps::default(), &policy(0), later())
        .err()
        .unwrap();
    assert!(error.to_string().contains("does not describe"), "{error}");

    let (temp, store) = new_store();
    let folder = install(&store, "linked-build", base());
    symlink(temp.path(), folder.join("bin/escape")).unwrap();
    let error = plan_prune(&store, &SessionKeeps::default(), &policy(0), later())
        .err()
        .unwrap();
    assert!(error.to_string().contains("symlink"), "{error}");

    let (_temp, store) = new_store();
    fs::create_dir(store.versions.join("not a build")).unwrap();
    let error = plan_prune(&store, &SessionKeeps::default(), &policy(0), later())
        .err()
        .unwrap();
    assert!(error.to_string().contains("not a build"), "{error}");
}

#[test]
fn applying_takes_each_unused_build_out_of_the_store_before_deleting_it() {
    let (_temp, store) = new_store();
    let current = install(&store, "current-build", base());
    let first = install(&store, "first-unused", base() - seconds(1));
    let second = install(&store, "second-unused", base() - seconds(2));
    link(&store, "current", "current-build");
    let plan = plan_prune(&store, &SessionKeeps::default(), &policy(0), later()).unwrap();

    let removed = remove_unused(&store, &plan, no_sessions).unwrap();

    assert_eq!(removed, ["first-unused", "second-unused"]);
    assert!(current.is_dir());
    assert!(!first.exists() && !second.exists());
    let leftovers: Vec<_> = fs::read_dir(&store.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(REMOVAL_PREFIX))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn a_build_that_came_into_use_while_pruning_stays_and_the_others_go() {
    let (_temp, store) = new_store();
    install(&store, "current-build", base());
    let resumed = install(&store, "resumed-build", base() - seconds(1));
    let relinked = install(&store, "relinked-build", base() - seconds(2));
    let unused = install(&store, "unused-build", base() - seconds(3));
    link(&store, "current", "current-build");
    let plan = plan_prune(&store, &SessionKeeps::default(), &policy(0), later()).unwrap();
    assert_eq!(
        removals(&plan),
        ["relinked-build", "resumed-build", "unused-build"]
    );
    link(&store, "previous", "relinked-build");

    let removed = remove_unused(&store, &plan, || {
        let mut sessions = SessionKeeps::default();
        sessions.observe("resumed-build", true, HostProcess::Absent)?;
        Ok(sessions)
    })
    .unwrap();

    assert_eq!(removed, ["unused-build"]);
    assert!(resumed.is_dir() && relinked.is_dir());
    assert!(!unused.exists());
}

#[test]
fn applying_stops_when_the_census_before_a_removal_fails() {
    let (_temp, store) = new_store();
    install(&store, "current-build", base());
    let candidate = install(&store, "candidate-build", base() - seconds(1));
    link(&store, "current", "current-build");
    let plan = plan_prune(&store, &SessionKeeps::default(), &policy(0), later()).unwrap();

    let error = remove_unused(&store, &plan, || {
        Err(PruneError::new("a session record cannot be read").into())
    })
    .unwrap_err();

    assert!(error.to_string().contains("cannot be read"), "{error}");
    assert!(candidate.is_dir());
}

#[test]
fn a_store_without_builds_plans_nothing_and_a_missing_one_is_no_store() {
    let temp = TempDir::new().unwrap();
    assert!(Store::open(&temp.path().join("missing")).unwrap().is_none());
    let store = Store::open(temp.path()).unwrap().unwrap();

    let plan = plan_prune(&store, &SessionKeeps::default(), &policy(0), later()).unwrap();

    assert!(plan.builds.is_empty());
    assert!(
        remove_unused(&store, &plan, no_sessions)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_interrupted_removal_is_finished_by_the_next_prune() {
    let (temp, store) = new_store();
    let interrupted = store.root.join(".remove.old-build");
    fs::create_dir_all(interrupted.join("bin")).unwrap();
    fs::write(interrupted.join("bin/hmux"), b"cli").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"data").unwrap();
    symlink(&outside, store.root.join(".remove.link")).unwrap();

    store.finish_interrupted_removals();

    assert!(!interrupted.exists());
    assert!(
        fs::symlink_metadata(store.root.join(".remove.link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(outside.join("keep").is_file());
}

#[test]
fn the_mutation_lock_is_exclusive_and_a_held_lock_is_checked() {
    let (_temp, store) = new_store();
    assert!(store.require_held_lock().is_err());

    let lock = MutationLock::acquire(&store).unwrap();
    store.require_held_lock().unwrap();
    let error = MutationLock::acquire(&store).err().unwrap();
    assert!(error.to_string().contains("holds"), "{error}");

    drop(lock);
    assert!(!store.lock_path().exists());
}

#[test]
fn parses_the_prune_command_and_requires_apply_for_a_held_lock() {
    let cli = Cli::try_parse_from([
        "hmux",
        "builds",
        "prune",
        "--apply",
        "--lock-held",
        "--install-root",
        "/fixture/store",
        "--retain",
        "0",
        "--json",
    ])
    .unwrap();
    assert!(cli.json);
    let Command::Builds {
        command: BuildsCommand::Prune(args),
    } = cli.command
    else {
        panic!("expected builds prune");
    };
    assert!(args.apply && args.lock_held);
    assert_eq!(args.retain, 0);
    assert_eq!(args.install_root, Some(PathBuf::from("/fixture/store")));

    assert!(Cli::try_parse_from(["hmux", "builds", "prune", "--lock-held"]).is_err());
}
