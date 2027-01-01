//! What Windows alone answers: access lists, owners, junctions, streams and
//! drives without access lists. The rules both kinds of system share are
//! tested beside their code.

use std::fs;
use std::io::{self, Read as _};
use std::os::windows::fs::symlink_file;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use hmux_local_platform::private_storage::{PathOwner, entry_facts, open_entry};

use super::*;

/// SIDs, since the names differ by the language of Windows.
const EVERYONE: &str = "*S-1-1-0";
const ADMINISTRATORS: &str = "*S-1-5-32-544";
const SYSTEM: &str = "*S-1-5-18";

fn run(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program)
        .args(arguments)
        // PowerShell 7 hands down its own, where Windows PowerShell finds no
        // modules it can load.
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{program} {arguments:?}: {text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

fn icacls(path: &Path, arguments: &[&str]) {
    let mut all = vec![path.to_str().unwrap()];
    all.extend(arguments);
    run("icacls", &all);
}

fn junction(at: &Path, to: &Path) {
    run(
        "cmd",
        &[
            "/C",
            "mklink",
            "/J",
            at.to_str().unwrap(),
            to.to_str().unwrap(),
        ],
    );
}

/// Of a link, the link's own.
fn owner(path: &Path) -> PathOwner {
    entry_facts(path, &open_entry(path).unwrap()).unwrap().owner
}

/// A private folder in a temporary one.
fn private_folder(base: &Path) -> PathBuf {
    let folder = base.join("private");
    create_private_directory(&folder).unwrap();
    folder
}

fn kind<T>(result: io::Result<T>) -> io::ErrorKind {
    match result {
        Ok(_) => panic!("not refused"),
        Err(error) => error.kind(),
    }
}

fn refusal(result: Result<(), NotOwnerOnly>) -> &'static str {
    match result {
        Err(NotOwnerOnly::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn what_is_made_is_this_accounts_alone_from_the_start() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    assert_owner_directory(&folder).unwrap();
    let path = folder.join("sign-in.json");
    let file = create_private_file(&path).unwrap();
    assert!(Entry::of(&file).unwrap().owner_only());
    drop(file);
    assert_owner_regular_file(&path).unwrap();
    // It does not lean on the folder: the same in one others may open.
    let open = base.path().join("open");
    fs::create_dir(&open).unwrap();
    icacls(&open, &["/grant", &format!("{EVERYONE}:(OI)(CI)F")]);
    let path = open.join("sign-in.json");
    drop(create_private_file(&path).unwrap());
    assert_owner_regular_file(&path).unwrap();
    assert_eq!(
        kind(create_private_file(&path)),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        kind(create_private_directory(&folder)),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        kind(Entry::at(&base.path().join("missing"))),
        io::ErrorKind::NotFound
    );
}

/// A provider writes its own file into the folder Dure made for it, with no
/// list of its own.
#[test]
fn a_file_another_program_writes_in_a_private_folder_is_kept_too() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let path = folder.join("auth.json");
    fs::write(&path, "{}").unwrap();
    assert_owner_regular_file(&path).unwrap();
    assert_eq!(read_owned_file(&path, 16).unwrap(), b"{}");
}

#[test]
fn a_file_others_may_open_is_refused() {
    let base = tempfile::tempdir().unwrap();
    let path = private_folder(base.path()).join("sign-in.json");
    drop(create_private_file(&path).unwrap());
    icacls(&path, &["/grant", &format!("{EVERYONE}:R")]);
    let entry = Entry::at(&path).unwrap();
    assert!(entry.is_this_accounts() && !entry.owner_only());
    assert_eq!(entry.way_out(), None);
    refusal(assert_owner_regular_file(&path));
    assert_eq!(
        kind(read_owned_file(&path, 16)),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn only_what_lets_others_change_a_file_counts_as_writing() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let path = folder.join("program.exe");
    fs::write(&path, "program").unwrap();
    let others_may_write = || Entry::at(&path).unwrap().others_may_write();
    assert!(!others_may_write());
    icacls(&path, &["/grant", &format!("{EVERYONE}:RX")]);
    assert!(!others_may_write());
    for right in [
        "W", "M", "F", "(AD)", "(DE)", "(WA)", "(WEA)", "(WDAC)", "(WO)",
    ] {
        icacls(&path, &["/grant:r", &format!("{EVERYONE}:{right}")]);
        assert!(others_may_write(), "{right}");
    }
    icacls(&path, &["/remove", EVERYONE]);
    assert!(!others_may_write());
    // One for what is made inside alone.
    icacls(&folder, &["/grant", &format!("{EVERYONE}:(OI)(CI)(IO)F")]);
    assert!(!Entry::at(&folder).unwrap().others_may_write());
    let program = Path::new(r"C:\Windows\System32\cmd.exe");
    assert!(!Entry::at(program).unwrap().others_may_write());
}

/// A moved file keeps its old list, so the check has to come after the move.
#[test]
fn a_file_moved_in_shows_the_list_it_came_with() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let outside = base.path().join("open.json");
    drop(create_private_file(&outside).unwrap());
    icacls(&outside, &["/grant", &format!("{EVERYONE}:R")]);
    let moved = folder.join("sign-in.json");
    fs::rename(&outside, &moved).unwrap();
    refusal(assert_owner_regular_file(&moved));
}

/// A program with an administrator's rights leaves such files in the folder
/// Dure keeps for this account, and there Dure takes them.
#[test]
fn a_file_of_the_administrators_group_in_a_private_folder_becomes_ours() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let inner = folder.join("inner");
    fs::create_dir(&inner).unwrap();
    let path = inner.join("sign-in.json");
    fs::write(&path, "{}").unwrap();
    for made in [&path, &inner] {
        icacls(made, &["/setowner", ADMINISTRATORS]);
        assert!(!Entry::at(made).unwrap().owner_only());
    }
    assert_owner_regular_file(&path).unwrap();
    assert_owner_directory(&inner).unwrap();
    for made in [&path, &inner] {
        assert!(Entry::at(made).unwrap().owner_only());
    }
    assert_eq!(fs::read(&path).unwrap(), b"{}");
}

