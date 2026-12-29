//! What a starter is asked to start. An older starter reads what a newer Dure
//! writes, for good: a new field goes behind the last one, where every starter
//! passes over it.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const VERSION: &[u8] = b"1";
/// The names of the launchd jobs that start sessions.
pub const LABEL_PREFIX: &str = "io.hebbian.ade.session.";

/// A program and what it would inherit from Dure if Dure started it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Order {
    /// The starter's own launchd job, which it takes out when it ends.
    pub label: String,
    pub folder: PathBuf,
    pub umask: u32,
    /// The soft limit of open files. launchd gives a job 256.
    pub open_files: u64,
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("order: {what}"))
}

impl Order {
    /// Every field with a NUL behind it, which none of them can hold.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut put = |field: &[u8]| {
            if field.contains(&0) {
                return Err(invalid("a NUL in a field"));
            }
            bytes.extend_from_slice(field);
            bytes.push(0);
            Ok(())
        };
        put(VERSION)?;
        put(self.label.as_bytes())?;
        put(self.folder.as_os_str().as_bytes())?;
        put(self.umask.to_string().as_bytes())?;
        put(self.open_files.to_string().as_bytes())?;
        put(self.program.as_os_str().as_bytes())?;
        put(self.arguments.len().to_string().as_bytes())?;
        for argument in &self.arguments {
            put(argument.as_bytes())?;
        }
        put(self.environment.len().to_string().as_bytes())?;
        for (name, value) in &self.environment {
            put(name.as_bytes())?;
            put(value.as_bytes())?;
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let whole = bytes.strip_suffix(&[0]).ok_or_else(|| invalid("cut off"))?;
        let mut fields = whole.split(|byte| *byte == 0);
        let mut next = || fields.next().ok_or_else(|| invalid("a field is missing"));
        if next()? != VERSION {
            return Err(invalid("another version"));
        }
        let label = text(next()?)?.to_string();
        if !is_session_label(&label) {
            return Err(invalid("not a session's job"));
        }
        let folder = absolute(next()?)?;
        let umask = number(next()?)?;
        let open_files = number(next()?)?;
        let program = absolute(next()?)?;
        let mut arguments = Vec::new();
        for _ in 0..number::<usize>(next()?)? {
            arguments.push(owned(next()?));
        }
        let mut environment = Vec::new();
        for _ in 0..number::<usize>(next()?)? {
            environment.push((owned(next()?), owned(next()?)));
        }
        Ok(Self {
            label,
            folder,
            umask,
            open_files,
            program,
            arguments,
            environment,
        })
    }
}

/// Whether `label` names a job that starts a session, and no other job of the
/// person's: the starter takes the job of that name out.
fn is_session_label(label: &str) -> bool {
    label.strip_prefix(LABEL_PREFIX).is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn owned(field: &[u8]) -> OsString {
    OsString::from_vec(field.to_vec())
}

fn absolute(field: &[u8]) -> io::Result<PathBuf> {
    let path = Path::new(OsStr::from_bytes(field));
    if !path.is_absolute() {
        return Err(invalid("a path that is not absolute"));
    }
    Ok(path.to_path_buf())
}

fn text(field: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(field).map_err(|_| invalid("not text"))
}

fn number<T: std::str::FromStr>(field: &[u8]) -> io::Result<T> {
    text(field)?.parse().map_err(|_| invalid("not a number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Order {
        Order {
            label: format!("{LABEL_PREFIX}3f-A9"),
            folder: "/tmp/a folder".into(),
            umask: 0o27,
            open_files: 4096,
            program: "/opt/dure/hmux-runtime".into(),
            arguments: vec!["internal-hmux-host".into(), "".into()],
            environment: vec![
                ("EMPTY".into(), "".into()),
                ("LINES".into(), "one\ntwo=2".into()),
                ("RAW".into(), OsString::from_vec(vec![0xff, b'='])),
            ],
        }
    }

    #[test]
    fn an_order_arrives_as_it_was_given() {
        assert_eq!(Order::decode(&order().encode().unwrap()).unwrap(), order());
    }

    #[test]
    fn fields_of_a_later_dure_are_passed_over() {
        let mut bytes = order().encode().unwrap();
        bytes.extend_from_slice(b"something new\0");
        assert_eq!(Order::decode(&bytes).unwrap(), order());
    }

    #[test]
    fn an_order_that_is_not_whole_is_refused() {
        let bytes = order().encode().unwrap();
        for length in 0..bytes.len() {
            assert!(Order::decode(&bytes[..length]).is_err(), "{length} bytes");
        }
        let mut other = bytes;
        other[0] = b'2';
        assert!(Order::decode(&other).is_err());
    }

    #[test]
    fn a_field_cannot_become_two() {
        let mut split = order();
        split.arguments[0] = "one\0two".into();
        assert!(split.encode().is_err());
    }

    #[test]
    fn only_a_sessions_job_and_whole_paths_are_taken() {
        for label in [
            "",
            "com.apple.Finder",
            "io.hebbian.ade.session.",
            "io.hebbian.ade.session.a/../b",
        ] {
            let mut other = order();
            other.label = label.into();
            assert!(Order::decode(&other.encode().unwrap()).is_err(), "{label}");
        }
        for (folder, program) in [("tmp", "/bin/sh"), ("/tmp", "sh")] {
            let mut other = order();
            (other.folder, other.program) = (folder.into(), program.into());
            assert!(Order::decode(&other.encode().unwrap()).is_err());
        }
    }
}
