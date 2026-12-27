//! A Host's folders and files, read over SFTP (version 3) on the SSH connection
//! its terminals share. Nothing here can change them: it has no packet that
//! does. What a server answers, names and paths too, is only data.

use super::command::{converse, Conversation, Runs};
use super::SshOptions;
use hmux_client::transport::FrameWriter as _;
use std::cell::RefCell;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the server may take to say anything.
const SILENCE_LIMIT: Duration = Duration::from_secs(20);
/// As large as OpenSSH's own packets get.
const LARGEST_PACKET: usize = 256 * 1024;
/// What every server answers at least in one packet.
const LARGEST_READ: usize = 32 * 1024;
/// What a folder's listing may hold.
const MOST_ENTRIES: usize = 100_000;
const LARGEST_LISTING: usize = 64 * 1024 * 1024;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

/// What a server says of a file or folder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Facts {
    pub(crate) size: Option<u64>,
    /// Seconds since 1970.
    pub(crate) mtime: Option<u64>,
    mode: Option<u32>,
}

impl Facts {
    fn is(&self, kind: u32) -> bool {
        self.mode.is_some_and(|mode| mode & 0o170_000 == kind)
    }

    pub(crate) fn is_dir(&self) -> bool {
        self.is(0o040_000)
    }

    /// Asked where a Host's conversations are read, which the Windows build
    /// does not do.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn is_file(&self) -> bool {
        self.is(0o100_000)
    }

    pub(crate) fn is_symlink(&self) -> bool {
        self.is(0o120_000)
    }
}

pub(crate) struct Files(RefCell<Talk>);

impl Files {
    pub(crate) fn of(opts: &SshOptions) -> std::result::Result<Self, String> {
        let conversation = converse(opts, Runs::Subsystem("sftp"), SILENCE_LIMIT)?;
        Self::over(conversation).map_err(|error| format!("Open SFTP: {error}"))
    }

    /// What `work` finds. It may pass over what it can't read, so where the
    /// connection was lost meanwhile, that is said instead of a part.
    pub(crate) fn find<T>(
        &self,
        work: impl FnOnce(&Self) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        let found = work(self)?;
        match &self.0.borrow().lost {
            Some(lost) => Err(format!("Read files over SFTP: {lost}")),
            None => Ok(found),
        }
    }

    pub(super) fn over(conversation: Conversation) -> Result<Self> {
        let mut talk = Talk {
            conversation,
            asked: 0,
            lost: None,
        };
        talk.send(&[&[INIT], &3_u32.to_be_bytes()])?;
        let mut hello = talk.receive()?;
        if hello.kind != VERSION || hello.number()? < 3 {
            return Err(malformed());
        }
        Ok(Self(RefCell::new(talk)))
    }

    /// Where `path` leads, as the server follows its links.
    pub(crate) fn realpath(&self, path: &Path) -> Result<PathBuf> {
        let mut answer = self.ask(REALPATH, &[&sent(path)], NAME)?;
        if answer.number()? != 1 {
            return Err(malformed());
        }
        let path = String::from_utf8(answer.string()?.to_vec());
        path.map(PathBuf::from).map_err(|_| malformed())
    }

    /// The facts of what `path` leads to.
    pub(crate) fn stat(&self, path: &Path) -> Result<Facts> {
        self.ask(STAT, &[&sent(path)], ATTRS)?.facts()
    }

    /// What is in a folder, by the names the server gives. A link's facts are
    /// its own.
    pub(crate) fn names(&self, folder: &Path) -> Result<Vec<(Vec<u8>, Facts)>> {
        self.opened(OPENDIR, &[&sent(folder)], |handle| {
            let mut entries = Vec::new();
            let (mut listed, mut length) = (0, 0);
            loop {
                let mut answer = match self.ask(READDIR, &[handle], NAME) {
                    Err(end) if end.kind() == ErrorKind::UnexpectedEof => return Ok(entries),
                    answer => answer?,
                };
                let count = answer.number()?;
                if count == 0 {
                    return Ok(entries);
                }
                listed += count as usize;
                length += answer.body.len();
                if listed > MOST_ENTRIES || length > LARGEST_LISTING {
                    return Err(Error::other("the folder contains too many entries"));
                }
                for _ in 0..count {
                    let name = answer.string()?.to_vec();
                    answer.string()?;
                    let facts = answer.facts()?;
                    if name != b"." && name != b".." {
                        entries.push((name, facts));
                    }
                }
            }
        })
    }

