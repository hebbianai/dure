//! What the Linux kernel itself says of a Unix socket, asked by the socket's
//! inode over socket diagnostics (`NETLINK_SOCK_DIAG`).
//!
//! An answer holds one socket: its state, and the name it was bound under as
//! counted bytes. Every length in an answer is checked against the bytes that
//! were received before it is used.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// `SOCK_DIAG_BY_FAMILY`: the kind of a question, and of an answer that
/// is a socket.
const BY_FAMILY: u16 = 20;
/// `UDIAG_SHOW_NAME`: the answer carries the socket's name.
const SHOW_NAME: u32 = 1;
/// `UNIX_DIAG_NAME`: the attribute that is the name.
const NAME: u16 = 0;
/// `TCP_LISTEN`: the state of a socket that accepts connections.
const LISTENS: u8 = 10;
/// The lengths of `struct nlmsghdr`, `struct unix_diag_req`, `struct unix_diag_msg`
/// and `struct nlattr`.
const HEADER: usize = 16;
const QUESTION: usize = 24;
const SOCKET: usize = 16;
const ATTRIBUTE: usize = 4;
/// The kernel sends no more than this at a time.
const DATAGRAM: usize = 32 * 1024;
/// What a process that may not ask is told.
const REFUSED: [i32; 2] = [libc::EACCES, libc::EPERM];

/// One Unix socket as the kernel answers for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct UnixSocket {
    /// It accepts connections.
    pub(super) listens: bool,
    /// The name it was bound under, or its listener was; empty when unbound.
    name: Vec<u8>,
}

impl UnixSocket {
    /// Whether that name is `path`. The kernel keeps a path with the zero
    /// byte that ends it, and a name that starts with one is not a path.
    pub(super) fn is_named(&self, path: &Path) -> bool {
        let name = self.name.strip_suffix(&[0]).unwrap_or(&self.name);
        name.first().is_some_and(|first| *first != 0) && name == path.as_os_str().as_bytes()
    }
}

/// What takes the questions and gives the answers: the kernel, and in tests
/// what a kernel would say.
pub(super) trait Kernel {
    fn ask(&mut self, question: &[u8]) -> io::Result<()>;
    /// One datagram of answers, whole.
    fn answer(&mut self) -> io::Result<&[u8]>;
}

/// The kernel's socket diagnostics for the network namespace this thread is
/// in.
pub(super) struct Netlink {
    socket: OwnedFd,
    received: Vec<u8>,
}

impl Netlink {
    /// None where the kernel has no socket diagnostics, or this process may
    /// not open them.
    fn open() -> io::Result<Option<Self>> {
        // SAFETY: socket takes three integers and returns a new descriptor
        // or -1.
        let socket = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_SOCK_DIAG,
            )
        };
        if socket < 0 {
            let error = io::Error::last_os_error();
            let absent = [libc::EAFNOSUPPORT, libc::EPROTONOSUPPORT];
            return if is_one_of(&error, &absent) || is_one_of(&error, &REFUSED) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: the kernel just returned this descriptor, and nothing else
        // owns it.
        let socket = unsafe { OwnedFd::from_raw_fd(socket) };
        // The kernel answers while the question is sent, so a wait this long
        // means that no answer comes.
        let patience = libc::timeval {
            tv_sec: 2,
            tv_usec: 0,
        };
        // SAFETY: the option's value is the timeval, of the length given.
        let set = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&raw const patience).cast(),
                size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if set != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(Self {
            socket,
            received: vec![0; DATAGRAM],
        }))
    }
}

