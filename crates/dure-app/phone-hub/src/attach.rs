//! An `Attach` request: the phone's connection becomes the terminal stream of
//! one box's Hmux sessions.
//!
//! This desktop's own box is served by a local `hmux mobile-gateway` process;
//! a remote box by the gateway the hub's host opens there. Either way the
//! frames are copied through as they are, observed only for the terminal
//! width ([`super::terminal_width`]). A box this hub does not know gets
//! nothing.

use super::host::RemoteGateway;
use super::listener::TlsConnection;
use super::permission::PhonePermission;
use super::server::{GatewayProcess, ServedHub};
use super::terminal_width::{self, ConnectionObserver, Direction};
use super::trouble::{HubTrouble, TerminalStep, report};
use dure_hub_protocol::attach::{Failure, Outcome};
use hebbian_bounded_process::{CommandSpec, person_launch};
use hmux_client::gateway_invocation;
use hmux_client::transport::DEFAULT_MAX_FRAME_BYTES;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Serve the terminal stream of `box_id` until either side closes.
///
/// A phone that is removed meanwhile loses it at once, and nothing it typed is
/// passed on after that.
pub(super) fn serve(
    mut tls: TlsConnection,
    hub: &ServedHub<'_>,
    device_id: &str,
    writable: bool,
    box_id: &str,
    requested: bool,
) {
    let asked = &hub.permission;
    if !asked.holds() {
        return;
    }
    let reply = Reply { requested, asked };
    if let Some(gateway) = hub.gateway.filter(|gateway| gateway.box_id == box_id) {
        let phone_terminal = hub
            .notices
            .map(|notices| (Arc::clone(notices), device_id.to_string()));
        let observer = hub.terminal_widths.map(|widths| {
            widths.connect_with_activity(terminal_width::Route::local(), phone_terminal)
        });
        serve_gateway(tls, gateway, writable, observer, hub, reply);
    } else if let Some(host) = hub.source.remote_host(box_id) {
        match hub.source.remote_gateway(&host, writable, asked) {
            Err(error) => {
                if let Some(code) = error.failure {
                    reply.send(&mut tls, Outcome::Failed { code });
                }
            }
            Ok(gateway) => {
                let observer = hub
                    .terminal_widths
                    .map(|widths| widths.connect(terminal_width::Route::remote(host.id.clone())));
                if let Some(connection) = hub.connection {
                    let ends = Arc::clone(&gateway.interrupt);
                    connection.ends_with(move || ends.interrupt());
                }
                serve_remote_gateway(tls, gateway, observer, reply);
            }
        }
    }
}

/// Report that a phone that is still there gets no terminal of another Host,
/// with the code for why, if there is one.
pub(crate) fn other_host_not_opened(
    asked: &PhonePermission,
    why: Option<&'static str>,
    words: &dyn std::fmt::Display,
) {
    if asked.holds() {
        not_opened(TerminalStep::OtherHost(why), None, words);
    }
}

/// Consumed at the boundary between setup and the unmodified Hmux stream.
struct Reply<'a> {
    requested: bool,
    asked: &'a PhonePermission,
}

impl Reply<'_> {
    fn send(self, writer: &mut impl Write, outcome: Outcome) -> bool {
        if !self.requested {
            return self.asked.holds();
        }
        let Ok(frame) = outcome.encode() else {
            return false;
        };
        self.asked.holds()
            && writer
                .write_all(&frame)
                .and_then(|()| writer.flush())
                .is_ok()
    }
}

fn not_opened(step: TerminalStep, errno: Option<i32>, words: &dyn std::fmt::Display) {
    report(HubTrouble::Terminal(step), errno, words);
}

