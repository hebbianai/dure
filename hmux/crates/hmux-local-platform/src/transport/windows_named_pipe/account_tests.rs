//! What a second local account, and this account with other rights, can do to
//! a private pipe. For a machine that is thrown away: they make local accounts.

use super::{create_server_end, open_client_end};
use crate::local_peer_identity::{
    PeerIdentityError, verify_named_pipe_same_user, verify_named_pipe_server_same_user,
};
use std::fs;
use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

fn address(what: &str) -> PathBuf {
    format!(r"\\.\pipe\hmux-account-{what}-{}", std::process::id()).into()
}

fn wait_for(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(text) = fs::read_to_string(path)
            && text.ends_with("done")
        {
            return text;
        }
        assert!(Instant::now() < deadline, "no {}", path.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One byte over an overlapped end, waited for.
fn exchange(end: &OwnedHandle, write: bool) {
    let mut byte = [1_u8];
    let mut moved = 0;
    let mut overlapped = OVERLAPPED::default();
    let handle = end.as_raw_handle().cast();
    // SAFETY: the byte and the overlapped record outlive the operation, which
    // GetOverlappedResult waits for.
    let waited = unsafe {
        if write {
            WriteFile(handle, byte.as_ptr(), 1, null_mut(), &raw mut overlapped);
        } else {
            ReadFile(
                handle,
                byte.as_mut_ptr(),
                1,
                null_mut(),
                &raw mut overlapped,
            );
        }
        GetOverlappedResult(handle, &raw const overlapped, &raw mut moved, 1)
    };
    assert_ne!(waited, 0, "{}", io::Error::last_os_error());
    assert_eq!(moved, 1);
}

#[test]
#[ignore = "makes a local account, so it needs an administrator on a machine of its own"]
fn another_account_can_neither_open_nor_pass_for_a_private_pipe() {
    let base = tempfile::Builder::new()
        .tempdir_in(std::env::var_os("PUBLIC").unwrap())
        .unwrap();
    let ours = address("ours");
    let theirs = address("theirs");
    let _server = create_server_end(&ours, true).unwrap();
    let script = base.path().join("other.ps1");
    fs::write(&script, OTHER_ACCOUNT).unwrap();
    let said = base.path().join("said.txt");
    let mut other = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg(base.path())
        .arg(ours.file_name().unwrap())
        .arg(theirs.file_name().unwrap())
        .spawn()
        .unwrap();
    let said = wait_for(&said);
    // It asked our pipe for a connection and for an end of its own.
    assert!(said.contains("connect refused"), "{said}");
    assert!(said.contains("further end refused"), "{said}");

    // It holds the other name, open to everyone: it can't be taken over, and
    // a client that gets through sees whose it is.
    assert!(create_server_end(&theirs, true).is_err());
    let client = open_client_end(&theirs).unwrap();
    let refused = verify_named_pipe_server_same_user(client.as_raw_handle());
    assert!(
        matches!(refused, Err(PeerIdentityError::IdentityMismatch { .. })),
        "{refused:?}"
    );
    drop(client);
    fs::write(base.path().join("enough"), "").unwrap();
    assert!(other.wait().unwrap().success());
}

/// Runs a script as a new account and waits for it. That one tries our pipe,
/// then serves a name of its own.
const OTHER_ACCOUNT: &str = r#"
param([string]$Base, [string]$Ours, [string]$Theirs)
$ErrorActionPreference = "Stop"
$name = "dure-other-" + (Get-Random -Maximum 99999)
$password = ConvertTo-SecureString ("Aa1!" + [guid]::NewGuid()) -AsPlainText -Force
New-LocalUser -Name $name -Password $password | Out-Null
try {
  icacls $Base /grant "${name}:(OI)(CI)M" | Out-Null
  @'
param([string]$Base, [string]$Ours, [string]$Theirs)
$said = ""
try {
  $client = New-Object IO.Pipes.NamedPipeClientStream(".", $Ours, [IO.Pipes.PipeDirection]::InOut)
  $client.Connect(2000); $said += "connect worked`n"
} catch [UnauthorizedAccessException] { $said += "connect refused`n" } catch { $said += "connect $_`n" }
try {
  $null = New-Object IO.Pipes.NamedPipeServerStream($Ours, [IO.Pipes.PipeDirection]::InOut, 10)
  $said += "further end worked`n"
} catch [UnauthorizedAccessException] { $said += "further end refused`n" } catch { $said += "further end $_`n" }
$open = New-Object IO.Pipes.PipeSecurity
$everyone = New-Object Security.Principal.SecurityIdentifier("S-1-1-0")
$open.AddAccessRule((New-Object IO.Pipes.PipeAccessRule($everyone, "FullControl", "Allow")))
$server = New-Object IO.Pipes.NamedPipeServerStream($Theirs, [IO.Pipes.PipeDirection]::InOut, 10, "Byte", "None", 0, 0, $open)
[IO.File]::WriteAllText("$Base\said.txt", $said + "done")
while (-not (Test-Path "$Base\enough")) { Start-Sleep -Milliseconds 100 }
'@ | Set-Content "$Base\inner.ps1"
  $who = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$name", $password)
  $inner = Start-Process powershell.exe -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$Base\inner.ps1`" `"$Base`" $Ours $Theirs" -Credential $who -WorkingDirectory $env:SystemRoot -WindowStyle Hidden -PassThru
  $null = $inner.Handle
  $inner.WaitForExit()
} finally {
  Remove-LocalUser -Name $name
}
"#;

/// The two programs of one account. Each is a copy of this test program, and
/// knows by its file name which one it is.
const PROGRAMS: [&str; 2] = ["ordinary", "elevated"];

/// Not a test of its own: what the next one starts as each of [`PROGRAMS`].
/// It serves a pipe, connects to the other's, and leaves beside itself what it
/// makes of both ends.
#[test]
#[ignore = "only another test starts it"]
fn one_of_two_programs_of_an_account() {
    let program = std::env::current_exe().unwrap();
    let base = program.parent().unwrap();
    let us = program.file_stem().unwrap().to_str().unwrap();
    // A run of all tests comes by here too.
    let Some(other) = PROGRAMS.iter().position(|name| *name == us) else {
        return;
    };
    let other = PROGRAMS[1 - other];
    let folder = base.file_name().unwrap().to_str().unwrap();
    let address = |name: &str| PathBuf::from(format!(r"\\.\pipe\hmux-{folder}-{name}"));
    let server = create_server_end(&address(us), true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let client = loop {
        match open_client_end(&address(other)) {
            Ok(client) => break client,
            Err(error) if Instant::now() < deadline => {
                assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => panic!("{error}"),
        }
    };
    let to_server = verify_named_pipe_server_same_user(client.as_raw_handle());
    exchange(&client, true);
    exchange(&server, false);
    let to_client = verify_named_pipe_same_user(server.as_raw_handle());
    let said = format!("server: {to_server:?}\nclient: {to_client:?}\ndone");
    fs::write(base.join(format!("{us}.txt")), said).unwrap();
    // The other end has to be there while it is looked at.
    wait_for(&base.join(format!("{other}.txt")));
}

#[test]
#[ignore = "makes a local account, so it needs an administrator on a machine of its own"]
fn an_accounts_elevated_and_ordinary_programs_refuse_each_other() {
    let base = tempfile::Builder::new()
        .tempdir_in(std::env::var_os("PUBLIC").unwrap())
        .unwrap();
    for name in PROGRAMS {
        let copy = base.path().join(name).with_extension("exe");
        fs::copy(std::env::current_exe().unwrap(), copy).unwrap();
    }
    let script = base.path().join("both.ps1");
    fs::write(&script, BOTH_PROGRAMS).unwrap();
    let test = module_path!().split_once("::").unwrap().1;
    let started = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg(base.path())
        .arg(format!("{test}::one_of_two_programs_of_an_account"))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    for name in PROGRAMS {
        let said = wait_for(&base.path().join(name).with_extension("txt"));
        assert!(
            said.contains("server: Err(SecurityPostureMismatch)")
                && said.contains("client: Err(SecurityPostureMismatch)"),
            "{name}: {said}"
        );
    }
}

/// Starts the two programs as a new administrator's account: the ordinary one
/// as every program of it starts, the elevated one from there, as a person
/// does with "Run as administrator".
const BOTH_PROGRAMS: &str = r#"
param([string]$Base, [string]$Test)
$ErrorActionPreference = "Stop"
$name = "dure-admin-" + (Get-Random -Maximum 9999)
$password = ConvertTo-SecureString ("Aa1!" + [guid]::NewGuid()) -AsPlainText -Force
New-LocalUser -Name $name -Password $password | Out-Null
try {
  Add-LocalGroupMember -Group Administrators -Member $name
  icacls $Base /grant "${name}:(OI)(CI)M" | Out-Null
  @"
Start-Process $Base\elevated.exe -Verb RunAs -WindowStyle Hidden -ArgumentList "$Test --exact --ignored"
$Base\ordinary.exe $Test --exact --ignored *> $Base\ordinary.log
"@ | Set-Content "$Base\inner.ps1"
  $who = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$name", $password)
  $inner = Start-Process powershell.exe -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$Base\inner.ps1`"" -Credential $who -WorkingDirectory $env:SystemRoot -WindowStyle Hidden -PassThru
  $null = $inner.Handle
  $inner.WaitForExit()
  Get-Content $Base\ordinary.log
} finally {
  Remove-LocalUser -Name $name
}
"#;