    /// [`Self::names`] as paths, without those that are not UTF-8. For a
    /// Host's conversations, which the Windows build does not read.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn readdir(&self, folder: &Path) -> Result<Vec<(PathBuf, Facts)>> {
        let named = |(name, facts)| Some((folder.join(String::from_utf8(name).ok()?), facts));
        Ok(self.names(folder)?.into_iter().filter_map(named).collect())
    }

    /// Up to `most` bytes of a file, from the byte at `start`. They are asked
    /// for all at once, so that a distant server answers in one round trip.
    /// For a Host's conversations, which the Windows build does not read.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn read(&self, path: &Path, start: u64, most: usize) -> Result<Vec<u8>> {
        const FOR_READING: [u8; 4] = 1_u32.to_be_bytes();
        const NO_FACTS: [u8; 4] = [0; 4];
        self.opened(OPEN, &[&sent(path), &FOR_READING, &NO_FACTS], |handle| {
            let mut bytes = Vec::with_capacity(most);
            while bytes.len() < most {
                let from = bytes.len();
                let wanted = (from..most).step_by(LARGEST_READ);
                let wanted = wanted.map(|at| (at, LARGEST_READ.min(most - at)));
                let wanted = wanted.collect::<Vec<_>>();
                let answers = self.ask_all(wanted.iter().map(|(at, length)| {
                    let at = (start + *at as u64).to_be_bytes();
                    let length = u32::try_from(*length).unwrap_or(0).to_be_bytes();
                    (READ, [handle, &at, &length].concat())
                }))?;
                for (answer, (_, length)) in answers.into_iter().zip(wanted) {
                    let mut answer = match answer.of_kind(DATA) {
                        Err(end) if end.kind() == ErrorKind::UnexpectedEof => return Ok(bytes),
                        answer => answer?,
                    };
                    let data = answer.string()?;
                    if data.len() > length {
                        return Err(malformed());
                    }
                    bytes.extend_from_slice(data);
                    // What comes after a short one is asked for again.
                    if data.len() < length {
                        break;
                    }
                }
                if bytes.len() == from {
                    break;
                }
            }
            Ok(bytes)
        })
    }

    /// `work` with the handle that opening something gave, closed after it.
    fn opened<T>(
        &self,
        kind: u8,
        fields: &[&[u8]],
        work: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<T> {
        let mut answer = self.ask(kind, fields, HANDLE)?;
        let handle = string(answer.string()?);
        let result = work(&handle);
        let _ = self.ask_all([(CLOSE, handle)]);
        result
    }

    fn ask(&self, kind: u8, fields: &[&[u8]], expected: u8) -> Result<Answer> {
        let mut answers = self.ask_all([(kind, fields.concat())])?;
        answers.pop().ok_or_else(malformed)?.of_kind(expected)
    }

    /// The answers to `requests`, in their order, whatever order they come in.
    fn ask_all(&self, requests: impl IntoIterator<Item = (u8, Vec<u8>)>) -> Result<Vec<Answer>> {
        let mut talk = self.0.borrow_mut();
        let first = talk.asked;
        for (kind, body) in requests {
            let id = talk.asked.to_be_bytes();
            talk.asked = talk.asked.wrapping_add(1);
            talk.send(&[&[kind], &id, &body])?;
        }
        let mut answers = Vec::new();
        answers.resize_with(talk.asked.wrapping_sub(first) as usize, || None);
        for _ in 0..answers.len() {
            let mut answer = talk.receive()?;
            let place = answer.number()?.wrapping_sub(first) as usize;
            match answers.get_mut(place) {
                Some(place @ None) => *place = Some(answer),
                _ => return Err(talk.end(malformed())),
            }
        }
        Ok(answers.into_iter().flatten().collect())
    }
}

struct Talk {
    conversation: Conversation,
    asked: u32,
    /// Why nothing more is asked. An answer that came too late would otherwise
    /// be taken for that to the next question.
    lost: Option<String>,
}

impl Talk {
    fn send(&mut self, packet: &[&[u8]]) -> Result<()> {
        if let Some(lost) = &self.lost {
            return Err(Error::other(lost.clone()));
        }
        let sent = self
            .conversation
            .writer
            .write_frame(&string(&packet.concat()));
        sent.map_err(|error| self.end(Error::other(error)))
    }

    fn receive(&mut self) -> Result<Answer> {
        Answer::read(&mut self.conversation.reader).map_err(|error| self.end(error))
    }

    fn end(&mut self, error: Error) -> Error {
        self.lost = Some(error.to_string());
        error
    }
}

/// One packet, read from its start.
struct Answer {
    kind: u8,
    body: Vec<u8>,
    read: usize,
}

impl Answer {
    fn read(reader: &mut impl Read) -> Result<Self> {
        // Never read as the end of a file or folder, which the server states.
        let cut = |error: Error| match error.kind() {
            ErrorKind::UnexpectedEof => Error::other("the server ended the SFTP connection"),
            _ => error,
        };
        let mut length = [0; 4];
        reader.read_exact(&mut length).map_err(cut)?;
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > LARGEST_PACKET {
            return Err(malformed());
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).map_err(cut)?;
        Ok(Self {
            kind: body[0],
            body,
            read: 1,
        })
    }

