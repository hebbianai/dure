use super::*;
use hmux_local_platform::private_storage::validate_directory;
use std::fs;

fn system32(program: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&root).join("System32").join(program)
}

/// Give `path` to `sid` with icacls. Only an elevated test run may.
fn give_owner(path: &Path, sid: &str) -> bool {
    std::process::Command::new(system32("icacls.exe"))
        .arg(path)
        .args(["/setowner", sid, "/L"])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new(system32("cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[test]
fn creates_a_missing_home_and_every_folder_above_it_owner_only() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("profiles").join("dure");
    assert_eq!(
        ensure_application_home(&home).unwrap(),
        ApplicationHome::Created
    );
    validate_directory(&home).unwrap();
    validate_directory(home.parent().unwrap()).unwrap();
    assert_eq!(
        ensure_application_home(&home).unwrap(),
        ApplicationHome::Kept
    );
}

#[test]
fn keeps_a_home_this_account_made_and_leaves_its_acl() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join(".dure");
    fs::create_dir(&home).unwrap();
    assert_eq!(
        ensure_application_home(&home).unwrap(),
        ApplicationHome::Kept
    );
    // Its inherited ACL is left as it is.
    assert!(validate_directory(&home).is_err());
}

/// A folder on the drive itself, where Windows lets every account make files.
fn outside() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("dure-home-")
        .tempdir_in("C:\\")
        .unwrap()
}

fn icacls(path: &Path, arguments: &[&str]) {
    let output = std::process::Command::new(system32("icacls.exe"))
        .arg(path)
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Leaves `path` to this account and `also`, each as icacls has it.
fn only_for_us(path: &Path, also: &[&str]) {
    let us = format!("{}:(OI)(CI)F", std::env::var("USERNAME").unwrap());
    let mut arguments = vec!["/inheritance:r", "/grant:r", &us, "*S-1-5-18:(OI)(CI)F"];
    arguments.extend(also);
    icacls(path, &arguments);
}

#[test]
fn a_home_in_the_profile_is_taken_with_the_list_it_has() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join(".dure");
    fs::create_dir(&home).unwrap();
    icacls(&home, &["/grant", "*S-1-5-32-545:(OI)(CI)RX"]);
    assert_eq!(
        ensure_application_home(&home).unwrap(),
        ApplicationHome::Kept
    );
}

/// The rights and accounts the CLI goes by, in its own test
/// (scripts/app-root-owner.test.mjs).
#[test]
fn outside_the_profile_a_home_is_taken_only_when_nobody_else_can_open_it() {
    let root = outside();
    let judged = |name: &str, list: Option<&[&str]>| {
        let home = root.path().join(name);
        fs::create_dir(&home).unwrap();
        if let Some(also) = list {
            only_for_us(&home, also);
        }
        ensure_application_home(&home)
    };
    let open = |answer| matches!(answer, Err(ApplicationHomeError::OpenToOthers(_)));
    assert!(open(judged("as the drive has it", None)));
    for (index, also) in [
        &[][..],
        &["*S-1-5-32-544:(OI)(CI)F"],
        &["*S-1-3-0:(OI)(CI)(IO)F"],
        &["*S-1-3-4:(OI)(CI)F"],
        // Traverse and read what the folder is, not what is in it.
        &["*S-1-5-32-545:(X,RA,RC,S)"],
    ]
    .into_iter()
    .enumerate()
    {
        let answer = judged(&format!("closed {index}"), Some(also));
        assert_eq!(answer.unwrap(), ApplicationHome::Kept, "{also:?}");
    }
    for right in ["RD", "WD", "AD", "WEA", "DC", "WA", "DE", "WDAC", "WO"] {
        for flags in ["", "(OI)(CI)(IO)"] {
            let entry = format!("*S-1-5-32-545:{flags}({right})");
            let answer = judged(&format!("{right} {}", flags.len()), Some(&[&entry]));
            assert!(open(answer), "{entry}");
        }
    }
}