/// As Dure's home in a person's profile, which Windows lets others pass
/// through, when a program that ran as administrator on Windows Server made it.
#[test]
fn a_folder_of_the_administrators_group_in_one_of_the_systems_becomes_ours() {
    let base = tempfile::tempdir().unwrap();
    let profile = private_folder(base.path());
    let home = profile.join(".dure");
    fs::create_dir(&home).unwrap();
    icacls(&home, &["/setowner", ADMINISTRATORS]);
    icacls(&profile, &["/grant", &format!("{EVERYONE}:(X)")]);
    icacls(&profile, &["/setowner", SYSTEM]);
    assert_owner_directory(&home).unwrap();
    assert_eq!(owner(&home), PathOwner::CurrentUser);
    assert_eq!(owner(&profile), PathOwner::LocalSystem);
}

#[test]
fn nothing_but_the_owner_of_such_a_file_is_ever_repaired() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let open = base.path().join("open");
    fs::create_dir(&open).unwrap();
    icacls(&open, &["/grant", &format!("{EVERYONE}:(OI)(CI)R")]);
    let sign_in = |place: &Path, name: &str| {
        let path = place.join(name);
        drop(create_private_file(&path).unwrap());
        path
    };
    let others = sign_in(&folder, "others.json");
    icacls(&others, &["/grant", &format!("{EVERYONE}:R")]);
    let twice = sign_in(&folder, "twice.json");
    fs::hard_link(&twice, folder.join("second-name.json")).unwrap();
    let outside = sign_in(&open, "outside.json");
    for (path, told) in [(&others, false), (&twice, true), (&outside, true)] {
        icacls(path, &["/setowner", ADMINISTRATORS]);
        let why = refusal(assert_owner_regular_file(path));
        assert_eq!(why.contains("make your account its owner"), told, "{why}");
        assert_eq!(owner(path), PathOwner::Administrators);
    }
    let target = private_folder(&open);
    let link = folder.join("link");
    junction(&link, &target);
    for path in [&target, &link] {
        icacls(path, &["/setowner", ADMINISTRATORS, "/L"]);
    }
    refusal(assert_owner_directory(&link));
    for path in [&target, &link] {
        assert_eq!(owner(path), PathOwner::Administrators);
    }
    // Nor through a link above it.
    refusal(assert_owner_regular_file(&{
        let path = sign_in(&target, "behind.json");
        icacls(&path, &["/setowner", ADMINISTRATORS]);
        link.join("behind.json")
    }));
}

