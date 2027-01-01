//! What a second local account, and this account with other rights, can do to
//! a private pipe. For a machine that is thrown away: they make local accounts.

use super::{
    PipeStream, WindowsNamedPipeListener, create_server_end, is_pipe_busy, open_client_end,
};
use crate::local_peer_identity::{
    PeerIdentityError, verify_named_pipe_same_user, verify_named_pipe_server_same_user,
};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_LISTENING, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, GetTokenInformation, SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER, TokenGroups, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken,
    PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
};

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

/// A PowerShell script that ends with the test, whatever happens in it.
struct Script(Child);

impl Script {
    fn start(arguments: &[&OsStr]) -> Self {
        let powershell = Command::new("powershell")
            // PowerShell 7 hands down its own, where Windows PowerShell finds
            // no modules it can load.
            .env_remove("PSModulePath")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .args(arguments)
            .stdin(Stdio::null())
            .spawn();
        Self(powershell.unwrap())
    }

    fn finish(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while Instant::now() < deadline {
            if let Some(ended) = self.0.try_wait().unwrap() {
                assert!(ended.success(), "{ended}");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the script did not end");
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One byte over an overlapped end, waited for.
fn exchange(end: &OwnedHandle, write: bool) {
    let mut byte = [1_u8];
    let mut moved = 0;
    let mut overlapped = OVERLAPPED::default();
    let handle = end.as_raw_handle().cast();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        // SAFETY: the byte and the overlapped record outlive the operation,
        // which GetOverlappedResult waits for below.
        let begun = unsafe {
            if write {
                WriteFile(handle, byte.as_ptr(), 1, null_mut(), &raw mut overlapped)
            } else {
                ReadFile(
                    handle,
                    byte.as_mut_ptr(),
                    1,
                    null_mut(),
                    &raw mut overlapped,
                )
            }
        };
        let error = io::Error::last_os_error();
        if begun != 0 || is(&error, ERROR_IO_PENDING) {
            break;
        }
        // No client has connected yet.
        assert!(is(&error, ERROR_PIPE_LISTENING), "{error}");
        assert!(Instant::now() < deadline, "no client came");
        std::thread::sleep(Duration::from_millis(50));
    }
    // SAFETY: the operation began on this live handle with this record.
    let waited = unsafe { GetOverlappedResult(handle, &raw const overlapped, &raw mut moved, 1) };
    assert_ne!(waited, 0, "{}", io::Error::last_os_error());
    assert_eq!(moved, 1);
}

fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == i32::try_from(code).ok()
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
    let mut other = Script::start(&[
        script.as_os_str(),
        base.path().as_os_str(),
        ours.file_name().unwrap(),
        theirs.file_name().unwrap(),
    ]);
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
    let refused = PipeStream::connect(&theirs).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied, "{refused}");
    fs::write(base.path().join("enough"), "").unwrap();
    other.finish();
}

/// Runs a script as a new account and waits for it. That one tries our pipe,
/// then serves a name of its own.
const OTHER_ACCOUNT: &str = r#"
param([string]$Base, [string]$Ours, [string]$Theirs)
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
# One for each of the two clients that come.
$servers = 1..2 | ForEach-Object { New-Object IO.Pipes.NamedPipeServerStream($Theirs, [IO.Pipes.PipeDirection]::InOut, 10, "Byte", "None", 0, 0, $open) }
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

/// Not a test of its own: what the next one starts with low integrity, by a
/// copy of this program in a folder that is named as the pipe is.
#[test]
#[ignore = "only another test starts it"]
fn a_sandboxed_program() {
    let program = std::env::current_exe().unwrap();
    if program.file_stem() != Some(OsStr::new("sandboxed")) {
        return;
    }
    let folder = program.parent().unwrap().file_name().unwrap();
    let address = Path::new(r"\\.\pipe").join(folder);
    let refused = open_client_end(&address).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    // Windows keeps such a program from writing by itself, not from reading.
    let refused = fs::File::open(&address).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn a_sandboxed_program_of_this_account_cannot_open_a_private_pipe() {
    let base = tempfile::tempdir().unwrap();
    let program = base.path().join("sandboxed.exe");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    // A program whose file has this label runs with low integrity.
    let labelled = Command::new("icacls")
        .arg(&program)
        .args(["/setintegritylevel", "Low"])
        .output()
        .unwrap();
    assert!(labelled.status.success(), "{labelled:?}");
    let address = Path::new(r"\\.\pipe").join(base.path().file_name().unwrap());
    let _server = create_server_end(&address, true).unwrap();
    let test = module_path!().split_once("::").unwrap().1;
    let ran = Command::new(&program)
        .args([
            &format!("{test}::a_sandboxed_program"),
            "--exact",
            "--ignored",
        ])
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    assert!(String::from_utf8_lossy(&ran.stdout).contains("1 passed"));
    // An ordinary program of this account gets in.
    drop(open_client_end(&address).unwrap());
}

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
    let streams = [us, other].map(|name| address(&format!("{name}-stream")));
    let (stream_to_server, stream_to_client, _client) = both_ends_of_streams(streams, deadline);
    let said = format!(
        "server: {to_server:?}\nclient: {to_client:?}\nstream to the server: {stream_to_server:?}\nstream to the client: {stream_to_client:?}\ndone"
    );
    fs::write(base.join(format!("{us}.txt")), said).unwrap();
    // The other end has to be there while it is looked at.
    wait_for(&base.join(format!("{other}.txt")));
}

/// What a stream makes of the other program as its server, and as its client.
/// The last is the client this program is there, for as long as it is looked at.
fn both_ends_of_streams(
    [ours, theirs]: [PathBuf; 2],
    deadline: Instant,
) -> (io::ErrorKind, io::ErrorKind, OwnedHandle) {
    let mut listener = WindowsNamedPipeListener::bind(&ours).unwrap();
    // On a thread of its own: each client the other program makes needs an end.
    let to_client = std::thread::spawn(move || {
        loop {
            let accepted = listener.accept_before(Some(deadline)).unwrap();
            match accepted.into_stream_before(deadline).unwrap_err().kind() {
                // The one that saw whose the pipe is, and left.
                io::ErrorKind::UnexpectedEof => {}
                refused => return refused,
            }
        }
    });
    let to_server = loop {
        match PipeStream::connect(&theirs).unwrap_err().kind() {
            io::ErrorKind::NotFound if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            refused => break refused,
        }
    };
    // It says something all the same, as a client would that checks nothing.
    let client = loop {
        match open_client_end(&theirs) {
            Err(error) if is_pipe_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            opened => break opened.unwrap(),
        }
    };
    exchange(&client, true);
    let to_client = to_client.join().unwrap();
    (to_server, to_client, client)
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
    let both = format!("{test}::one_of_two_programs_of_an_account");
    let mut started = Script::start(&[script.as_os_str(), base.path().as_os_str(), both.as_ref()]);
    started.finish();
    for name in PROGRAMS {
        let said = wait_for(&base.path().join(name).with_extension("txt"));
        assert!(
            said.contains("server: Err(SecurityPostureMismatch)")
                && said.contains("client: Err(SecurityPostureMismatch)")
                && said.contains("stream to the server: PermissionDenied")
                && said.contains("stream to the client: PermissionDenied"),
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
Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -ArgumentList "-NoProfile -Command $Base\elevated.exe $Test --exact --ignored *> $Base\elevated.log"
$Base\ordinary.exe $Test --exact --ignored *> $Base\ordinary.log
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

/// Not a test of its own: what the next one starts with a restricted token, by
/// a copy of this program in a folder that is named as the pipe is. It leaves
/// there what it makes of the ordinary server, and of both ends of a pipe of
/// its own.
#[test]
#[ignore = "only another test starts it"]
fn a_restricted_program() {
    let program = std::env::current_exe().unwrap();
    if program.file_stem() != Some(OsStr::new("restricted")) {
        return;
    }
    let folder = program.parent().unwrap();
    let ordinary = Path::new(r"\\.\pipe").join(folder.file_name().unwrap());
    let end = open_client_end(&ordinary).unwrap();
    let to_ordinary = verify_named_pipe_server_same_user(end.as_raw_handle());
    exchange(&end, true);

    let own = address("restricted");
    let mut listener = WindowsNamedPipeListener::bind(&own).unwrap();
    let client = open_client_end(&own).unwrap();
    let to_server = verify_named_pipe_server_same_user(client.as_raw_handle());
    let accepted = listener.accept_before(None).unwrap();
    let turned_away = accepted.is_restricted();
    let server = &accepted.transport.shared.handle;
    exchange(&client, true);
    exchange(server, false);
    let to_client = verify_named_pipe_same_user(server.as_raw_handle());
    let said = format!(
        "ordinary: {to_ordinary:?}\nserver: {}\nclient: {}\nturned away: {turned_away}\ndone",
        to_server.is_ok(),
        to_client.is_ok(),
    );
    fs::write(folder.join("said"), said).unwrap();
    wait_for(&folder.join("enough"));
}

#[test]
fn a_restricted_program_and_an_ordinary_one_refuse_each_other() {
    let base = tempfile::tempdir().unwrap();
    let program = base.path().join("restricted.exe");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let address = Path::new(r"\\.\pipe").join(base.path().file_name().unwrap());
    let mut listener = WindowsNamedPipeListener::bind(&address).unwrap();
    let mut accept = || {
        listener
            .accept_before(Some(Instant::now() + Duration::from_secs(60)))
            .unwrap()
    };

    let ours = open_client_end(&address).unwrap();
    assert!(!accept().is_restricted());
    drop(ours);

    let test = module_path!().split_once("::").unwrap().1;
    let started = start_restricted(
        &program,
        &format!("--ignored --exact {test}::a_restricted_program"),
    );
    let accepted = accept();
    let before_its_first_byte = accepted.is_restricted();
    let server = &accepted.transport.shared.handle;
    exchange(server, false);
    let to_client = verify_named_pipe_same_user(server.as_raw_handle());
    let said = wait_for(&base.path().join("said"));
    fs::write(base.path().join("enough"), "done").unwrap();
    // SAFETY: the process handle is live.
    let ended = unsafe { WaitForSingleObject(started.as_raw_handle().cast(), 60_000) };
    assert!(before_its_first_byte);
    assert!(
        matches!(to_client, Err(PeerIdentityError::SecurityPostureMismatch)),
        "{to_client:?}"
    );
    // Two restricted programs take each other.
    assert_eq!(
        said,
        "ordinary: Err(SecurityPostureMismatch)\nserver: true\nclient: true\nturned away: false\ndone"
    );
    assert_eq!(ended, WAIT_OBJECT_0);
}

/// Starts `program` with a token that names all groups of this one as
/// restricting, so that it may do the same and is restricted all the same.
fn start_restricted(program: &Path, arguments: &str) -> OwnedHandle {
    let done = |worked: i32| assert_ne!(worked, 0, "{}", io::Error::last_os_error());
    let wide = |text: &OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let owned = |handle: HANDLE| {
        // SAFETY: Windows just gave out this handle, and nobody else closes it.
        unsafe { OwnedHandle::from_raw_handle(handle.cast()) }
    };
    let mut token = null_mut();
    let access = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY;
    // SAFETY: the result is writable.
    done(unsafe { OpenProcessToken(GetCurrentProcess(), access, &raw mut token) });
    let token = owned(token);
    // Kept in u64s, as the structures hold pointers.
    let facts = |class| {
        let mut length = 0;
        let mut kept = vec![0_u64; 8192];
        // SAFETY: the buffer is writable for the length that is given.
        done(unsafe {
            GetTokenInformation(
                token.as_raw_handle().cast(),
                class,
                kept.as_mut_ptr().cast(),
                u32::try_from(size_of_val(kept.as_slice())).unwrap(),
                &raw mut length,
            )
        });
        kept
    };
    let (user, groups) = (facts(TokenUser), facts(TokenGroups));
    // SAFETY: Windows wrote these structures, and both buffers outlive their use.
    let mut restricting = unsafe {
        let groups = groups.as_ptr().cast::<TOKEN_GROUPS>();
        let count = (*groups).GroupCount as usize;
        // The structure names one of them, and the others follow it.
        let first = (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>();
        let mut all = std::slice::from_raw_parts(first, count).to_vec();
        all.push((*user.as_ptr().cast::<TOKEN_USER>()).User);
        all
    };
    // The integrity level is listed as a group and can't restrict.
    restricting.retain(|sid| sid.Attributes & SE_GROUP_INTEGRITY as u32 == 0);
    for sid in &mut restricting {
        sid.Attributes = 0;
    }
    let mut restricted = null_mut();
    // SAFETY: the list lives through the call, and the result is writable.
    done(unsafe {
        CreateRestrictedToken(
            token.as_raw_handle().cast(),
            0,
            0,
            null(),
            0,
            null(),
            u32::try_from(restricting.len()).unwrap(),
            restricting.as_ptr(),
            &raw mut restricted,
        )
    });
    let restricted = owned(restricted);
    let mut line = wide(OsStr::new(&format!(
        "\"{}\" {arguments}",
        program.display()
    )));
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).unwrap(),
        ..Default::default()
    };
    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: all texts end with a zero and live through the call.
    done(unsafe {
        CreateProcessAsUserW(
            restricted.as_raw_handle().cast(),
            wide(program.as_os_str()).as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW,
            null(),
            null(),
            &raw const startup,
            &raw mut started,
        )
    });
    drop(owned(started.hThread));
    owned(started.hProcess)
}