impl Kernel for Netlink {
    fn ask(&mut self, question: &[u8]) -> io::Result<()> {
        loop {
            // SAFETY: the buffer is the question, of the length given. A
            // netlink socket that was not connected sends to the kernel.
            let sent = unsafe {
                libc::send(
                    self.socket.as_raw_fd(),
                    question.as_ptr().cast(),
                    question.len(),
                    0,
                )
            };
            if usize::try_from(sent).is_ok_and(|sent| sent == question.len()) {
                return Ok(());
            }
            if sent >= 0 {
                return Err(io::Error::other("the question was cut short"));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    fn answer(&mut self) -> io::Result<&[u8]> {
        let address = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
        loop {
            // SAFETY: sockaddr_nl is plain integers, for which zero is a
            // value.
            let mut sender: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
            let mut sender_length = address;
            // SAFETY: the kernel writes no more than the given lengths into
            // the buffer and the address.
            let length = unsafe {
                libc::recvfrom(
                    self.socket.as_raw_fd(),
                    self.received.as_mut_ptr().cast(),
                    self.received.len(),
                    libc::MSG_TRUNC,
                    (&raw mut sender).cast(),
                    &raw mut sender_length,
                )
            };
            let Ok(length) = usize::try_from(length) else {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            };
            // Only the kernel sends from address zero.
            if sender_length != address || sender.nl_pid != 0 {
                continue;
            }
            // The length is the datagram's own, also when the buffer held
            // less of it.
            return self
                .received
                .get(..length)
                .ok_or_else(|| malformed("is longer than the kernel sends"));
        }
    }
}

/// A conversation with the kernel about Unix sockets.
pub(super) struct SocketDiagnostics<K: Kernel = Netlink> {
    kernel: K,
    sequence: u32,
}

impl SocketDiagnostics {
    /// None where the kernel cannot be asked: it has no socket diagnostics,
    /// or none for Unix sockets, or this process may not use them.
    pub(super) fn open() -> io::Result<Option<Self>> {
        match Netlink::open()? {
            Some(kernel) => SocketDiagnostics::over(kernel),
            None => Ok(None),
        }
    }
}

impl<K: Kernel> SocketDiagnostics<K> {
    /// Asks for a listing of no socket at all, which a kernel without
    /// diagnostics for Unix sockets refuses. Only that, and a question this
    /// process may not ask, is None. Every other failure is an error, here
    /// and later: a kernel that answered here is never passed over.
    fn over(kernel: K) -> io::Result<Option<Self>> {
        let mut diagnostics = Self {
            kernel,
            sequence: 0,
        };
        let absent = [libc::ENOENT, libc::ECONNREFUSED];
        match diagnostics.listed(0, |_| Ok(())) {
            Ok(()) => Ok(Some(diagnostics)),
            Err(error) if is_one_of(&error, &absent) || is_one_of(&error, &REFUSED) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// What the kernel says of each of `inodes`, in their order: None for an
    /// inode that no Unix socket of this namespace has.
    pub(super) fn sockets(&mut self, inodes: &[u32]) -> io::Result<Vec<Option<UnixSocket>>> {
        let mut answers = HashMap::new();
        for &inode in inodes {
            if let Entry::Vacant(answer) = answers.entry(inode) {
                answer.insert(self.socket(inode)?);
            }
        }
        if !answers.is_empty() {
            // An inode number can be given out again while a socket still
            // has it, and the kernel answers for the first socket it finds.
            // Its listing shows whether a second socket has the number: then
            // nothing says which of them the process holds. The listing also
            // says that the kernel still has its diagnostics, so that "no
            // socket has it" meant that.
            let mut listed = HashSet::new();
            self.listed(u32::MAX, |inode| {
                if matches!(answers.get(&inode), Some(Some(_))) && !listed.insert(inode) {
                    return Err(io::Error::other(
                        "more than one socket has the inode of a socket the process holds",
                    ));
                }
                Ok(())
            })?;
        }
        Ok(inodes
            .iter()
            .map(|inode| answers.get(inode).cloned().flatten())
            .collect())
    }

    /// Sends one question and returns the number its answers carry.
    fn ask(&mut self, flags: libc::c_int, states: u32, inode: u32, show: u32) -> io::Result<u32> {
        self.sequence = self.sequence.wrapping_add(1);
        let mut question = [0_u8; HEADER + QUESTION];
        let mut put = |at: usize, bytes: &[u8]| {
            question[at..at + bytes.len()].copy_from_slice(bytes);
        };
        put(0, &((HEADER + QUESTION) as u32).to_ne_bytes());
        put(4, &BY_FAMILY.to_ne_bytes());
        put(6, &((libc::NLM_F_REQUEST | flags) as u16).to_ne_bytes());
        put(8, &self.sequence.to_ne_bytes());
        put(HEADER, &[libc::AF_UNIX as u8]);
        put(HEADER + 4, &states.to_ne_bytes());
        put(HEADER + 8, &inode.to_ne_bytes());
        put(HEADER + 12, &show.to_ne_bytes());
        // No cookie: the inode alone names the socket.
        put(HEADER + 16, &[u8::MAX; 8]);
        self.kernel.ask(&question)?;
        Ok(self.sequence)
    }

    /// What the kernel says of the socket that has `inode`, None when no Unix
    /// socket of this namespace has it.
    fn socket(&mut self, inode: u32) -> io::Result<Option<UnixSocket>> {
        let sequence = self.ask(0, 0, inode, SHOW_NAME)?;
        let (answer, _) = message(self.kernel.answer()?, sequence)?;
        match i32::from(answer.kind) {
            libc::NLMSG_ERROR => match refusal(answer.body)? {
                error if error.raw_os_error() == Some(libc::ENOENT) => Ok(None),
                error => Err(error),
            },
            _ if answer.kind == BY_FAMILY => match answered_socket(answer.body)? {
                (answered, socket) if answered == inode => Ok(Some(socket)),
                _ => Err(malformed("is about another socket")),
            },
            _ => Err(malformed("is of an unknown kind")),
        }
    }

    /// Has the kernel list every Unix socket of the namespace that is in one
    /// of `states`, and gives `socket` the inode of each.
    fn listed(
        &mut self,
        states: u32,
        mut socket: impl FnMut(u32) -> io::Result<()>,
    ) -> io::Result<()> {
        let sequence = self.ask(libc::NLM_F_DUMP, states, 0, 0)?;
        loop {
            let mut datagram = self.kernel.answer()?;
            while !datagram.is_empty() {
                let (answer, rest) = message(datagram, sequence)?;
                datagram = rest;
                if i32::from(answer.flags) & libc::NLM_F_DUMP_INTR != 0 {
                    return Err(malformed("lists sockets that changed meanwhile"));
                }
                match i32::from(answer.kind) {
                    libc::NLMSG_DONE => return Ok(()),
                    libc::NLMSG_ERROR => return Err(refusal(answer.body)?),
                    _ if answer.kind == BY_FAMILY => socket(answered_socket(answer.body)?.0)?,
                    _ => return Err(malformed("is of an unknown kind")),
                }
            }
        }
    }
}

fn is_one_of(error: &io::Error, codes: &[i32]) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| codes.contains(&code))
}

fn malformed(how: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the kernel's answer about a socket {how}"),
    )
}

/// The `N` bytes at `at`, when the bytes received hold them.
fn bytes_at<const N: usize>(bytes: &[u8], at: usize) -> io::Result<[u8; N]> {
    bytes
        .get(at..)
        .and_then(|rest| rest.first_chunk::<N>())
        .copied()
        .ok_or_else(|| malformed("is cut short"))
}

/// Where what follows `length` bytes starts: at a multiple of four.
fn after(bytes: &[u8], length: usize) -> &[u8] {
    bytes.get(length.next_multiple_of(4)..).unwrap_or_default()
}

/// One message of a datagram.
struct Message<'a> {
    kind: u16,
    flags: u16,
    body: &'a [u8],
}

/// The first message of what is left of a datagram, which must answer the
/// question numbered `sequence`, and what is left after it.
fn message(datagram: &[u8], sequence: u32) -> io::Result<(Message<'_>, &[u8])> {
    let length = u32::from_ne_bytes(bytes_at(datagram, 0)?) as usize;
    let message = Message {
        kind: u16::from_ne_bytes(bytes_at(datagram, 4)?),
        flags: u16::from_ne_bytes(bytes_at(datagram, 6)?),
        body: datagram
            .get(HEADER..length)
            .ok_or_else(|| malformed("holds a message longer than itself"))?,
    };
    if u32::from_ne_bytes(bytes_at(datagram, 8)?) != sequence {
        return Err(malformed("is to another question"));
    }
    Ok((message, after(datagram, length)))
}

/// The error that a message of the kind `NLMSG_ERROR` carries.
fn refusal(body: &[u8]) -> io::Result<io::Error> {
    let code = i32::from_ne_bytes(bytes_at(body, 0)?);
    Ok(io::Error::from_raw_os_error(code.wrapping_neg()))
}

/// The socket a message answers for: its inode, and what the kernel says of
/// it.
fn answered_socket(body: &[u8]) -> io::Result<(u32, UnixSocket)> {
    let [family, _kind, state, _] = bytes_at(body, 0)?;
    if i32::from(family) != libc::AF_UNIX {
        return Err(malformed("is not about a Unix socket"));
    }
    let inode = u32::from_ne_bytes(bytes_at(body, 4)?);
    let mut attributes = body
        .get(SOCKET..)
        .ok_or_else(|| malformed("is cut short"))?;
    let mut name = None;
    while !attributes.is_empty() {
        let length = usize::from(u16::from_ne_bytes(bytes_at(attributes, 0)?));
        let kind = u16::from_ne_bytes(bytes_at(attributes, 2)?);
        let value = attributes
            .get(ATTRIBUTE..length)
            .ok_or_else(|| malformed("holds an attribute longer than itself"))?;
        if kind == NAME && name.replace(value).is_some() {
            return Err(malformed("names the socket twice"));
        }
        attributes = after(attributes, length);
    }
    let socket = UnixSocket {
        listens: state == LISTENS,
        name: name.unwrap_or_default().to_vec(),
    };
    Ok((inode, socket))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const LISTING: u16 = (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16;
    const ERROR: u16 = libc::NLMSG_ERROR as u16;

    /// What a kernel would answer, datagram by datagram, and what it was
    /// asked.
    #[derive(Default)]
    struct Scripted {
        answers: VecDeque<Vec<u8>>,
        answer: Vec<u8>,
        questions: Vec<Vec<u8>>,
    }

    impl Kernel for Scripted {
        fn ask(&mut self, question: &[u8]) -> io::Result<()> {
            self.questions.push(question.to_vec());
            Ok(())
        }

        fn answer(&mut self) -> io::Result<&[u8]> {
            self.answer = self.answers.pop_front().expect("one more answer");
            Ok(&self.answer)
        }
    }

    fn padded(mut bytes: Vec<u8>) -> Vec<u8> {
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
    }

    fn message_of(kind: u16, sequence: u32, body: &[u8]) -> Vec<u8> {
        let mut bytes = ((HEADER + body.len()) as u32).to_ne_bytes().to_vec();
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(0_u16.to_ne_bytes());
        bytes.extend(sequence.to_ne_bytes());
        bytes.extend(0_u32.to_ne_bytes());
        bytes.extend(body);
        padded(bytes)
    }

    fn attribute(kind: u16, value: &[u8]) -> Vec<u8> {
        let mut bytes = ((ATTRIBUTE + value.len()) as u16).to_ne_bytes().to_vec();
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(value);
        padded(bytes)
    }

    /// A socket as the kernel answers: with how it was shut down, which it
    /// always adds, after the name.
    fn socket_of(sequence: u32, inode: u32, state: u8, name: Option<&[u8]>) -> Vec<u8> {
        let mut body = vec![libc::AF_UNIX as u8, libc::SOCK_STREAM as u8, state, 0];
        body.extend(inode.to_ne_bytes());
        body.extend([0; 8]);
        body.extend(name.map(|name| attribute(NAME, name)).unwrap_or_default());
        body.extend(attribute(6, &[0]));
        message_of(BY_FAMILY, sequence, &body)
    }

    fn refused(sequence: u32, code: i32) -> Vec<u8> {
        let mut body = (-code).to_ne_bytes().to_vec();
        body.extend([0; HEADER]);
        message_of(ERROR, sequence, &body)
    }

    fn done(sequence: u32) -> Vec<u8> {
        message_of(libc::NLMSG_DONE as u16, sequence, &[0; 4])
    }

    fn told(
        answers: impl IntoIterator<Item = Vec<u8>>,
    ) -> io::Result<Option<SocketDiagnostics<Scripted>>> {
        SocketDiagnostics::over(Scripted {
            answers: answers.into_iter().collect(),
            ..Scripted::default()
        })
    }

    /// One that answered the first listing, and is then told `answers`.
    fn asked(answers: impl IntoIterator<Item = Vec<u8>>) -> SocketDiagnostics<Scripted> {
        told([done(1)].into_iter().chain(answers)).unwrap().unwrap()
    }

    #[test]
    fn only_a_kernel_that_says_it_cannot_be_asked_is_none() {
        assert!(told([done(1)]).unwrap().is_some());
        for code in [libc::ENOENT, libc::ECONNREFUSED, libc::EACCES, libc::EPERM] {
            assert!(told([refused(1, code)]).unwrap().is_none(), "{code}");
        }
        for code in [libc::ENOMEM, libc::EINVAL, libc::EBUSY] {
            let error = told([refused(1, code)]).err().unwrap();
            assert_eq!(error.raw_os_error(), Some(code));
        }
        for answer in [vec![0; 7], done(2), message_of(BY_FAMILY, 1, &[])] {
            let error = told([answer]).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_kernel_that_answered_is_never_passed_over() {
        // No socket has the inode, and then the kernel says that it has no
        // diagnostics for Unix sockets after all.
        let mut diagnostics = asked([refused(2, libc::ENOENT), refused(3, libc::ENOENT)]);
        let error = diagnostics.sockets(&[7]).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENOENT));
        // Any other refusal of a question about one socket.
        let mut diagnostics = asked([refused(2, libc::EPERM)]);
        let error = diagnostics.sockets(&[7]).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EPERM));
    }