/// Not a test of its own: what the next one starts as two programs of one
/// administrator's account, each a copy of this test program that knows by its
/// file name which one it is. The elevated one leaves a file of the group in
/// the ordinary one's folder.
#[test]
#[ignore = "only another test starts it"]
fn one_of_two_programs_that_share_a_folder() {
    let program = std::env::current_exe().unwrap();
    let base = program.parent().unwrap();
    let path = base.join("private").join("sign-in.json");
    let given = base.join("given");
    let wait_for = |path: &Path| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !path.exists() {
            assert!(Instant::now() < deadline, "no {}", path.display());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    match program.file_stem().unwrap().to_str().unwrap() {
        "elevated" => {
            wait_for(&base.join("private"));
            fs::write(&path, "{}").unwrap();
            icacls(&path, &["/setowner", ADMINISTRATORS]);
            fs::write(&given, "").unwrap();
        }
        "ordinary" => {
            private_folder(base);
            wait_for(&given);
            assert_eq!(owner(&path), PathOwner::Administrators);
            assert_owner_regular_file(&path).unwrap();
            assert_eq!(owner(&path), PathOwner::CurrentUser);
            // It has no administrator's rights: it can't give the file back.
            let back = Command::new("icacls")
                .arg(&path)
                .args(["/setowner", ADMINISTRATORS])
                .output()
                .unwrap();
            assert!(!back.status.success(), "{back:?}");
            assert_eq!(owner(&path), PathOwner::CurrentUser);
            // A folder and a file each get a second place without them.
            let folder = base.join("private");
            let shared = folder.join("shared");
            create_private_directory(&shared).unwrap();
            let link = folder.join("link");
            link_folder(&shared, &link).unwrap();
            assert!(folder_link_leads_to(&link, &shared).unwrap());
            fs::hard_link(&path, link.join("second-name.json")).unwrap();
            assert_eq!(fs::read(shared.join("second-name.json")).unwrap(), b"{}");
        }
        // A run of all tests comes by here too.
        _ => {}
    }
}

#[test]
#[ignore = "makes a local account, so it needs an administrator on a machine of its own"]
fn a_program_without_administrator_rights_repairs_what_an_elevated_one_left() {
    let base = tempfile::Builder::new()
        .tempdir_in(std::env::var_os("PUBLIC").unwrap())
        .unwrap();
    for name in ["ordinary.exe", "elevated.exe"] {
        fs::copy(std::env::current_exe().unwrap(), base.path().join(name)).unwrap();
    }
    let script = base.path().join("both.ps1");
    fs::write(&script, BOTH_PROGRAMS).unwrap();
    let test = module_path!().split_once("::").unwrap().1;
    let said = run(
        "powershell",
        &[
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script.to_str().unwrap(),
            base.path().to_str().unwrap(),
            &format!("{test}::one_of_two_programs_that_share_a_folder"),
        ],
    );
    assert_eq!(said.matches("1 passed").count(), 2, "{said}");
}

/// Starts the two programs as a new administrator's account: the ordinary one
/// as every program of it starts, the elevated one from there, as a person
/// does with "Run as administrator".
const BOTH_PROGRAMS: &str = r#"
param([string]$Base, [string]$Test)
$ErrorActionPreference = "Stop"
# It starts programs as another account, and two that ask it to at once while
# it is stopped can fail.
for ($tries = 0; (Get-Service seclogon).Status -ne "Running"; $tries++) {
  if ($tries -ge 300) { throw "the service seclogon does not start" }
  Start-Service seclogon -ErrorAction SilentlyContinue
  Start-Sleep -Milliseconds 100
}
$name = "dure-admin-" + (Get-Random -Maximum 9999)
$password = ConvertTo-SecureString ("Aa1!" + [guid]::NewGuid()) -AsPlainText -Force
New-LocalUser -Name $name -Password $password | Out-Null
try {
  Add-LocalGroupMember -Group Administrators -Member $name
  icacls $Base /grant "${name}:(OI)(CI)M" | Out-Null
  @"
`$elevated = Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -PassThru -ArgumentList "-NoProfile -Command $Base\elevated.exe $Test --exact --ignored *> $Base\elevated.log"
$Base\ordinary.exe $Test --exact --ignored *> $Base\ordinary.log
`$elevated.WaitForExit()
"@ | Set-Content "$Base\inner.ps1"
  $who = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$name", $password)
  $inner = Start-Process powershell.exe -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$Base\inner.ps1`"" -Credential $who -WorkingDirectory $env:SystemRoot -WindowStyle Hidden -PassThru
  $null = $inner.Handle
  $inner.WaitForExit()
  Get-Content $Base\ordinary.log, $Base\elevated.log
} finally {
  Remove-LocalUser -Name $name
}
"#;

/// Several of Dure's programs find such a file at the same time.
#[test]
fn a_file_that_many_repair_at_once_is_refused_to_none() {
    let base = tempfile::tempdir().unwrap();
    let path = private_folder(base.path()).join("sign-in.json");
    drop(create_private_file(&path).unwrap());
    for _ in 0..5 {
        icacls(&path, &["/setowner", ADMINISTRATORS]);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert_owner_regular_file(&path).unwrap());
            }
        });
    }
}

#[test]
fn two_names_of_one_file_are_the_same_file() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let (one, two, other) = (folder.join("one"), folder.join("two"), folder.join("other"));
    drop(create_private_file(&one).unwrap());
    fs::hard_link(&one, &two).unwrap();
    drop(create_private_file(&other).unwrap());
    let id = |path: &Path| Entry::at(path).unwrap().id();
    assert_eq!(id(&one), id(&two));
    assert_ne!(id(&one), id(&other));
    let renamed = folder.join("renamed");
    let before = id(&one);
    fs::rename(&one, &renamed).unwrap();
    assert_eq!(id(&renamed), before);
    assert_eq!(Entry::at(&two).unwrap().links(), 2);
}

#[test]
fn links_and_junctions_are_refused_everywhere() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let inner = folder.join("inner");
    create_private_directory(&inner).unwrap();
    let path = inner.join("picture.png");
    fs::write(&path, "picture").unwrap();
    let joined = folder.join("joined");
    junction(&joined, &inner);
    let linked = inner.join("linked.png");
    symlink_file(&path, &linked).unwrap();

    assert!(Entry::at(&joined).unwrap().is_link());
    assert!(Entry::at(&linked).unwrap().is_link());
    refusal(assert_owner_directory(&joined));
    refusal(assert_owner_regular_file(&linked));
    assert_eq!(
        kind(read_owned_file(&linked, 16)),
        io::ErrorKind::PermissionDenied
    );
    let mut text = String::new();
    open_owned_file_under(&folder, Path::new("inner/picture.png"))
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "picture");
    for relative in ["joined/picture.png", "inner/linked.png", "inner"] {
        assert_eq!(
            kind(open_owned_file_under(&folder, Path::new(relative))),
            io::ErrorKind::PermissionDenied,
            "{relative}"
        );
    }
    assert_eq!(
        kind(open_owned_file_under(&joined, Path::new("picture.png"))),
        io::ErrorKind::PermissionDenied
    );
    // This account's own link to its own folder is a folder of its own.
    assert!(is_this_accounts_folder(&joined).unwrap());
    assert!(!is_this_accounts_folder(&path).unwrap());
    assert!(!is_this_accounts_folder(&folder.join("missing")).unwrap());
    assert!(PrivateFiles::in_folder(&joined).is_err());
}

#[test]
fn a_stream_of_a_file_is_refused() {
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let path = folder.join("sign-in.json");
    drop(create_private_file(&path).unwrap());
    let stream = folder.join("sign-in.json:hidden");
    fs::write(&stream, "hidden").unwrap();
    assert_eq!(kind(Entry::at(&stream)), io::ErrorKind::PermissionDenied);
    assert_eq!(
        kind(read_owned_file(&stream, 16)),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        kind(create_private_file(&folder.join("new.json:hidden"))),
        io::ErrorKind::PermissionDenied
    );
    assert!(!folder.join("new.json").exists());
    assert_eq!(
        kind(open_owned_file_under(
            &folder,
            Path::new("sign-in.json:hidden")
        )),
        io::ErrorKind::PermissionDenied
    );
}

/// The part that decides, without the looks on the way: a file reached through
/// a link has another path than the one asked for.
#[test]
fn a_file_reached_through_a_link_gives_itself_away() {
    use hmux_local_platform::private_storage::{final_path, open_entry};
    let base = tempfile::tempdir().unwrap();
    let folder = private_folder(base.path());
    let elsewhere = base.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("picture.png"), "theirs").unwrap();
    junction(&folder.join("joined"), &elsewhere);
    let real = |path: &Path| final_path(path, &open_entry(path).unwrap()).unwrap();
    let asked = real(&folder).join("joined").join("picture.png");
    let opened = real(&folder.join("joined").join("picture.png"));
    assert!(!open_under::same_path(&opened, &asked), "{opened:?}");
    let plain = real(&elsewhere).join("PICTURE.png");
    assert!(open_under::same_path(&opened, &plain), "{opened:?}");
}

#[test]
fn a_long_path_is_taken_too() {
    let base = tempfile::tempdir().unwrap();
    let mut folder = private_folder(base.path());
    while folder.as_os_str().len() < 400 {
        folder.push("a-folder-with-a-rather-long-name");
        create_private_directory(&folder).unwrap();
    }
    let path = folder.join("sign-in.json");
    drop(create_private_file(&path).unwrap());
    assert_owner_regular_file(&path).unwrap();
    assert_eq!(read_owned_file(&path, 16).unwrap(), b"");
}

/// A file prepared for a shared folder is for its people, as one written there
/// is.
#[test]
fn a_staging_folder_has_the_access_list_of_its_place() {
    let base = tempfile::tempdir().unwrap();
    icacls(base.path(), &["/grant", &format!("{EVERYONE}:(OI)(CI)R")]);
    let staging = create_unique_staging_directory(base.path(), "staging-").unwrap();
    let staged = staging.join("0");
    fs::write(&staged, "shared").unwrap();
    let placed = base.path().join("shared.txt");
    fs::hard_link(&staged, &placed).unwrap();
    assert!(
        run("icacls", &[placed.to_str().unwrap(), "/findsid", EVERYONE]).contains("shared.txt")
    );
}

#[test]
fn a_writers_own_left_folder_goes_and_others_stay() {
    let base = tempfile::tempdir().unwrap();
    let left = |name: &str, file: &str| {
        let folder = base.path().join(name);
        create_private_directory(&folder).unwrap();
        drop(create_private_file(&folder.join(file)).unwrap());
        folder
    };
    let gone = left("left-Ab3dE6", "one");
    let kept = [left("left-Extra1", "three"), left("other-Ab3dE6", "one")];
    let opened = left("left-OpenTo", "one");
    icacls(&opened, &["/grant", &format!("{EVERYONE}:R")]);
    let folders = LeftFolders {
        prefix: "left-",
        files: &["one", "two"],
        unchanged_for: Duration::from_secs(60 * 60),
    };
    assert_eq!(folders.remove_from(base.path()), 0, "made just now");
    std::thread::sleep(Duration::from_millis(50));
    let any_age = LeftFolders {
        unchanged_for: Duration::ZERO,
        ..folders
    };
    assert_eq!(any_age.remove_from(base.path()), 1);
    assert!(!gone.exists() && opened.exists());
    assert!(kept.iter().all(|folder| folder.exists()));
}

/// Run on a hosted machine only: it makes a local account and removes it.
#[test]
#[ignore = "makes a local account, so it needs an administrator on a machine of its own"]
fn another_account_cannot_read_a_private_file() {
    // Where the other account may go, unlike this one's own folders.
    let base = tempfile::Builder::new()
        .tempdir_in(std::env::var_os("PUBLIC").unwrap())
        .unwrap();
    icacls(base.path(), &["/grant", &format!("{EVERYONE}:(OI)(CI)RX")]);
    let folder = private_folder(base.path());
    fs::write(base.path().join("open.json"), "for everyone ").unwrap();
    let private = base.path().join("private.json");
    drop(create_private_file(&private).unwrap());
    fs::write(&private, "a secret ").unwrap();
    fs::write(folder.join("inherited.json"), "another secret ").unwrap();
    let script = base.path().join("read.ps1");
    fs::write(&script, OTHER_ACCOUNT_READS).unwrap();
    let said = run(
        "powershell",
        &[
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script.to_str().unwrap(),
            base.path().to_str().unwrap(),
        ],
    );
    // It read the open file before the private ones and after them.
    assert_eq!(said.matches("for everyone").count(), 2, "{said}");
    assert!(!said.contains("secret"), "{said}");
}

/// Reads the files as a new account, in one program whose output is this
/// script's.
const OTHER_ACCOUNT_READS: &str = r#"
param([string]$Base)
$ErrorActionPreference = "Stop"
# It starts programs as another account, and two that ask it to at once while
# it is stopped can fail.
for ($tries = 0; (Get-Service seclogon).Status -ne "Running"; $tries++) {
  if ($tries -ge 300) { throw "the service seclogon does not start" }
  Start-Service seclogon -ErrorAction SilentlyContinue
  Start-Sleep -Milliseconds 100
}
$name = "dure-other-" + (Get-Random -Maximum 99999)
$password = ConvertTo-SecureString ("Aa1!" + [guid]::NewGuid()) -AsPlainText -Force
New-LocalUser -Name $name -Password $password | Out-Null
try {
  $who = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$name", $password)
  $read = "open.json", "private.json", "private\inherited.json", "open.json" | ForEach-Object { "type `"$(Join-Path $Base $_)`"" }
  $reader = Start-Process cmd.exe -ArgumentList "/D /C $($read -join ' & ')" -Credential $who -WorkingDirectory $env:SystemRoot -WindowStyle Hidden -PassThru
  $null = $reader.Handle
  $reader.WaitForExit()
} finally {
  Remove-LocalUser -Name $name
}
"#;

/// Run on a hosted machine only: it makes a small exFAT drive in a file.
#[test]
#[ignore = "attaches a drive, so it needs an administrator on a machine of its own"]
fn a_drive_without_access_lists_is_refused_with_the_way_out() {
    let base = tempfile::tempdir().unwrap();
    let image = base.path().join("exfat.vhd");
    let mount = base.path().join("drive");
    fs::create_dir(&mount).unwrap();
    let script = base.path().join("attach.txt");
    fs::write(
        &script,
        format!(
            "create vdisk file=\"{0}\" maximum=64 type=fixed\r\nselect vdisk file=\"{0}\"\r\nattach vdisk\r\ncreate partition primary\r\nformat fs=exfat quick\r\nassign mount=\"{1}\"\r\n",
            image.display(),
            mount.display()
        ),
    )
    .unwrap();
    let attached = run("diskpart", &["/s", script.to_str().unwrap()]);

    let made = create_private_file(&mount.join("sign-in.json"));
    let folder = create_private_directory(&mount.join("account"));
    fs::write(mount.join("copied.json"), "{}").unwrap();
    let copied = assert_owner_regular_file(&mount.join("copied.json"));
    let read = read_owned_file(&mount.join("copied.json"), 16);
    let left: Vec<_> = fs::read_dir(&mount)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name != "System Volume Information")
        .collect();

    fs::write(
        &script,
        format!(
            "select vdisk file=\"{}\"\r\ndetach vdisk\r\n",
            image.display()
        ),
    )
    .unwrap();
    // The machine is thrown away, so nothing rests on this.
    let _ = Command::new("diskpart")
        .args(["/s", script.to_str().unwrap()])
        .output();

    for made in [made.map(drop), folder] {
        let error = made.expect_err(&attached);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("NTFS"), "{error}");
    }
    assert!(refusal(copied).contains("NTFS"));
    let read = read.unwrap_err().to_string();
    assert!(read.contains("NTFS"), "{read}");
    assert_eq!(left, ["copied.json"]);
}

