//! Editing `~/.ssh/authorized_keys` without breaking anyone else's access.
//!
//! This is a destructive edit to a file that other things depend on, so the
//! byte model is stated explicitly rather than left to `OpenOptions::append`.
//!
//! The specific failure this exists to prevent: an `authorized_keys` whose last
//! line has no trailing newline. A naive append concatenates the new entry onto
//! the tail of somebody's existing key, producing one corrupt line where there
//! were two valid ones — and the visible symptom is that *their* key silently
//! stops working, not that ours failed. So the rule here is stronger than "add
//! a newline if needed": **the original bytes must remain a byte-for-byte
//! prefix of the result.** Anything else is a rewrite of lines we did not add.
//!
//! Why a temp-file rename rather than an in-place `write_all`: a crash or a
//! full disk halfway through an in-place write leaves a truncated
//! `authorized_keys`, which locks the owner out of their own server. A rename
//! is atomic on both APFS and every Linux filesystem we target, so the file is
//! either the old one or the new one.
//!
//! Why the sidecar lock rather than locking `authorized_keys` itself: the
//! rename replaces the inode, so a lock held on the target would be dropped by
//! our own success and would not exclude a second `hmux pair` racing us. The
//! lock has to live on something we never replace.

use super::entry;
use fs2::FileExt as _;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Name of the lock file placed beside `authorized_keys`.
const LOCK_FILE_NAME: &str = ".hmux-pairing.lock";

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AppendOutcome {
    /// The exact key is already on file; nothing was written.
    AlreadyPresent,
    /// The bytes the file should now hold. The input is a prefix of these.
    Appended(Vec<u8>),
}

/// Appends `entry` as its own line, leaving every pre-existing byte untouched.
///
/// `entry` must be a single line with no terminator; callers get that from
/// [`super::entry::AuthorizedKeyEntry`], which refuses embedded newlines.
pub(crate) fn append_entry(existing: &[u8], entry: &str) -> AppendOutcome {
    if fields(entry.as_bytes())
        .is_some_and(|(_, key)| matching_options(existing, key).next().is_some())
    {
        return AppendOutcome::AlreadyPresent;
    }
    let mut appended = Vec::with_capacity(existing.len() + entry.len() + 2);
    appended.extend_from_slice(existing);
    // The separator is added rather than the tail rewritten: a file that ends
    // mid-line keeps that line intact and gains a terminator, so the reader
    // sees two lines where it previously saw one truncated one.
    if !appended.is_empty() && !appended.ends_with(b"\n") {
        appended.push(b'\n');
    }
    appended.extend_from_slice(entry.as_bytes());
    appended.push(b'\n');
    AppendOutcome::Appended(appended)
}

/// Only the fields sshd reads as a key. The optional first field can
/// contain spaces and escaped quotes. Never decode the file or its comments.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key<'a> {
    algorithm: &'a [u8],
    data: &'a [u8],
}

impl Key<'_> {
    pub(super) fn public_key(self) -> Option<entry::PhonePublicKey> {
        let algorithm = std::str::from_utf8(self.algorithm).ok()?;
        let data = std::str::from_utf8(self.data).ok()?;
        entry::PhonePublicKey::parse(&format!("{algorithm} {data}")).ok()
    }
}

pub(super) fn fields(line: &[u8]) -> Option<(&[u8], Key<'_>)> {
    let line = line.trim_ascii_start();
    if line.is_empty() || line.starts_with(b"#") {
        return None;
    }
    let mut quoted = false;
    let mut bytes = line.iter().enumerate().peekable();
    let end = loop {
        let (i, byte) = bytes.next()?;
        match byte {
            b'\\' if quoted && bytes.peek().is_some_and(|(_, b)| **b == b'"') => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b' ' | b'\t' if !quoted => break i,
            _ => {}
        }
    };
    let first = &line[..end];
    let algorithm = |s: &[u8]| entry::ACCEPTED_ALGORITHMS.iter().any(|a| a.as_bytes() == s);
    let mut words = line[end..]
        .split(u8::is_ascii_whitespace)
        .filter(|v| !v.is_empty());
    let (options, kind) = if algorithm(first) {
        (&line[..0], first)
    } else {
        (first, words.next().filter(|s| algorithm(s))?)
    };
    Some((
        options,
        Key {
            algorithm: kind,
            data: words.next()?,
        },
    ))
}

