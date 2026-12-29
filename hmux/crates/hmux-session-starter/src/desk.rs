//! Where Dure gives a starter its order: a Mach service with a name that only
//! the two know. The system stamps each Mach message with the process that sent
//! it, so each side knows who is speaking, for that message. A socket only
//! names who touched it last. The order and the files that go with it are one
//! message, so nobody can put another file beside Dure's order.

use std::ffi::CString;
use std::io;
use std::mem::{offset_of, size_of};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::time::Instant;

use dure_code_signature::AuditToken;
use mach2::bootstrap::{bootstrap_check_in, bootstrap_look_up, bootstrap_port};
use mach2::kern_return::KERN_SUCCESS;
use mach2::mach_port::{mach_port_allocate, mach_port_mod_refs};
use mach2::message::*;
use mach2::port::{
    MACH_PORT_NULL, MACH_PORT_RIGHT_RECEIVE, MACH_PORT_RIGHT_SEND, mach_port_right_t, mach_port_t,
};
use mach2::traps::mach_task_self;
use mach2::vm::mach_vm_deallocate;

use crate::order::Order;

const ASK: mach_msg_id_t = 0x4475_7301;
const ORDER: mach_msg_id_t = 0x4475_7302;
const REPORT: mach_msg_id_t = 0x4475_7303;
const SEND_TIMEOUT_MS: u32 = 1_000;
const HEADER: usize = size_of::<mach_msg_header_t>();
/// The kernel takes no larger environment for a program either.
const MAX_ORDER_BYTES: usize = 2 * 1024 * 1024;

unsafe extern "C" {
    fn fileport_makeport(file: i32, port: *mut mach_port_t) -> i32;
    fn fileport_makefd(port: mach_port_t) -> i32;
}

/// What a starter says about what it started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Report {
    Started(u32),
    /// The error's number, `EPROTO` when this starter does not know the order's
    /// version. Nothing runs.
    NotStarted(i32),
    Ended(ExitStatus),
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ReportBody {
    kind: u32,
    value: i32,
}

/// Input, output and errors as ports, then the order's bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct OrderBody {
    count: mach_msg_body_t,
    files: [mach_msg_port_descriptor_t; 3],
    order: mach_msg_ool_descriptor_t,
}

// As the C headers pack them.
const _: () = {
    assert!(offset_of!(Message<OrderBody>, body) == 24);
    assert!(offset_of!(OrderBody, files) == 4);
    assert!(offset_of!(OrderBody, order) == 40);
    assert!(size_of::<OrderBody>() == 56);
};

/// One message, with room behind it for what the system adds.
#[repr(C)]
struct Message<Body> {
    header: mach_msg_header_t,
    body: Body,
    trailer: [u32; 32],
}

/// A right this process holds, given back when it is dropped.
struct Port {
    name: mach_port_t,
    right: mach_port_right_t,
}

impl Drop for Port {
    fn drop(&mut self) {
        // SAFETY: this process holds the right, and nothing else gives it back.
        unsafe { mach_port_mod_refs(mach_task_self(), self.name, self.right, -1) };
    }
}

fn checked(what: &str, code: i32) -> io::Result<()> {
    if code == KERN_SUCCESS {
        return Ok(());
    }
    Err(io::Error::other(format!("{what}: {code:#x}")))
}

impl<Body: Copy> Message<Body> {
    const SIZE: usize = HEADER + size_of::<Body>();

    fn new(
        id: mach_msg_id_t,
        bits: u32,
        to: mach_port_t,
        answers: mach_port_t,
        body: Body,
    ) -> Self {
        Self {
            header: mach_msg_header_t {
                msgh_bits: bits,
                msgh_size: Self::SIZE as u32,
                msgh_remote_port: to,
                msgh_local_port: answers,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: id,
            },
            body,
            trailer: [0; 32],
        }
    }