    #[test]
    fn a_socket_is_asked_about_by_its_inode_and_answered_with_its_counted_name() {
        let name = b"/run/a\n0: 2 0 10000 1 1 9 /run/b\0";
        let mut listing = socket_of(4, 9, 1, None);
        listing.extend(socket_of(4, 7, LISTENS, None));
        let mut diagnostics = asked([
            socket_of(2, 7, LISTENS, Some(name)),
            refused(3, libc::ENOENT),
            listing,
            done(4),
        ]);

        // One socket, twice among the open files, is asked about once.
        let sockets = diagnostics.sockets(&[7, 8, 7]).unwrap();
        let listener = UnixSocket {
            listens: true,
            name: name.to_vec(),
        };
        assert_eq!(
            sockets,
            [Some(listener.clone()), None, Some(listener.clone())]
        );
        assert!(listener.is_named(Path::new("/run/a\n0: 2 0 10000 1 1 9 /run/b")));
        assert!(!listener.is_named(Path::new("/run/a")));
        assert!(!listener.is_named(Path::new("/run/b")));

        let question = |flags: u16, sequence: u32, states: u32, inode: u32, show: u32| {
            let mut bytes = 40_u32.to_ne_bytes().to_vec();
            bytes.extend(BY_FAMILY.to_ne_bytes());
            bytes.extend(flags.to_ne_bytes());
            bytes.extend(sequence.to_ne_bytes());
            bytes.extend(0_u32.to_ne_bytes());
            bytes.extend([libc::AF_UNIX as u8, 0, 0, 0]);
            for number in [states, inode, show, u32::MAX, u32::MAX] {
                bytes.extend(number.to_ne_bytes());
            }
            bytes
        };
        let request = libc::NLM_F_REQUEST as u16;
        assert_eq!(
            diagnostics.kernel.questions,
            [
                question(LISTING, 1, 0, 0, 0),
                question(request, 2, 0, 7, SHOW_NAME),
                question(request, 3, 0, 8, SHOW_NAME),
                question(LISTING, 4, u32::MAX, 0, 0),
            ]
        );
    }