#[test]
fn a_file_another_program_holds_for_a_moment_is_replaced() {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_SHARE_READ: u32 = 1;
    let root = tempfile::tempdir().unwrap();
    let [target, first, second] = ["target", "first", "second"].map(|name| {
        let path = root.path().join(name);
        fs::write(&path, name).unwrap();
        path
    });
    // As a virus scanner does: others may read the file, not remove it.
    let hold = || {
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(FILE_SHARE_READ);
        options.open(&target).unwrap()
    };
    let held = hold();
    let lets_go = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(held);
    });
    replace_file(&first, &target).unwrap();
    lets_go.join().unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "first");

    let held = hold();
    replace_file(&second, &target).unwrap_err();
    drop(held);
    assert_eq!(fs::read_to_string(&target).unwrap(), "first");
    assert_eq!(fs::read_to_string(&second).unwrap(), "second");
}

/// As Codex's sandbox does at the top of a profile: another account may read
/// the folder and all that takes its list over.
fn let_everyone_read(folder: &Path) {
    icacls(folder, &["/grant", &format!("{EVERYONE}:(OI)(CI)(RX)")]);
}

#[test]
fn what_is_in_a_folder_stays_closed_when_the_folder_is_opened() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let inside = home.join("accounts/one");
    fs::create_dir_all(&inside).unwrap();
    let login = inside.join("login.json");
    fs::write(&login, "login").unwrap();
    // An entry of its own further inside, for somebody who needs it.
    let given = inside.join("tools");
    fs::create_dir(&given).unwrap();
    icacls(&given, &["/grant", &format!("{EVERYONE}:(OI)(CI)(RX)")]);
    let file = home.join("servers.json");
    fs::write(&file, "servers").unwrap();
    let made_open = home.join("made later.json");
    let accounts = home.join("accounts");

    let first = close_entries(&home, |_| true).unwrap();
    assert_eq!((first.closed, first.left.len()), (2, 0));
    let_everyone_read(&home);
    fs::write(&made_open, "later").unwrap();
    for closed in [&file, &accounts, &inside, &login] {
        assert!(Entry::at(closed).unwrap().kept_from_others(), "{closed:?}");
    }
    assert!(Entry::at(&given).unwrap().others_may_open());
    assert!(Entry::at(&made_open).unwrap().others_may_open());
    assert_only_owner_writes(&home).unwrap();
    assert!(assert_owner_directory(&home).is_err());

    // The next start closes what was made meanwhile, and only reads the rest.
    let next = close_entries(&home, |_| true).unwrap();
    assert_eq!((next.closed, next.left.len()), (1, 0));
    assert!(Entry::at(&made_open).unwrap().kept_from_others());
    assert!(Entry::at(&given).unwrap().others_may_open());
    assert_eq!(close_entries(&home, |_| true).unwrap().closed, 0);
}