    fn send(mut self) -> io::Result<()> {
        // SAFETY: the message is SIZE bytes long or longer, and it and what it
        // points to live through the call.
        let code = unsafe {
            mach_msg(
                &mut self.header,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                Self::SIZE as u32,
                0,
                MACH_PORT_NULL,
                SEND_TIMEOUT_MS,
                MACH_PORT_NULL,
            )
        };
        if code != MACH_MSG_SUCCESS {
            self.destroy();
        }
        checked("send", code)
    }

    /// The next message at `port`, whatever it is, and the process that sent
    /// it.
    fn receive(port: &Port, empty: Body, until: Instant) -> io::Result<(Self, AuditToken)> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut message = Self::new(0, 0, MACH_PORT_NULL, MACH_PORT_NULL, empty);
            // SAFETY: the whole of `message` is writable, and its size is given.
            let code = unsafe {
                mach_msg(
                    &mut message.header,
                    MACH_RCV_MSG | MACH_RCV_TIMEOUT | ((MACH_RCV_TRAILER_AUDIT << 24) as i32),
                    0,
                    size_of::<Self>() as u32,
                    port.name,
                    left.as_millis().clamp(1, u32::MAX.into()) as u32,
                    MACH_PORT_NULL,
                )
            };
            match code {
                MACH_MSG_SUCCESS => {}
                // One that is too large is somebody else's, and the system threw
                // it away.
                MACH_RCV_TOO_LARGE | MACH_RCV_TIMED_OUT | MACH_RCV_INTERRUPTED => continue,
                code => return Err(io::Error::other(format!("receive: {code:#x}"))),
            }
            if let Some(token) = message.sender() {
                return Ok((message, token));
            }
            message.destroy();
        }
    }

    fn is(&self, id: mach_msg_id_t) -> bool {
        self.header.msgh_id == id && self.header.msgh_size as usize == Self::SIZE
    }

    /// The audit token in what the system put behind the message.
    fn sender(&self) -> Option<AuditToken> {
        let end = (self.header.msgh_size as usize).next_multiple_of(4);
        if end + size_of::<mach_msg_audit_trailer_t>() > size_of::<Self>() {
            return None;
        }
        // SAFETY: the trailer lies inside this message, as just checked.
        let trailer = unsafe {
            std::ptr::from_ref(self)
                .cast::<u8>()
                .add(end)
                .cast::<mach_msg_audit_trailer_t>()
                .read_unaligned()
        };
        (trailer.msgh_trailer_size as usize >= size_of::<mach_msg_audit_trailer_t>())
            .then_some(trailer.msgh_audit.val)
    }

    fn destroy(mut self) {
        // SAFETY: a message that was received owns the rights and the memory in
        // it. One that was not sent only borrows them, and says so, unless the
        // system had already taken copies: then it owns those.
        unsafe { mach_msg_destroy(&mut self.header) };
    }
}

/// Dure's side: the service one starter asks at, gone when it is dropped.
pub struct Desk {
    port: Port,
    name: String,
}