    #[test]
    fn a_name_is_a_path_only_as_the_bytes_it_was_bound_with() {
        let named = |name: &[u8]| UnixSocket {
            listens: false,
            name: name.to_vec(),
        };
        let path = Path::new("/run/socket");
        assert!(named(b"/run/socket\0").is_named(path));
        assert!(named(b"/run/socket").is_named(path));
        for other in [
            &b""[..],
            b"\0",
            b"\0/run/socket",
            b"/run/socket\0\0",
            b"/run/socke",
        ] {
            assert!(!named(other).is_named(path), "{other:?}");
        }
        // A socket without a name is not named by the empty path.
        assert!(!named(b"").is_named(Path::new("")));
        assert!(!named(b"\0").is_named(Path::new("")));
    }

    #[test]
    fn a_second_socket_with_the_inode_of_one_the_process_holds_is_an_error() {
        let mut listing = socket_of(3, 7, LISTENS, None);
        listing.extend(socket_of(3, 7, 1, None));
        let mut diagnostics = asked([socket_of(2, 7, LISTENS, None), listing, done(3)]);
        assert!(diagnostics.sockets(&[7]).is_err());
        // Other sockets may share an inode: none of them is the process's.
        let mut listing = socket_of(3, 9, 1, None);
        listing.extend(socket_of(3, 9, 1, None));
        listing.extend(socket_of(3, 7, LISTENS, None));
        listing.extend(done(3));
        let mut diagnostics = asked([socket_of(2, 7, LISTENS, None), listing]);
        assert!(diagnostics.sockets(&[7]).unwrap()[0].is_some());
    }