#[test]
fn what_was_open_before_is_closed_with_all_that_is_inside() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let_everyone_read(&home);
    let deep = home.join("runtimes/one/two");
    fs::create_dir_all(&deep).unwrap();
    let file = deep.join("file");
    fs::write(&file, "file").unwrap();
    assert!(Entry::at(&file).unwrap().others_may_open());
    // Somebody works in the folder, and another program reads the file.
    let mut works_there = Command::new("cmd")
        .args(["/C", "pause"])
        .current_dir(home.join("runtimes"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let reading = fs::File::open(&file).unwrap();
    let closed = close_entries(&home, |_| true).unwrap();
    assert_eq!(closed.closed, 1, "{:?}", closed.left);
    for entry in [&home.join("runtimes"), &deep, &file] {
        assert!(Entry::at(entry).unwrap().kept_from_others(), "{entry:?}");
    }
    drop(reading);
    works_there.kill().unwrap();
    works_there.wait().unwrap();
}

/// What is moved in keeps what its old folder gave others. Closed, it would pass
/// for this account's own.
#[test]
fn closing_a_folder_leaves_what_others_may_change_in_it_as_it_is() {
    let base = tempfile::tempdir().unwrap();
    let (mine, shared) = (base.path().join("mine"), base.path().join("shared"));
    for folder in [&mine, &mine.join("inner"), &shared, &shared.join("folder")] {
        fs::create_dir_all(folder).unwrap();
    }
    let_everyone_read(&mine);
    icacls(&shared, &["/grant", &format!("{EVERYONE}:(OI)(CI)M")]);
    let own = mine.join("inner/own");
    for file in [&own, &shared.join("file"), &shared.join("folder/inside")] {
        fs::write(file, "text").unwrap();
    }
    for name in ["file", "folder"] {
        fs::rename(shared.join(name), mine.join("inner").join(name)).unwrap();
    }
    let moved = ["inner/file", "inner/folder", "inner/folder/inside"].map(|name| mine.join(name));
    for _ in 0..2 {
        let closed = close_entries(base.path(), |name| name == "mine").unwrap();
        assert!(closed.left.is_empty(), "{:?}", closed.left);
        for path in [&mine, &mine.join("inner"), &own] {
            assert!(Entry::at(path).unwrap().kept_from_others(), "{path:?}");
        }
        for path in &moved {
            assert!(Entry::at(path).unwrap().others_may_write(), "{path:?}");
        }
    }
    // The person takes the access away as for any other file, and Dure then
    // takes it as any other. A program with an administrator's rights on
    // Windows Server makes what the Administrators group owns, as this test
    // does when no shell made the user the owner of what it creates.
    icacls(&moved[0], &["/remove:g", EVERYONE]);
    assert_owner_regular_file(&moved[0]).unwrap();
    assert!(Entry::at(&moved[0]).unwrap().owner_only());
}

#[test]
fn what_somebody_makes_inside_meanwhile_is_closed_too() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let accounts = home.join("accounts");
    for folder in 0..40 {
        let folder = accounts.join(folder.to_string());
        fs::create_dir_all(&folder).unwrap();
        for file in 0..50 {
            fs::write(folder.join(file.to_string()), "x").unwrap();
        }
    }
    let_everyone_read(&home);
    let done = AtomicBool::new(false);
    let made = std::thread::scope(|scope| {
        let maker = scope.spawn(|| {
            let mut made = Vec::new();
            while !done.load(Ordering::Relaxed) {
                // Among the first and the last that Windows goes through, and
                // in the folder itself.
                for place in ["0", "9", "."] {
                    let folder = accounts.join(place).join(format!("new {}", made.len()));
                    fs::create_dir(&folder).unwrap();
                    let login = folder.join("login.json");
                    fs::write(&login, "login").unwrap();
                    made.extend([folder, login]);
                }
            }
            made
        });
        let closed = close_entries(&home, |_| true);
        done.store(true, Ordering::Relaxed);
        let closed = closed.unwrap();
        assert_eq!(closed.closed, 1, "{:?}", closed.left);
        maker.join().unwrap()
    });
    let open: Vec<_> = made
        .iter()
        .filter(|path| !Entry::at(path).unwrap().kept_from_others())
        .collect();
    assert!(
        open.is_empty(),
        "{} of {}: {open:?}",
        open.len(),
        made.len()
    );
}

