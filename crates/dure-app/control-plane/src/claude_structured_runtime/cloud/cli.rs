//! The hosted launch needs a terminal. Nothing ever answers a prompt on it.
//! Follow-ups use only the documented non-interactive JSON queue operation.
use super::{CommandError, failure};
use std::fs::File;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::{sleep, timeout};

const LIMIT: usize = 64 * 1024;
const WAIT: Duration = Duration::from_secs(30);

pub(super) async fn check(program: &Path) -> Result<(), CommandError> {
    let output = timeout(
        Duration::from_secs(5),
        Command::new(program)
            .envs(hebbian_bounded_process::person_launch::path_override())
            .arg("--help")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .filter(|out| out.status.success())
    .ok_or_else(|| failure("cloud_claude_missing"))?;
    let help = String::from_utf8_lossy(&output.stdout);
    if !help
        .lines()
        .any(|line| line.trim_start().starts_with("--cloud ") && line.contains("session_id"))
    {
        return Err(failure("cloud_claude_old"));
    }
    Ok(())
}

pub(crate) fn valid_session(id: &str) -> bool {
    id.strip_prefix("session_")
        .or_else(|| id.strip_prefix("cse_"))
        .is_some_and(|suffix| {
            (1..=160).contains(&suffix.len())
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

fn session_from_link(link: &str) -> Option<&str> {
    let id = link
        .strip_prefix("https://claude.ai/code/")?
        .split('?')
        .next()?;
    valid_session(id).then_some(id)
}

fn launch_receipt(text: &str) -> Option<String> {
    // Never extract a link embedded in the task title or a diagnostic.
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.find(|line| line.starts_with("Created cloud session:"))?;
    let id = session_from_link(lines.next()?.strip_prefix("View: ")?)?;
    let resume = lines
        .next()?
        .strip_prefix("Resume with: claude --teleport ")?;
    (resume == id && lines.next().is_none()).then(|| id.to_owned())
}

fn json_receipt(text: &[u8], expected: &str) -> bool {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(text) else {
        return false;
    };
    v["ok"] == true
        && v["session_id"] == expected
        && v["url"].as_str().and_then(session_from_link) == Some(expected)
}

/// Windows gives a program a terminal of another kind, which this can't open
/// yet.
#[cfg(windows)]
fn terminal() -> io::Result<(File, File)> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(unix)]
fn terminal() -> io::Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 42,
        ws_col: 160,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty writes two new descriptors on success. A null name
    // avoids the unbounded name buffer. Each descriptor is owned once below.
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptors were just opened and have not been wrapped yet.
    let (reader, tty) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    for fd in [reader.as_raw_fd(), tty.as_raw_fd()] {
        // SAFETY: both files stay open throughout configuration.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: the master is a new, owned PTY. Reads must yield while Claude
    // checks login, network and trust so that a timeout can reap the child.
    if unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok((reader, tty))
}

pub(super) async fn launch(mut command: Command, prompt: &str) -> Result<String, CommandError> {
    let unknown = super::unconfirmed;
    let (mut reader, tty) = terminal().map_err(|_| failure("cloud_claude_terminal"))?;
    let mut child = command
        .args(["--cloud", prompt])
        .env("TERM", "xterm-256color")
        .stdin(
            tty.try_clone()
                .map_err(|_| failure("cloud_claude_terminal"))?,
        )
        .stdout(
            tty.try_clone()
                .map_err(|_| failure("cloud_claude_terminal"))?,
        )
        .stderr(tty)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| failure("cloud_claude_missing"))?;
    drop(command);
    let result = timeout(WAIT, async {
        let mut data = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let status = child.try_wait().map_err(|_| unknown())?;
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) if data.len() + n <= LIMIT => data.extend_from_slice(&buffer[..n]),
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            || e.raw_os_error() == Some(libc::EIO) =>
                    {
                        break;
                    }
                    _ => return Err(unknown()),
                }
            }
            let raw = String::from_utf8_lossy(&data);
            let text = plain(&raw);
            // The session exists from this line on, and it ends with the task's
            // title, which can hold a diagnostic's words.
            let refusal = (!text
                .lines()
                .any(|line| line.trim_start().starts_with("Created cloud session:")))
            .then(|| diagnostic(&text))
            .flatten();
            if let Some(status) = status {
                if status.success()
                    && let Some(id) = launch_receipt(&text)
                {
                    return Ok(id);
                }
                return Err(refusal.unwrap_or_else(unknown));
            }
            if let Some(error) = refusal {
                return Err(error);
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| Err(unknown()));
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

// Cursor movement in Ink may replace spaces. Never echo terminal output into
// Work: it may include identities, the task, or a login challenge.
fn plain(raw: &str) -> String {
    let mut result = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.next() {
                Some('[') => {
                    chars.by_ref().find(|c| ('@'..='~').contains(c));
                }
                Some(']') => {
                    let end = chars.by_ref().find(|c| *c == '\x07' || *c == '\x1b');
                    if end == Some('\x1b') {
                        chars.next();
                    }
                }
                _ => {}
            }
        } else if ch == '\n' || !ch.is_control() {
            result.push(ch);
        }
    }
    result
}

fn diagnostic(text: &str) -> Option<CommandError> {
    let compact = text.split_whitespace().collect::<String>().to_lowercase();
    if compact.contains("trustthisfolder?") || compact.contains("yes,itrustthisfolder") {
        Some(failure("cloud_claude_trust"))
    } else if compact.contains("notloggedin")
        || compact.contains("pleaselogin")
        || compact.contains("pleasesignin")
    {
        Some(failure("cloud_claude_login"))
    } else {
        None
    }
}

pub(super) async fn send(mut command: Command, id: &str, input: &str) -> Result<(), CommandError> {
    if !valid_session(id) {
        return Err(failure("cloud_claude_session"));
    }
    let unknown = super::unconfirmed;
    let mut child = command
        .args(["-p", "--cloud", id, "--output-format", "json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| failure("cloud_claude_missing"))?;
    let mut stdin = child.stdin.take().ok_or_else(unknown)?;
    let stdout = child.stdout.take().ok_or_else(unknown)?;
    let result = timeout(WAIT, async {
        let mut out = Vec::new();
        stdin
            .write_all(input.as_bytes())
            .await
            .map_err(|_| unknown())?;
        drop(stdin);
        stdout
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut out)
            .await
            .map_err(|_| unknown())?;
        if out.len() > LIMIT
            || !child.wait().await.map_err(|_| unknown())?.success()
            || !json_receipt(&out, id)
        {
            return Err(unknown());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err(unknown()));
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}