    #[test]
    fn an_answer_about_another_socket_or_question_is_refused() {
        for answer in [
            socket_of(2, 8, LISTENS, None),
            socket_of(3, 7, LISTENS, None),
            done(2),
            message_of(
                BY_FAMILY,
                2,
                &[
                    libc::AF_INET as u8,
                    1,
                    1,
                    0,
                    7,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ],
            ),
        ] {
            let error = asked([answer]).sockets(&[7]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_length_that_the_bytes_received_do_not_hold_is_refused() {
        let whole = socket_of(2, 7, LISTENS, Some(b"/run/socket\0"));
        let with_length = |at: usize, length: u16| {
            let mut bytes = whole.clone();
            bytes[at..at + 2].copy_from_slice(&length.to_ne_bytes());
            bytes
        };
        let name_twice = {
            let mut body = whole[HEADER..].to_vec();
            body.extend(attribute(NAME, b"/run/other\0"));
            message_of(BY_FAMILY, 2, &body)
        };
        let message_length = whole.len() as u16;
        let malformed = [
            // The datagram ends inside the header, the socket or the name.
            whole[..10].to_vec(),
            whole[..HEADER + 8].to_vec(),
            whole[..HEADER + SOCKET + 6].to_vec(),
            // A message that says it is longer than the datagram, or shorter
            // than its own header.
            with_length(0, message_length + 4),
            with_length(0, 12),
            // The same of the name.
            with_length(HEADER + SOCKET, 200),
            with_length(HEADER + SOCKET, 3),
            // A message that ends inside the socket, and an error without
            // its code.
            message_of(BY_FAMILY, 2, &whole[HEADER..HEADER + 12]),
            message_of(ERROR, 2, &[0; 2]),
            // An attribute that ends inside its own header.
            message_of(BY_FAMILY, 2, &[&whole[HEADER..], &[9, 0][..]].concat()),
            name_twice,
        ];
        for answer in malformed {
            let error = asked([answer.clone()]).sockets(&[7]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{answer:?}");
        }
        assert!(
            asked([whole, socket_of(3, 7, LISTENS, None), done(3)])
                .sockets(&[7])
                .is_ok()
        );
    }
}