#[test]
fn a_folder_whose_files_others_may_change_stays_as_it_is() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let folder = home.join("tools");
    fs::create_dir(&folder).unwrap();
    // Only for what is inside: of the folder itself it says nothing.
    icacls(&folder, &["/grant", &format!("{EVERYONE}:(OI)(IO)(M)")]);
    let file = folder.join("tool");
    fs::write(&file, "whose?").unwrap();
    assert!(!Entry::at(&folder).unwrap().others_may_write());
    assert!(Entry::at(&file).unwrap().others_may_write());

    let closed = close_entries(&home, |_| true).unwrap();
    assert_eq!((closed.closed, closed.left.len()), (0, 1));
    assert!(Entry::at(&file).unwrap().others_may_write());
}

#[test]
fn nothing_is_closed_in_a_folder_that_others_may_change() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let_everyone_read(&home);
    let file = home.join("servers.json");
    fs::write(&file, "servers").unwrap();
    icacls(&home, &["/grant", &format!("{EVERYONE}:(WD)")]);
    close_entries(&home, |_| true).unwrap_err();
    assert!(Entry::at(&file).unwrap().others_may_open());
}

#[test]
fn a_file_that_several_close_at_once_is_closed_for_each() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let_everyone_read(&home);
    for round in 0..30 {
        let file = home.join(format!("servers {round}.json"));
        fs::write(&file, "servers").unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        Entry::closed_at(&file).unwrap().kept_from_others()
                    })
                })
                .collect();
            for reader in readers {
                assert!(reader.join().unwrap(), "round {round}");
            }
        });
    }
}