#[test]
fn a_link_outside_the_profile_is_refused_whatever_it_leads_to() {
    let (root, profile) = (outside(), tempfile::tempdir().unwrap());
    let link = root.path().join("dure");
    junction(&link, profile.path());
    let refused = ensure_application_home(&link).unwrap_err();
    assert!(
        matches!(refused, ApplicationHomeError::LinkOutsideProfile(_)),
        "{refused}"
    );
    // So is one on the way to a home, there yet or not, and one to nothing.
    fs::create_dir(profile.path().join("dure")).unwrap();
    for home in [link.join("dure"), link.join("missing")] {
        let refused = ensure_application_home(&home).unwrap_err();
        assert!(
            matches!(&refused, ApplicationHomeError::LinkOutsideProfile(at) if *at == link),
            "{refused}"
        );
    }
    assert!(!profile.path().join("missing").exists());
    let gone = root.path().join("gone");
    let to_nothing = root.path().join("to nothing");
    fs::create_dir(&gone).unwrap();
    junction(&to_nothing, &gone);
    fs::remove_dir(&gone).unwrap();
    assert!(matches!(
        ensure_application_home(&to_nothing),
        Err(ApplicationHomeError::LinkOutsideProfile(_))
    ));
    // Or one that this account's own link leads through or straight to, also
    // with a `\` at the end.
    let (through, to_it) = (profile.path().join("through"), profile.path().join("to it"));
    junction(&through, &link.join("dure"));
    junction(&to_it, &link);
    for home in [through, to_it, link.join("")] {
        let refused = ensure_application_home(&home).unwrap_err();
        assert!(
            matches!(&refused, ApplicationHomeError::LinkOutsideProfile(at) if *at == link),
            "{home:?}: {refused}"
        );
    }
    // One in the profile leads where this account pointed it.
    let home = profile.path().join(".dure");
    junction(&home, root.path());
    assert!(matches!(
        ensure_application_home(&home),
        Err(ApplicationHomeError::OpenToOthers(_))
    ));
}

#[test]
fn leaves_a_junction_to_a_folder_of_this_account() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("elsewhere");
    fs::create_dir(&target).unwrap();
    let home = root.path().join(".dure");
    junction(&home, &target);
    assert_eq!(
        ensure_application_home(&home).unwrap(),
        ApplicationHome::Linked
    );
    fs::remove_dir(&target).unwrap();
    assert_eq!(
        ensure_application_home(&home).unwrap(),
        ApplicationHome::Linked
    );
}

#[test]
fn refuses_a_home_that_is_not_a_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join(".dure");
    fs::write(&home, b"").unwrap();
    assert!(matches!(
        ensure_application_home(&home),
        Err(ApplicationHomeError::NotAFolder(_))
    ));
}

/// Only an elevated test run can give a folder away.
#[test]
fn outside_the_profile_a_folder_another_account_owns_is_refused() {
    let root = outside();
    let theirs = root.path().join("theirs");
    fs::create_dir(&theirs).unwrap();
    only_for_us(&theirs, &[]);
    if !give_owner(&theirs, "*S-1-5-32-545") {
        eprintln!("skipped: giving a folder away needs an elevated test run");
        return;
    }
    let profile = tempfile::tempdir().unwrap();
    let to_theirs = profile.path().join("to-theirs");
    junction(&to_theirs, &theirs);
    for path in [&theirs, &to_theirs] {
        assert!(matches!(
            ensure_application_home(path),
            Err(ApplicationHomeError::ForeignOwner(_))
        ));
    }
    // What an elevated process makes on Windows Server, and not LocalSystem's.
    assert!(give_owner(&theirs, "*S-1-5-32-544"));
    assert_eq!(
        ensure_application_home(&theirs).unwrap(),
        ApplicationHome::Kept
    );
    assert!(give_owner(&theirs, "*S-1-5-18"));
    assert!(matches!(
        ensure_application_home(&theirs),
        Err(ApplicationHomeError::ForeignOwner(_))
    ));
}

/// The names the CLI compares, in its own test
/// (scripts/app-root-owner.test.mjs).
#[test]
fn the_profile_is_the_same_folder_in_any_case_and_with_a_long_path_prefix() {
    let compared = |path: &str| as_compared(Path::new(path)).unwrap();
    let profile = compared(r"C:\Users\élodie");
    for same in [
        r"C:\Users\ÉLODIE",
        r"c:\USERS\Élodie",
        r"\\?\C:\Users\élodie",
    ] {
        assert_eq!(compared(same), profile, "{same}");
    }
    for other in [r"D:\Users\élodie", r"C:\Users\elodie"] {
        assert_ne!(compared(other), profile, "{other}");
    }
    assert_eq!(
        compared(r"\\?\unc\server\share\me"),
        compared(r"\\SERVER\share\me")
    );
    assert_ne!(compared(r"C:\Users\groß"), compared(r"C:\Users\gross"));
}