fn serve_remote_gateway(
    tls: TlsConnection,
    gateway: RemoteGateway,
    observer: Option<Arc<ConnectionObserver>>,
    reply: Reply<'_>,
) {
    let Ok((reader, mut writer, interrupt)) = dure_hub_protocol::tls::split(tls) else {
        return;
    };
    let reader = WhileAsked {
        reader,
        asked: reply.asked.clone(),
    };
    if !reply.send(&mut writer, Outcome::Opened) {
        gateway.interrupt.interrupt();
        return;
    }
    copy_gateway(reader, writer, || interrupt.interrupt(), gateway, observer);
}

/// What a phone says, as long as it may say anything: after its removal it has
/// ended, also where more had already arrived.
struct WhileAsked<R> {
    reader: R,
    asked: PhonePermission,
}

impl<R: Read> Read for WhileAsked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.reader.read(buffer)?;
        Ok(if self.asked.holds() { read } else { 0 })
    }
}

/// Copy frames between whoever attached and a remote box's gateway until
/// either side ends. `end` ends the attached side, also for a reader that is
/// waiting on it.
pub(super) fn copy_gateway(
    mut reader: impl Read + Send,
    mut writer: impl Write,
    end: impl FnOnce(),
    mut gateway: RemoteGateway,
    observer: Option<Arc<ConnectionObserver>>,
) {
    std::thread::scope(|scope| {
        let upstream_observer = observer.clone();
        let upstream = scope.spawn(move || {
            while let Ok(Some(frame)) = read_hmux_frame(&mut reader, DEFAULT_MAX_FRAME_BYTES) {
                if let Some(observer) = &upstream_observer {
                    observer.observe(Direction::Upstream, &frame);
                }
                if gateway.writer.write_frame(&frame).is_err() {
                    break;
                }
            }
            if let Some(observer) = &upstream_observer {
                observer.close();
            }
            // The phone is done or gone. The gateway ends once it has no more
            // input, as this box's own does when its stdin closes.
            let _ = gateway.writer.close_write();
        });
        let _ = terminal_width::copy_observed(
            &mut gateway.reader,
            &mut writer,
            observer.as_deref(),
            Direction::Downstream,
        );
        end();
        gateway.interrupt.interrupt();
        let _ = upstream.join();
    });
}

fn read_hmux_frame(
    reader: &mut impl std::io::Read,
    maximum: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut prefix = [0_u8; 4];
    if reader.read(&mut prefix[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut prefix[1..])?;
    let length = u32::from_be_bytes(prefix) as usize;
    if length > maximum {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Hmux frame exceeds the protocol limit",
        ));
    }
    let mut frame = Vec::with_capacity(4 + length);
    frame.extend_from_slice(&prefix);
    frame.resize(4 + length, 0);
    reader.read_exact(&mut frame[4..])?;
    Ok(Some(frame))
}