#[test]
fn links_and_files_with_another_name_stay_as_they_are() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    let elsewhere = base.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let_everyone_read(&elsewhere);
    let shared = elsewhere.join("shared.json");
    fs::write(&shared, "shared").unwrap();
    junction(&home.join("link"), &elsewhere);
    fs::hard_link(&shared, home.join("shared.json")).unwrap();
    fs::write(home.join("own.json"), "own").unwrap();
    // A link further inside leads the new list nowhere either.
    fs::create_dir(home.join("tools")).unwrap();
    junction(&home.join("tools").join("link"), &elsewhere);
    // Closed, it would pass for this account's own.
    let changeable = home.join("changeable.json");
    fs::write(&changeable, "whose?").unwrap();
    icacls(&changeable, &["/grant", &format!("{EVERYONE}:M")]);
    let_everyone_read(&home);

    let closed = close_entries(&home, |_| true).unwrap();
    assert_eq!(closed.closed, 2);
    let mut left: Vec<_> = closed.left.iter().map(|(name, _)| name).collect();
    left.sort();
    assert_eq!(left, ["changeable.json", "shared.json"]);
    assert!(Entry::at(&changeable).unwrap().others_may_write());
    assert!(Entry::at(&elsewhere).unwrap().others_may_open());
    assert!(Entry::at(&shared).unwrap().others_may_open());
}

#[test]
fn a_folder_that_others_may_change_is_refused() {
    let base = tempfile::tempdir().unwrap();
    for right in ["W", "D", "DC", "WDAC", "WO", "WA"] {
        let home = private_folder(&{
            let place = base.path().join(right);
            fs::create_dir(&place).unwrap();
            place
        });
        icacls(&home, &["/grant", &format!("{EVERYONE}:({right})")]);
        assert!(assert_only_owner_writes(&home).is_err(), "{right}");
    }
}

/// How long closing takes where a folder holds as much as many accounts do.
/// By hand: `cargo test -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn closing_a_folder_with_50000_files() {
    let base = tempfile::tempdir().unwrap();
    let home = private_folder(base.path());
    for folder in 0..500 {
        let folder = home.join(format!("accounts/{folder}"));
        fs::create_dir_all(&folder).unwrap();
        for file in 0..100 {
            fs::write(folder.join(file.to_string()), "x").unwrap();
        }
    }
    let_everyone_read(&home);
    for pass in ["first", "next"] {
        let began = Instant::now();
        let closed = close_entries(&home, |_| true).unwrap();
        println!("{pass}: {} closed in {:?}", closed.closed, began.elapsed());
    }
}