    /// This answer where it is one of `kind`, or the refusal it is instead.
    fn of_kind(mut self, kind: u8) -> Result<Self> {
        if self.kind == kind {
            return Ok(self);
        }
        if self.kind != STATUS {
            return Err(malformed());
        }
        Err(match self.number()? {
            1 => ErrorKind::UnexpectedEof.into(),
            2 => Error::new(ErrorKind::NotFound, "no such file or folder"),
            3 => Error::new(ErrorKind::PermissionDenied, "permission denied"),
            code => {
                let said = String::from_utf8_lossy(self.string().unwrap_or_default());
                Error::other(format!("the server refused ({code}): {said}"))
            }
        })
    }

    fn take(&mut self, length: usize) -> Result<&[u8]> {
        let end = self.read.checked_add(length).ok_or_else(malformed)?;
        let taken = self.body.get(self.read..end).ok_or_else(malformed)?;
        self.read = end;
        Ok(taken)
    }

    fn number(&mut self) -> Result<u32> {
        let bytes = self.take(4)?.try_into().map_err(|_| malformed())?;
        Ok(u32::from_be_bytes(bytes))
    }

    fn string(&mut self) -> Result<&[u8]> {
        let length = self.number()? as usize;
        self.take(length)
    }

    fn facts(&mut self) -> Result<Facts> {
        let mut facts = Facts::default();
        let given = self.number()?;
        if given & 1 != 0 {
            facts.size = Some(u64::from(self.number()?) << 32 | u64::from(self.number()?));
        }
        if given & 2 != 0 {
            self.take(8)?;
        }
        if given & 4 != 0 {
            facts.mode = Some(self.number()?);
        }
        if given & 8 != 0 {
            self.number()?;
            facts.mtime = Some(self.number()?.into());
        }
        if given & 0x8000_0000 != 0 {
            for _ in 0..self.number()? {
                self.string()?;
                self.string()?;
            }
        }
        Ok(facts)
    }
}

fn malformed() -> Error {
    Error::new(
        ErrorKind::InvalidData,
        "the server's answer is not valid SFTP",
    )
}

/// `bytes` as SSH writes a string: its length first.
pub(super) fn string(bytes: &[u8]) -> Vec<u8> {
    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    [&length.to_be_bytes(), bytes].concat()
}

/// A path as a server takes it, also from a desktop that joins with `\`.
fn sent(path: &Path) -> Vec<u8> {
    if cfg!(windows) {
        return string(path.to_string_lossy().replace('\\', "/").as_bytes());
    }
    string(path.as_os_str().as_encoded_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(kind: u8, body: &[&[u8]]) -> Answer {
        let packet = string(&[&[kind], body.concat().as_slice()].concat());
        Answer::read(&mut packet.as_slice()).unwrap()
    }

    #[test]
    fn a_packet_longer_than_the_limit_or_cut_short_is_refused() {
        let longest = u32::try_from(LARGEST_PACKET).unwrap();
        for packet in [
            [0; 4].to_vec(),
            [&(longest + 1).to_be_bytes()[..], &[DATA]].concat(),
            // What a login script prints is no packet either.
            b"Welcome back!".to_vec(),
        ] {
            let refused = Answer::read(&mut packet.as_slice()).err().unwrap();
            assert_eq!(refused.kind(), ErrorKind::InvalidData);
        }
        let cut = Answer::read(&mut &string(b"cut")[..5]).err().unwrap();
        assert_ne!(cut.kind(), ErrorKind::UnexpectedEof, "a file ends so");
    }

    #[test]
    fn lengths_beyond_the_packet_are_refused() {
        assert!(answer(DATA, &[&u32::MAX.to_be_bytes(), b"x"])
            .string()
            .is_err());
        let pairs = [0x8000_0000_u32.to_be_bytes(), u32::MAX.to_be_bytes()];
        assert!(answer(ATTRS, &[&pairs.concat()]).facts().is_err());
    }

    #[test]
    fn facts_are_read_past_those_not_asked_for() {
        let numbers = [0x8000_000f_u32, 1, 2, 501, 20, 0o040_755, 7, 9, 1];
        let numbers = numbers.map(u32::to_be_bytes).concat();
        let mut listed = answer(ATTRS, &[&numbers, &string(b"a"), &string(b"b"), b"rest"]);
        let facts = listed.facts().unwrap();
        assert_eq!((facts.size, facts.mtime), (Some((1 << 32) + 2), Some(9)));
        assert!(facts.is_dir() && !facts.is_file() && !facts.is_symlink());
        assert_eq!(listed.take(4).unwrap(), b"rest");
    }
}