impl Desk {
    pub fn open() -> io::Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let name = format!(
            "io.hebbian.ade.session-starter.{:032x}",
            u128::from_ne_bytes(random)
        );
        let service = CString::new(name.as_str())?;
        let mut port = MACH_PORT_NULL;
        // SAFETY: the name is a C string, and `port` is writable.
        checked("check in", unsafe {
            bootstrap_check_in(bootstrap_port, service.as_ptr(), &mut port)
        })?;
        Ok(Self {
            port: Port {
                name: port,
                right: MACH_PORT_RIGHT_RECEIVE,
            },
            name,
        })
    }

    /// The starter's only argument.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Gives the order, with the input, output and errors of what it starts, to
    /// the first who asks and whom `trusts` accepts, and says who that was.
    pub fn give(
        &self,
        order: &Order,
        files: [BorrowedFd<'_>; 3],
        trusts: impl Fn(&AuditToken) -> bool,
        until: Instant,
    ) -> io::Result<AuditToken> {
        self.give_bytes(&order.encode()?, files, trusts, until)
    }

    pub(crate) fn give_bytes(
        &self,
        bytes: &[u8],
        files: [BorrowedFd<'_>; 3],
        trusts: impl Fn(&AuditToken) -> bool,
        until: Instant,
    ) -> io::Result<AuditToken> {
        if bytes.len() > MAX_ORDER_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let [input, output, errors] = files.map(port_of);
        let ports = [input?, output?, errors?];
        let (asked, starter) = self.next(ASK, (), trusts, until)?;
        if asked.header.msgh_bits & MACH_MSGH_BITS_REMOTE_MASK != MACH_MSG_TYPE_MOVE_SEND_ONCE {
            asked.destroy();
            return Err(io::ErrorKind::InvalidData.into());
        }
        let body = OrderBody {
            count: mach_msg_body_t {
                msgh_descriptor_count: 4,
            },
            files: ports
                .each_ref()
                .map(|port| mach_msg_port_descriptor_t::new(port.name, MACH_MSG_TYPE_COPY_SEND)),
            order: mach_msg_ool_descriptor_t::new(
                bytes.as_ptr().cast_mut().cast(),
                false,
                MACH_MSG_VIRTUAL_COPY,
                bytes.len() as u32,
            ),
        };
        let bits = MACH_MSGH_BITS_COMPLEX | MACH_MSGH_BITS(MACH_MSG_TYPE_MOVE_SEND_ONCE, 0);
        let answer = asked.header.msgh_remote_port;
        Message::new(ORDER, bits, answer, MACH_PORT_NULL, body).send()?;
        Ok(starter)
    }

    /// The next message of kind `id` from somebody `trusts` accepts. Anybody can
    /// send others here, and they are thrown away.
    fn next<Body: Copy>(
        &self,
        id: mach_msg_id_t,
        empty: Body,
        trusts: impl Fn(&AuditToken) -> bool,
        until: Instant,
    ) -> io::Result<(Message<Body>, AuditToken)> {
        loop {
            let (message, from) = Message::receive(&self.port, empty, until)?;
            if message.is(id) && trusts(&from) {
                return Ok((message, from));
            }
            message.destroy();
        }
    }

    /// What `starter`, and nobody else, says next.
    pub fn hear(&self, starter: &AuditToken, until: Instant) -> io::Result<Report> {
        let is_the_starter = |token: &AuditToken| token == starter;
        let empty = ReportBody::default();
        let (said, _) = self.next(REPORT, empty, is_the_starter, until)?;
        let ReportBody { kind, value } = said.body;
        match kind {
            1 => Ok(Report::Started(value as u32)),
            2 => Ok(Report::NotStarted(value)),
            3 => Ok(Report::Ended(ExitStatus::from_raw(value))),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn port_of(file: BorrowedFd<'_>) -> io::Result<Port> {
    let mut name = MACH_PORT_NULL;
    // SAFETY: the file is open, and `name` is writable.
    if unsafe { fileport_makeport(file.as_raw_fd(), &mut name) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(Port {
        name,
        right: MACH_PORT_RIGHT_SEND,
    })
}

/// The starter's side of the service, to report at.
pub(crate) struct Teller(Port);

impl Teller {
    pub(crate) fn tell(&self, report: Report) -> io::Result<()> {
        let (kind, value) = match report {
            Report::Started(process) => (1, process as i32),
            Report::NotStarted(code) => (2, code),
            Report::Ended(status) => (3, status.into_raw()),
        };
        let bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0);
        let body = ReportBody { kind, value };
        Message::new(REPORT, bits, self.0.name, MACH_PORT_NULL, body).send()
    }
}

pub(crate) struct Given {
    pub(crate) order: Vec<u8>,
    pub(crate) files: [OwnedFd; 3],
    pub(crate) desk: Teller,
}

/// Asks the service `name` for its order. `None` when what answers is not whom
/// `trusts` accepts.
pub(crate) fn ask(
    name: &str,
    trusts: impl Fn(&AuditToken) -> bool,
    until: Instant,
) -> io::Result<Option<Given>> {
    let service = CString::new(name)?;
    let mut to = MACH_PORT_NULL;
    // SAFETY: the name is a C string, and `to` is writable.
    checked("look up", unsafe {
        bootstrap_look_up(bootstrap_port, service.as_ptr(), &mut to)
    })?;
    let to = Port {
        name: to,
        right: MACH_PORT_RIGHT_SEND,
    };
    let mut answers = MACH_PORT_NULL;
    // SAFETY: `answers` is writable.
    checked("allocate", unsafe {
        mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &mut answers)
    })?;
    let answers = Port {
        name: answers,
        right: MACH_PORT_RIGHT_RECEIVE,
    };
    let bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND_ONCE);
    Message::new(ASK, bits, to.name, answers.name, ()).send()?;
    let empty = OrderBody {
        count: mach_msg_body_t::default(),
        files: [mach_msg_port_descriptor_t::default(); 3],
        order: mach_msg_ool_descriptor_t::new(std::ptr::null_mut(), false, 0, 0),
    };
    // Only one message comes: the answer, or the system's word that the right to
    // answer was given up.
    let (answer, from) = Message::receive(&answers, empty, until)?;
    if !(answer.is(ORDER) && trusts(&from)) {
        answer.destroy();
        return Ok(None);
    }
    let OrderBody {
        count,
        files,
        order,
    } = answer.body;
    let whole = answer.header.msgh_bits & MACH_MSGH_BITS_COMPLEX != 0
        && count.msgh_descriptor_count == 4
        && files.iter().all(|file| {
            u32::from(file.type_) == MACH_MSG_PORT_DESCRIPTOR
                && u32::from(file.disposition) == MACH_MSG_TYPE_PORT_SEND
        })
        && u32::from(order.type_) == MACH_MSG_OOL_DESCRIPTOR
        && order.size as usize <= MAX_ORDER_BYTES
        && !order.address.is_null();
    if !whole {
        answer.destroy();
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: the system mapped these bytes here for this message, and they are
    // given back once.
    let bytes = unsafe {
        let bytes = std::slice::from_raw_parts(order.address.cast::<u8>(), order.size as usize);
        let bytes = bytes.to_vec();
        mach_vm_deallocate(mach_task_self(), order.address as u64, order.size.into());
        bytes
    };
    let [input, output, errors] = files.map(|file| {
        file_of(Port {
            name: file.name,
            right: MACH_PORT_RIGHT_SEND,
        })
    });
    Ok(Some(Given {
        order: bytes,
        files: [input?, output?, errors?],
        desk: Teller(to),
    }))
}

/// The file behind a port, which no program this process starts inherits.
fn file_of(port: Port) -> io::Result<OwnedFd> {
    // SAFETY: the port is a right this process holds.
    let file = unsafe { fileport_makefd(port.name) };
    if file == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call opened this descriptor, and nothing else owns it.
    let file = unsafe { OwnedFd::from_raw_fd(file) };
    // SAFETY: the descriptor is open.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{Read, Write};
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    use super::*;
    use crate::order::LABEL_PREFIX;

    pub(crate) fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn shortly() -> Instant {
        Instant::now() + Duration::from_millis(300)
    }

    pub(crate) fn order() -> Order {
        Order {
            label: format!("{LABEL_PREFIX}test"),
            folder: "/".into(),
            umask: 0o22,
            open_files: 256,
            program: "/usr/bin/true".into(),
            arguments: vec![],
            environment: vec![("LONG".into(), "x".repeat(300_000).into())],
        }
    }

    pub(crate) fn this_process(token: &AuditToken) -> bool {
        // The pid is the sixth word of an audit token.
        token[5] == std::process::id()
    }

    pub(crate) fn token_of_this_process() -> AuditToken {
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        let asking = std::thread::spawn(move || ask(&name, this_process, soon()));
        let null = std::fs::File::open("/dev/null").unwrap();
        let token = desk
            .give(&order(), [null.as_fd(); 3], this_process, soon())
            .unwrap();
        asking.join().unwrap().unwrap().unwrap();
        token
    }

    #[test]
    fn an_order_and_its_files_arrive_together() {
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        let asking = std::thread::spawn(move || ask(&name, this_process, soon()));
        let (from_dure, mut into_input) = UnixStream::pair().unwrap();
        let (mut from_output, output) = UnixStream::pair().unwrap();
        let null = std::fs::File::open("/dev/null").unwrap();
        let files = [from_dure.as_fd(), output.as_fd(), null.as_fd()];
        let starter = desk.give(&order(), files, this_process, soon()).unwrap();
        let given = asking.join().unwrap().unwrap().unwrap();
        assert_eq!(Order::decode(&given.order).unwrap(), order());

        let [input, output_there, _] = given.files;
        into_input.write_all(b"in").unwrap();
        let mut two = [0; 2];
        std::fs::File::from(input).read_exact(&mut two).unwrap();
        assert_eq!(&two, b"in");
        std::fs::File::from(output_there).write_all(b"out").unwrap();
        drop(output);
        let mut said = String::new();
        from_output.read_to_string(&mut said).unwrap();
        assert_eq!(said, "out");

        for report in [
            Report::Started(42),
            Report::NotStarted(libc::ENOENT),
            Report::Ended(ExitStatus::from_raw(73 << 8)),
        ] {
            given.desk.tell(report).unwrap();
            assert_eq!(desk.hear(&starter, soon()).unwrap(), report);
        }
    }

    #[test]
    fn who_is_not_the_starter_gets_no_order() {
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        let asking = std::thread::spawn(move || ask(&name, this_process, soon()));
        let null = std::fs::File::open("/dev/null").unwrap();
        let given = desk.give(&order(), [null.as_fd(); 3], |_| false, shortly());
        assert_eq!(given.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(asking.join().unwrap().unwrap().is_none());
    }

    #[test]
    fn an_order_from_another_program_is_not_taken() {
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        let asking = std::thread::spawn(move || ask(&name, |_| false, soon()));
        let null = std::fs::File::open("/dev/null").unwrap();
        desk.give(&order(), [null.as_fd(); 3], this_process, soon())
            .unwrap();
        assert!(asking.join().unwrap().unwrap().is_none());
    }

    #[test]
    fn nobody_else_can_report_for_the_starter() {
        let desk = Desk::open().unwrap();
        let mut starter = token_of_this_process();
        let mut port = MACH_PORT_NULL;
        let service = CString::new(desk.name()).unwrap();
        // SAFETY: the name is a C string, and `port` is writable.
        let code = unsafe { bootstrap_look_up(bootstrap_port, service.as_ptr(), &mut port) };
        checked("look up", code).unwrap();
        let teller = Teller(Port {
            name: port,
            right: MACH_PORT_RIGHT_SEND,
        });
        teller.tell(Report::Started(1)).unwrap();
        starter[7] = starter[7].wrapping_add(1);
        let heard = desk.hear(&starter, shortly());
        assert_eq!(heard.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn an_order_for_a_starter_that_is_gone_can_be_given_again() {
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        assert!(ask(&name, this_process, Instant::now()).is_err());
        let null = std::fs::File::open("/dev/null").unwrap();
        let order = order();
        let files = [null.as_fd(); 3];
        assert!(desk.give(&order, files, this_process, soon()).is_err());

        let asking = std::thread::spawn(move || ask(&name, this_process, soon()));
        desk.give(&order, files, this_process, soon()).unwrap();
        let given = asking.join().unwrap().unwrap().unwrap();
        assert_eq!(Order::decode(&given.order).unwrap(), order);
    }

    #[test]
    fn a_service_that_is_gone_is_an_error() {
        let name = Desk::open().unwrap().name().to_string();
        assert!(ask(&name, this_process, soon()).is_err());
    }
}