fn serve_gateway(
    mut tls: TlsConnection,
    gateway: &GatewayProcess,
    writable: bool,
    observer: Option<Arc<ConnectionObserver>>,
    hub: &ServedHub<'_>,
    reply: Reply<'_>,
) {
    if let Some(Err(detail)) = gateway.verify.as_ref().map(|check| check()) {
        not_opened(TerminalStep::Verify, None, &detail);
        reply.send(
            &mut tls,
            Outcome::Failed {
                code: Failure::Verify,
            },
        );
        return;
    }
    let mut command = match gateway_command(gateway, writable) {
        Ok(command) => command,
        Err(detail) => {
            not_opened(TerminalStep::Capabilities, None, &detail);
            reply.send(
                &mut tls,
                Outcome::Failed {
                    code: Failure::Capabilities,
                },
            );
            return;
        }
    };
    let Ok((reader, mut writer, interrupt)) = dure_hub_protocol::tls::split(tls) else {
        return;
    };
    let asked = hub.permission.clone();
    let mut reader = WhileAsked { reader, asked };
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            not_opened(TerminalStep::Start, error.raw_os_error(), &error);
            reply.send(
                &mut writer,
                Outcome::Failed {
                    code: Failure::Start,
                },
            );
            return;
        }
    };
    let (Some(mut input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    if !reply.send(&mut writer, Outcome::Opened) {
        let _ = child.kill();
        let _ = child.wait();
        return;
    }
    let child = Arc::new(Mutex::new(child));
    let end = move |child: &Mutex<Child>| {
        // One that ended already gets no signal.
        let _ = child.lock().unwrap_or_else(PoisonError::into_inner).kill();
    };
    if let Some(connection) = hub.connection {
        // With its phone, whatever it is in the middle of.
        let child = Arc::clone(&child);
        connection.ends_with(move || end(&child));
    }

    std::thread::scope(|scope| {
        let upstream_observer = observer.clone();
        let upstream = scope.spawn(move || {
            terminal_width::copy_observed(
                &mut reader,
                &mut input,
                upstream_observer.as_deref(),
                Direction::Upstream,
            )
        });
        let _ = terminal_width::copy_observed(
            &mut output,
            &mut writer,
            observer.as_deref(),
            Direction::Downstream,
        );
        interrupt.interrupt();
        end(&child);
        let _ = upstream.join();
    });
    let _ = child.lock().unwrap_or_else(PoisonError::into_inner).wait();
}

/// How long the hub waits for its Hmux to say what it knows.
const CAPABILITIES_TIMEOUT: Duration = Duration::from_secs(5);

/// The most of `hmux capabilities` the hub reads.
const CAPABILITIES_LIMIT: usize = 64 * 1024;

/// The gateway process for a phone, watching or, if `writable`, typing.
///
/// The phone starts, ends and types into no session by request. A gateway
/// that knows `--login` hears that on its command line, as `--login phone`.
/// One older than that refuses the same requests by `SSH_ORIGINAL_COMMAND`,
/// set here for it, as a current one also refuses by it a line that says
/// nothing of who opened it. Which one it is
/// the binary says itself, asked before each spawn because the host's Hmux
/// can change while the hub runs; an answer that can't be read opens nothing.
fn gateway_command(
    gateway: &GatewayProcess,
    writable: bool,
) -> Result<std::process::Command, String> {
    let knows_login = knows_login(&gateway.binary)?;
    // The discovery root is the explicit flag. No inherited override names
    // another root or binary: the gateway serves the box the host chose.
    let mut command = std::process::Command::new(&gateway.binary);
    command
        .env_remove("DURE_HMUX_BIN")
        .env_remove("HMUX_DISCOVERY_ROOT")
        .env_remove("HMUX_CLI")
        .arg("--discovery-root")
        .arg(&gateway.discovery_root)
        .arg("mobile-gateway")
        .arg("--role")
        .arg(if writable { "controller" } else { "observer" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if knows_login {
        command
            .arg(gateway_invocation::LOGIN_OPTION)
            .arg(gateway_invocation::PHONE_LOGIN);
    } else {
        command.env("SSH_ORIGINAL_COMMAND", "dure-hub");
    }
    // The phone starts terminals and changes files through the gateway.
    person_launch::restore(&mut command);
    Ok(command)
}

/// Whether `binary`'s gateway knows `--login`, as its `hmux capabilities`
/// lists it.
fn knows_login(binary: &std::path::Path) -> Result<bool, String> {
    let mut command = CommandSpec::new(binary);
    command.arg("capabilities");
    let output = hebbian_bounded_process::run(&command, CAPABILITIES_TIMEOUT, CAPABILITIES_LIMIT)
        .map_err(|failure| format!("hmux capabilities could not run: {failure:?}"))?;
    if !output.status.success() || output.exceeded_limit {
        return Err("hmux capabilities gave no answer".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim() == gateway_invocation::LOGIN_CAPABILITY))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames that had already arrived when the phone was removed are not passed on.
    #[test]
    fn what_a_removed_phone_typed_is_not_passed_on() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let framed = |payload: &[u8]| {
            let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
            frame.extend_from_slice(payload);
            frame
        };
        let (before, after) = (framed(b"before"), framed(b"after"));
        let there = Arc::new(AtomicBool::new(true));
        let paired = Arc::clone(&there);
        let mut phone = WhileAsked {
            reader: std::io::Cursor::new([before.clone(), after].concat()),
            asked: PhonePermission::given_while(move || paired.load(Ordering::SeqCst)),
        };
        let mut read = || read_hmux_frame(&mut phone, DEFAULT_MAX_FRAME_BYTES);
        assert_eq!(read().unwrap().unwrap(), before);
        there.store(false, Ordering::SeqCst);
        assert!(read().unwrap().is_none());
    }

    #[test]
    fn remote_gateway_frame_boundary_is_preserved_and_bounded() {
        let mut encoded = 3_u32.to_be_bytes().to_vec();
        encoded.extend_from_slice(b"abc");
        assert_eq!(
            read_hmux_frame(&mut encoded.as_slice(), 3).unwrap(),
            Some(encoded)
        );

        let error = read_hmux_frame(&mut 4_u32.to_be_bytes().as_slice(), 3).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(read_hmux_frame(&mut [].as_slice(), 3).unwrap(), None);
    }

    /// A gateway process whose binary is a stand-in that answers
    /// `capabilities` with `capabilities`, or fails it with `None`.
    #[cfg(unix)]
    fn gateway_answering(folder: &std::path::Path, capabilities: Option<&str>) -> GatewayProcess {
        let binary = folder.join("hmux");
        let answer = match capabilities {
            Some(listed) => format!("printf '%s\\n' '{listed}'"),
            None => "exit 2".to_string(),
        };
        crate::fixture_executable::write_fixture_executable(
            &binary,
            format!("#!/bin/sh\n[ \"$1\" = capabilities ] && {{ {answer}; }}\nexit 0\n"),
        );
        GatewayProcess::new("box".into(), binary, folder.join("discovery"))
    }

    #[cfg(unix)]
    fn arguments(command: &std::process::Command) -> Vec<String> {
        command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    #[cfg(unix)]
    fn variable<'a>(command: &'a std::process::Command, name: &str) -> Option<&'a std::ffi::OsStr> {
        command
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
    }

    /// A gateway that knows `--login` is opened for a phone on its command
    /// line, and nothing else says so.
    #[cfg(unix)]
    #[test]
    fn the_hubs_gateway_says_it_is_for_a_phone_to_an_hmux_that_knows_how() {
        let folder = tempfile::tempdir().unwrap();
        let gateway = gateway_answering(
            folder.path(),
            Some(&format!(
                "pairing_v1\n{}",
                hmux_client::gateway_invocation::LOGIN_CAPABILITY
            )),
        );
        for (writable, role) in [(false, "observer"), (true, "controller")] {
            let command = gateway_command(&gateway, writable).unwrap();
            assert_eq!(
                arguments(&command),
                [
                    "--discovery-root",
                    &folder.path().join("discovery").to_string_lossy(),
                    "mobile-gateway",
                    "--role",
                    role,
                    "--login",
                    "phone",
                ]
            );
            assert_eq!(variable(&command, "SSH_ORIGINAL_COMMAND"), None);
        }
    }

    /// An Hmux older than `--login` refuses a phone's requests by the
    /// variable it always went by, and is never sent an option it doesn't
    /// know. One whose answer can't be read opens no gateway.
    #[cfg(unix)]
    #[test]
    fn an_older_hmux_gets_the_line_it_knows_and_an_unreadable_one_none() {
        let folder = tempfile::tempdir().unwrap();
        let older = gateway_answering(folder.path(), Some("pairing_v1\nsession_liveness_v1"));
        let command = gateway_command(&older, true).unwrap();
        assert!(
            !arguments(&command)
                .iter()
                .any(|argument| argument == "--login")
        );
        assert_eq!(
            variable(&command, "SSH_ORIGINAL_COMMAND"),
            Some(std::ffi::OsStr::new("dure-hub"))
        );

        let failing = gateway_answering(folder.path(), None);
        assert!(gateway_command(&failing, true).is_err());
    }
}