pub(super) fn is_restricted(line: &str) -> bool {
    let Some((options, _)) = fields(line.as_bytes()) else {
        return false;
    };
    std::str::from_utf8(options).is_ok_and(restricted_options)
}

pub(super) fn restricted_options(options: &str) -> bool {
    entry::forced_command_of(options)
        .is_some_and(|command| options == entry::pairing_options(&command))
}

/// Match complete option fields. A controller without allow-create was
/// the default writable pairing before September 2026.
fn managed(options: &[u8], recorded: &[u8], others: &[String]) -> bool {
    if options.is_empty() {
        return false;
    }
    options == recorded
        || others.iter().any(|text| text.as_bytes() == options)
        || [(false, false), (false, true), (true, false), (true, true)]
            .iter()
            .any(|&(write, create)| {
                let command = hmux_client::gateway_invocation::pairing_invocation(write, create);
                options == entry::pairing_options(&command).as_bytes()
            })
}

fn matching_options<'a>(existing: &'a [u8], key: Key<'a>) -> impl Iterator<Item = &'a [u8]> {
    terminated_lines(existing).filter_map(move |line| {
        let (options, other) = fields(line_content(line))?;
        (other == key).then_some(options)
    })
}

/// A broken line cannot supply access when adding a key. On removal it
/// still prevents us from promising absence. Ignore comments and other keys.
fn may_contain_key(existing: &[u8], key: Key<'_>) -> bool {
    terminated_lines(existing).any(|line| {
        let line = line_content(line).trim_ascii_start();
        match fields(line) {
            Some((_, other)) => other == key,
            None => {
                !line.starts_with(b"#")
                    && line
                        .split(u8::is_ascii_whitespace)
                        .any(|word| word == key.data)
            }
        }
    })
}

/// Remove all managed copies in one edit, optionally replacing the first
/// in place. None means no managed line matched, while an identical
/// replacement still counts as a match.
fn remove_entry(existing: &[u8], entry: &str, others: &[String], replace: bool) -> Option<Vec<u8>> {
    let (recorded, key) = fields(entry.as_bytes())?;
    let mut kept = Vec::with_capacity(existing.len());
    let mut removed = false;
    for line in terminated_lines(existing) {
        let content = line_content(line);
        if fields(content)
            .is_some_and(|(options, other)| other == key && managed(options, recorded, others))
        {
            if replace && !removed {
                kept.extend_from_slice(entry.as_bytes());
                kept.extend_from_slice(&line[content.len()..]);
            }
            removed = true;
        } else {
            kept.extend_from_slice(line);
        }
    }
    removed.then_some(kept)
}

/// Splits into lines that still carry their own terminator, so reassembling by
/// concatenation reproduces the input exactly — including a final line with no
/// newline, which is the case this module exists for.
fn terminated_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(rest.len(), |index| index + 1);
        let (line, remainder) = rest.split_at(end);
        rest = remainder;
        Some(line)
    })
}

