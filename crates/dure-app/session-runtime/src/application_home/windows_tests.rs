use super::*;
use hmux_local_platform::private_storage::{PathOwner, validate_directory};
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

/// Only an elevated test run can give a folder or a junction away.
#[test]
fn refuses_a_folder_or_junction_another_account_owns() {
    let root = tempfile::tempdir().unwrap();
    let theirs = root.path().join("theirs");
    fs::create_dir(&theirs).unwrap();
    if !give_owner(&theirs, "*S-1-5-32-545") {
        eprintln!("skipped: giving a folder away needs an elevated test run");
        return;
    }
    assert!(matches!(
        ensure_application_home(&theirs),
        Err(ApplicationHomeError::ForeignOwner(_))
    ));
    let to_theirs = root.path().join("to-theirs");
    junction(&to_theirs, &theirs);
    assert!(matches!(
        ensure_application_home(&to_theirs),
        Err(ApplicationHomeError::ForeignOwner(_))
    ));

    let mine = root.path().join("mine");
    fs::create_dir(&mine).unwrap();
    let made_by_them = root.path().join("made-by-them");
    junction(&made_by_them, &mine);
    assert!(give_owner(&made_by_them, "*S-1-5-32-545"));
    assert_eq!(
        hmux_local_platform::private_storage::path_owner(&made_by_them, false)
            .unwrap()
            .owner,
        PathOwner::Other
    );
    assert!(matches!(
        ensure_application_home(&made_by_them),
        Err(ApplicationHomeError::ForeignOwner(_))
    ));

    // What an elevated process makes on Windows Server.
    let administrators = root.path().join("administrators");
    fs::create_dir(&administrators).unwrap();
    assert!(give_owner(&administrators, "*S-1-5-32-544"));
    assert_eq!(
        ensure_application_home(&administrators).unwrap(),
        ApplicationHome::Kept
    );
    // LocalSystem may own a link, as root may on Unix, but not the home.
    let systems = root.path().join("systems");
    fs::create_dir(&systems).unwrap();
    assert!(give_owner(&systems, "*S-1-5-18"));
    assert!(matches!(
        ensure_application_home(&systems),
        Err(ApplicationHomeError::ForeignOwner(_))
    ));
    let made_by_system = root.path().join("made-by-system");
    junction(&made_by_system, &mine);
    assert!(give_owner(&made_by_system, "*S-1-5-18"));
    assert_eq!(
        ensure_application_home(&made_by_system).unwrap(),
        ApplicationHome::Linked
    );
}