fn line_content(line: &[u8]) -> &[u8] {
    let without_newline = line.strip_suffix(b"\n").unwrap_or(line);
    without_newline
        .strip_suffix(b"\r")
        .unwrap_or(without_newline)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AppliedChange {
    Written,
    Unmanaged,
    AlreadyPresent,
}

/// Where a home directory's `authorized_keys` lives, and how to edit it safely.
pub(crate) struct AuthorizedKeysFile {
    path: PathBuf,
    secondary: PathBuf,
}

impl AuthorizedKeysFile {
    pub(crate) fn in_home(home: &Path) -> Self {
        let [path, secondary] = Self::read_by_sshd_by_default(home);
        Self { path, secondary }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Every file sshd reads an account's keys from unless it is set up to
    /// read them elsewhere: this one, and the older second file beside it.
    pub(crate) fn read_by_sshd_by_default(home: &Path) -> [PathBuf; 2] {
        let file = home.join(".ssh").join("authorized_keys");
        let second = file.with_file_name("authorized_keys2");
        [file, second]
    }

    /// Pairing and On both set the restrictions at the first managed copy.
    /// sshd takes the first matching line, including a personal one.
    pub(crate) fn append<T>(
        &self,
        entry: &str,
        others: &[String],
        pairing: bool,
        after_rights_change: impl FnOnce() -> T,
    ) -> io::Result<(AppliedChange, Option<T>)> {
        let directory = self.ssh_directory()?;
        let _lock = DirectoryLock::acquire(&directory, None)?;
        let existing = read_optional(&self.path)?;
        let (recorded, key) =
            fields(entry.as_bytes()).ok_or_else(|| io::Error::other("invalid pairing key"))?;
        let mut matches = matching_options(&existing, key).peekable();
        let mut unmanaged = false;
        let mut rights_changed = false;
        let edit = if matches.peek().is_some() {
            // Any managed copy could have admitted an earlier gateway.
            // Only the complete options field determines its rights.
            for (index, options) in matches.enumerate() {
                if managed(options, recorded, others) {
                    rights_changed |= options != recorded;
                } else if !pairing || index == 0 {
                    unmanaged = true;
                }
            }
            remove_entry(&existing, entry, others, true).filter(|contents| *contents != existing)
        } else {
            match append_entry(&existing, entry) {
                AppendOutcome::AlreadyPresent => None,
                AppendOutcome::Appended(contents) => Some(contents),
            }
        };
        if let Some(contents) = &edit {
            self.replace_contents(&directory, contents)?;
        }
        let change = if unmanaged {
            AppliedChange::Unmanaged
        } else if edit.is_some() {
            AppliedChange::Written
        } else {
            AppliedChange::AlreadyPresent
        };
        // End older gateways under the lock before the phone can receive
        // the answer and open a connection with its new rights.
        Ok((
            change,
            (edit.is_some() && rights_changed).then(after_rights_change),
        ))
    }

    /// Withdraw a pairing under the same lock. When a pairing survives,
    /// replace only managed copies, even if the original line is missing.
    pub(crate) fn remove<T>(
        &self,
        entry: &str,
        others: &[String],
        replace_only: bool,
        deadline: Instant,
        after: impl FnOnce() -> T,
    ) -> io::Result<(Option<AppliedChange>, T)> {
        let directory = self.ssh_directory()?;
        let _lock = DirectoryLock::acquire(&directory, Some(deadline))?;
        let existing = read_optional(&self.path)?;
        let (_, key) =
            fields(entry.as_bytes()).ok_or_else(|| io::Error::other("invalid pairing key"))?;
        let secondary = !replace_only && may_contain_key(&read_optional(&self.secondary)?, key);
        let matched = remove_entry(&existing, entry, others, replace_only);
        let missing = replace_only && matched.is_none();
        let edit = matched.filter(|contents| *contents != existing);
        if let Some(contents) = &edit {
            self.replace_contents(&directory, contents)?;
        }
        let change = if secondary
            || (!replace_only && may_contain_key(edit.as_deref().unwrap_or(&existing), key))
        {
            AppliedChange::Unmanaged
        } else if edit.is_some() {
            AppliedChange::Written
        } else {
            AppliedChange::AlreadyPresent
        };
        // A prior edit may have changed the line without ending gateways.
        // Publish every withdrawal under the lock, even on a retry.
        Ok(((!missing).then_some(change), after()))
    }

    fn ssh_directory(&self) -> io::Result<PathBuf> {
        let directory = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("authorized_keys path has no parent directory"))?
            .to_path_buf();
        std::fs::create_dir_all(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // sshd refuses a group- or world-writable ~/.ssh outright, so a
            // directory we had to create must arrive already narrow rather than
            // inheriting whatever umask the operator happens to run.
            let mode = std::fs::metadata(&directory)?.permissions().mode();
            if mode & 0o077 != 0 {
                std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(directory)
    }

    fn replace_contents(&self, directory: &Path, contents: &[u8]) -> io::Result<()> {
        let temporary = directory.join(format!(".hmux-authorized_keys.{}", std::process::id()));
        // Fresh file every time: an inherited one could be a symlink an
        // attacker planted, and `create_new` turns that into a refusal.
        let _ = std::fs::remove_file(&temporary);
        let mut handle = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&self.path)
                .map(|metadata| metadata.permissions().mode() & 0o7777)
                .unwrap_or(0o600);
            handle.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        let write = handle
            .write_all(contents)
            .and_then(|()| handle.sync_all())
            .and_then(|()| std::fs::rename(&temporary, &self.path));
        if write.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        write
    }
}

fn read_optional(path: &Path) -> io::Result<Vec<u8>> {
    match File::open(path) {
        Ok(mut file) => {
            let mut contents = Vec::new();
            file.read_to_end(&mut contents)?;
            Ok(contents)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// All locks on the server side of a removal share one budget.
pub(crate) fn lock_until(file: &File, deadline: Instant) -> io::Result<()> {
    loop {
        match file.try_lock_exclusive() {
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "pairing lock is still held",
                    ));
                }
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
            result => return result,
        }
    }
}

struct DirectoryLock(File);

impl DirectoryLock {
    fn acquire(directory: &Path, deadline: Option<Instant>) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(LOCK_FILE_NAME))?;
        match deadline {
            Some(deadline) => lock_until(&file, deadline)?,
            None => file.lock_exclusive()?,
        }
        Ok(Self(file))
    }
}

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "restrict,command=\"hmux mobile-gateway\" ssh-ed25519 AAAAC3Nz phone";

    #[test]
    fn appending_to_a_file_without_a_trailing_newline_keeps_every_original_byte() {
        let existing = b"ssh-ed25519 AAAAsomebodyelse laptop\nssh-rsa AAAAB3 no-newline-here";
        let AppendOutcome::Appended(result) = append_entry(existing, ENTRY) else {
            panic!("a file missing the entry must be appended to");
        };
        assert!(
            result.starts_with(existing),
            "the original bytes must survive verbatim, got {:?}",
            String::from_utf8_lossy(&result)
        );
        let lines: Vec<&[u8]> = result.split(|byte| *byte == b'\n').collect();
        assert_eq!(lines[1], b"ssh-rsa AAAAB3 no-newline-here");
        assert_eq!(lines[2], ENTRY.as_bytes());
    }

    #[test]
    fn appending_to_an_empty_file_does_not_open_with_a_blank_line() {
        let AppendOutcome::Appended(result) = append_entry(b"", ENTRY) else {
            panic!("an empty file must be appended to");
        };
        assert_eq!(result, format!("{ENTRY}\n").into_bytes());
    }

    #[test]
    fn an_entry_already_on_file_is_not_appended_twice() {
        let existing = format!("ssh-rsa AAAAB3 other\n{ENTRY}\n").into_bytes();
        assert_eq!(
            append_entry(&existing, ENTRY),
            AppendOutcome::AlreadyPresent
        );
    }

    #[test]
    fn removing_an_entry_leaves_the_other_lines_in_order() {
        let existing = format!("first AAAA a\n{ENTRY}\nlast AAAA b\n").into_bytes();
        let removed = remove_entry(&existing, ENTRY, &[], false).expect("the entry was present");
        assert_eq!(removed, b"first AAAA a\nlast AAAA b\n");
    }

    #[test]
    fn removing_an_absent_entry_reports_absence_rather_than_rewriting() {
        assert!(remove_entry(b"first AAAA a\n", ENTRY, &[], false).is_none());
    }

    #[test]
    fn openssh_skips_only_a_quote_after_a_backslash() {
        let line = r#"command="a\\" x" ssh-ed25519 AAAA"#;
        assert_eq!(fields(line.as_bytes()).unwrap().0, br#"command="a\\" x""#);
        assert_eq!(entry::forced_command_of(line).unwrap(), r#"a\" x"#);
    }

    #[test]
    fn the_restricted_options_round_trip_a_custom_command() {
        let options = entry::pairing_options(r#"echo "a\b""#);
        assert!(is_restricted(&format!("{options} ssh-ed25519 AAAA")));
        assert!(!is_restricted(&format!("{options},pty ssh-ed25519 AAAA")));
    }

    #[test]
    fn key_identity_ignores_comments_but_never_searches_inside_them_or_options() {
        let key = "ssh-ed25519 AAAAC3Nz";
        let own = format!("from=\"a,b\",command=\"echo \\\"a b\\\"\" {key} own");
        let other =
            format!("# {ENTRY}\r\nssh-rsa AAAAC3Nz {key}\nssh-ed25519 AAAAC3Ny near\n{own}");
        let lines = format!(
            "{ENTRY}\r\n{}\n{other}",
            ENTRY.replace(" phone", " changed")
        );
        assert_eq!(
            remove_entry(lines.as_bytes(), ENTRY, &[], false).unwrap(),
            other.as_bytes()
        );
        assert_eq!(
            append_entry(other.as_bytes(), ENTRY),
            AppendOutcome::AlreadyPresent
        );
        let decoy = format!(
            "# {ENTRY}\nssh-rsa AAAAC3Nz {key}\ncommand=\"echo {key}\" ssh-ed25519 AAAAC3Ny\n"
        );
        assert!(matches!(
            append_entry(decoy.as_bytes(), ENTRY),
            AppendOutcome::Appended(_)
        ));
    }

    #[test]
    fn a_rights_change_publishes_after_the_write_and_before_unlocking() {
        let home = tempfile::tempdir().unwrap();
        let file = AuthorizedKeysFile::in_home(home.path());
        let watch = r#"command="watch",restrict ssh-ed25519 AAAAC3Nz phone"#;
        let typing = r#"command="type",restrict ssh-ed25519 AAAAC3Nz phone"#;
        file.append(watch, &[], true, || panic!("first pairing ended gateways"))
            .unwrap();
        let (change, published) = file
            .append(
                typing,
                &[r#"command="watch",restrict"#.to_owned()],
                false,
                || {
                    assert_eq!(
                        std::fs::read_to_string(file.path()).unwrap(),
                        format!("{typing}\n")
                    );
                    let other =
                        File::open(file.path().parent().unwrap().join(LOCK_FILE_NAME)).unwrap();
                    assert!(other.try_lock_exclusive().is_err());
                },
            )
            .unwrap();
        assert_eq!(change, AppliedChange::Written);
        assert_eq!(published, Some(()));
    }

    #[test]
    fn removal_publishes_after_the_key_is_out_and_before_unlocking() {
        let home = tempfile::tempdir().unwrap();
        let file = AuthorizedKeysFile::in_home(home.path());
        file.append(ENTRY, &[], false, || ()).unwrap();
        let (change, published) = file
            .remove(ENTRY, &[], false, Instant::now(), || {
                assert!(std::fs::read(file.path()).unwrap().is_empty());
                let other = File::open(file.path().parent().unwrap().join(LOCK_FILE_NAME)).unwrap();
                assert!(other.try_lock_exclusive().is_err());
                true
            })
            .unwrap();
        assert_eq!(change, Some(AppliedChange::Written));
        assert!(published);
    }

    #[test]
    fn a_file_edited_on_disk_keeps_its_mode_and_its_original_prefix() {
        let home = tempfile::tempdir().unwrap();
        let file = AuthorizedKeysFile::in_home(home.path());
        std::fs::create_dir_all(file.path().parent().unwrap()).unwrap();
        let existing = b"ssh-ed25519 AAAAoriginal desk".to_vec();
        std::fs::write(file.path(), &existing).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o640)).unwrap();
        }

        assert_eq!(
            file.append(ENTRY, &[], false, || ()).unwrap(),
            (AppliedChange::Written, None)
        );
        assert_eq!(
            file.append(ENTRY, &[], false, || ()).unwrap(),
            (AppliedChange::AlreadyPresent, None)
        );

        let after = std::fs::read(file.path()).unwrap();
        assert!(after.starts_with(&existing));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o7777;
            assert_eq!(mode, 0o640, "the pre-existing file mode must survive");
        }
    }
}
