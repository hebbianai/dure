//! How the helper gets the key of a recording: it asks the Mach service whose
//! name Dure opened it with. The system stamps every Mach message with the
//! process that sent it, so each side knows who is speaking, for that message
//! and not for whoever touched a socket last. A port is not inherited either.

use std::ffi::CString;
use std::io;
use std::mem::{offset_of, size_of};
use std::time::{Duration, Instant};

use dure_code_signature::AuditToken;
use mach2::bootstrap::{bootstrap_check_in, bootstrap_port};
use mach2::kern_return::KERN_SUCCESS;
use mach2::mach_port::mach_port_mod_refs;
use mach2::message::*;
use mach2::port::{MACH_PORT_NULL, MACH_PORT_RIGHT_RECEIVE, mach_port_right_t, mach_port_t};
use mach2::traps::mach_task_self;

use super::wire::Key;
use crate::Stop;

const ASK: mach_msg_id_t = 0x4475_7201;
const ANSWER: mach_msg_id_t = 0x4475_7202;
const SEND_TIMEOUT_MS: u32 = 1_000;
const HEADER: usize = size_of::<mach_msg_header_t>();

/// One message of either kind, with room behind it for what the system adds.
#[repr(C)]
struct Message {
    header: mach_msg_header_t,
    key: Key,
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

impl Message {
    fn new(id: mach_msg_id_t, bits: u32, to: mach_port_t, answers: mach_port_t) -> Self {
        Self {
            header: mach_msg_header_t {
                msgh_bits: bits,
                msgh_size: 0,
                msgh_remote_port: to,
                msgh_local_port: answers,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: id,
            },
            key: Key::default(),
            trailer: [0; 32],
        }
    }

    fn send(mut self, size: usize) -> io::Result<()> {
        self.header.msgh_size = size as u32;
        // SAFETY: the message is `size` bytes long or longer, and lives
        // through the call.
        let code = unsafe {
            mach_msg(
                &mut self.header,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                size as u32,
                0,
                MACH_PORT_NULL,
                SEND_TIMEOUT_MS,
                MACH_PORT_NULL,
            )
        };
        if code != MACH_MSG_SUCCESS {
            // SAFETY: a message that was not sent still owns its rights.
            unsafe { mach_msg_destroy(&mut self.header) };
        }
        checked("send", code)
    }

    /// The next message at `port` and the process that sent it.
    fn receive(port: &Port, until: Instant) -> io::Result<(Self, AuditToken)> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut message = Self::new(0, 0, MACH_PORT_NULL, MACH_PORT_NULL);
            // SAFETY: the whole of `message` is writable, and its size is
            // given.
            let code = unsafe {
                mach_msg(
                    &mut message.header,
                    MACH_RCV_MSG | MACH_RCV_TIMEOUT | ((MACH_RCV_TRAILER_AUDIT << 24) as i32),
                    0,
                    size_of::<Self>() as u32,
                    port.name,
                    left.as_millis().max(1) as u32,
                    MACH_PORT_NULL,
                )
            };
            match code {
                MACH_MSG_SUCCESS => {}
                // Somebody else's, and the system threw it away.
                MACH_RCV_TOO_LARGE | MACH_RCV_TIMED_OUT | MACH_RCV_INTERRUPTED => continue,
                code => return Err(io::Error::other(format!("receive: {code:#x}"))),
            }
            let end = (message.header.msgh_size as usize).next_multiple_of(4);
            let token = message.bytes().get(end..).and_then(sender);
            if let Some(token) = token {
                return Ok((message, token));
            }
            message.destroy();
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the message holds plain numbers with no gap between them.
        unsafe { std::slice::from_raw_parts(std::ptr::from_ref(self).cast(), size_of::<Self>()) }
    }

    fn is(&self, id: mach_msg_id_t, size: usize) -> bool {
        self.header.msgh_id == id
            && self.header.msgh_size as usize == size
            && self.header.msgh_bits & MACH_MSGH_BITS_COMPLEX == 0
    }

    fn destroy(mut self) {
        // SAFETY: a received message owns the rights that came with it.
        unsafe { mach_msg_destroy(&mut self.header) };
    }
}

/// The audit token in what the system put behind a message.
fn sender(trailer: &[u8]) -> Option<AuditToken> {
    let word = |at: usize| {
        let bytes = trailer.get(at..at + 4)?;
        Some(u32::from_ne_bytes(bytes.try_into().ok()?))
    };
    let whole = size_of::<mach_msg_audit_trailer_t>();
    if (word(offset_of!(mach_msg_audit_trailer_t, msgh_trailer_size))? as usize) < whole {
        return None;
    }
    let first = offset_of!(mach_msg_audit_trailer_t, msgh_audit);
    let mut token = AuditToken::default();
    for (index, value) in token.iter_mut().enumerate() {
        *value = word(first + index * 4)?;
    }
    Some(token)
}

/// The service Dure answers at, gone when it is dropped.
pub struct Counter {
    port: Port,
    name: String,
}

impl Counter {
    pub fn open() -> io::Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let name = format!(
            "io.hebbian.ade.dictation.{:032x}",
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

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Gives `key` to the first who asks and whom `trusts` accepts.
    pub fn hand_over(
        &self,
        key: &Key,
        trusts: impl Fn(&AuditToken) -> bool,
        until: Instant,
        stop: &Stop,
    ) -> io::Result<()> {
        loop {
            if stop.stopped() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let poll = until.min(Instant::now() + Duration::from_millis(20));
            let (asked, from) = match Message::receive(&self.port, poll) {
                Err(e) if e.kind() == io::ErrorKind::TimedOut && poll < until => continue,
                result => result?,
            };
            let once =
                asked.header.msgh_bits & MACH_MSGH_BITS_REMOTE_MASK == MACH_MSG_TYPE_MOVE_SEND_ONCE;
            if !(once && asked.is(ASK, HEADER) && trusts(&from)) {
                asked.destroy();
                continue;
            }
            if stop.stopped() {
                asked.destroy();
                return Err(io::ErrorKind::Interrupted.into());
            }
            if Instant::now() >= until {
                asked.destroy();
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut answer = Message::new(
                ANSWER,
                MACH_MSGH_BITS(MACH_MSG_TYPE_MOVE_SEND_ONCE, 0),
                asked.header.msgh_remote_port,
                MACH_PORT_NULL,
            );
            answer.key = *key;
            return answer.send(HEADER + size_of::<Key>());
        }
    }
}

/// Asks the service `name` for the key. `None` when what answers is not whom
/// `trusts` accepts.
#[cfg(any(test, feature = "helper-program"))]
pub fn ask(
    name: &str,
    trusts: impl Fn(&AuditToken) -> bool,
    timeout: Duration,
) -> io::Result<Option<Key>> {
    let answers = request(name)?;
    receive_key(&answers, trusts, timeout)
}

#[cfg(any(test, feature = "helper-program"))]
fn receive_key(
    answers: &Port,
    trusts: impl Fn(&AuditToken) -> bool,
    timeout: Duration,
) -> io::Result<Option<Key>> {
    // If Dure drops the service or exits, the outstanding send-once right
    // goes away. Its notification isn't an answer, so the helper ends.
    let (answer, from) = Message::receive(answers, Instant::now() + timeout)?;
    if answer.is(ANSWER, HEADER + size_of::<Key>()) && trusts(&from) {
        return Ok(Some(answer.key));
    }
    answer.destroy();
    Ok(None)
}

#[cfg(any(test, feature = "helper-program"))]
fn request(name: &str) -> io::Result<Port> {
    use mach2::bootstrap::bootstrap_look_up;
    use mach2::mach_port::mach_port_allocate;
    use mach2::port::MACH_PORT_RIGHT_SEND;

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
    Message::new(ASK, bits, to.name, answers.name).send(HEADER)?;
    Ok(answers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = [7; 32];
    const SOON: Duration = Duration::from_secs(5);

    /// The pid is the sixth word of an audit token.
    fn this_process(token: &AuditToken) -> bool {
        token[5] == std::process::id()
    }

    fn meet(
        asker: fn(&AuditToken) -> bool,
        dure: fn(&AuditToken) -> bool,
    ) -> (io::Result<()>, io::Result<Option<Key>>) {
        let counter = Counter::open().unwrap();
        let name = counter.name().to_string();
        let asking = std::thread::spawn(move || ask(&name, dure, Duration::from_millis(500)));
        let handed = counter.hand_over(
            &KEY,
            asker,
            Instant::now() + Duration::from_millis(500),
            &Stop::default(),
        );
        (handed, asking.join().unwrap())
    }

    #[test]
    fn a_waiting_helper_leaves_when_the_service_is_dropped() {
        let counter = Counter::open().unwrap();
        let pending = request(counter.name()).unwrap();
        drop(counter);
        assert_eq!(receive_key(&pending, this_process, SOON).unwrap(), None);
    }

    #[test]
    fn a_waiting_helper_leaves_when_dure_is_killed() {
        use std::process::Command;

        const SERVICE: &str = "DURE_TEST_DICTATION_SERVICE_FILE";
        if let Some(file) = std::env::var_os(SERVICE) {
            let counter = Counter::open().unwrap();
            std::fs::write(file, counter.name()).unwrap();
            std::thread::sleep(Duration::from_secs(20));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("service");
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "helper::handover::tests::a_waiting_helper_leaves_when_dure_is_killed",
            ])
            .env(SERVICE, &file)
            .spawn()
            .unwrap();
        let until = Instant::now() + SOON;
        let pending = loop {
            if let Ok(name) = std::fs::read_to_string(&file)
                && !name.is_empty()
            {
                break request(&name);
            }
            if Instant::now() >= until {
                break Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        owner.kill().unwrap();
        owner.wait().unwrap();
        assert_eq!(
            receive_key(&pending.unwrap(), this_process, SOON).unwrap(),
            None
        );
    }

    #[test]
    fn cancelling_during_identification_sends_no_key() {
        let stop = Stop::default();
        let counter = Counter::open().unwrap();
        let pending = request(counter.name()).unwrap();
        let result = counter.hand_over(
            &KEY,
            |_| {
                stop.stop();
                true
            },
            Instant::now() + SOON,
            &stop,
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(receive_key(&pending, this_process, SOON).unwrap(), None);
    }

    #[test]
    fn each_side_learns_from_the_system_who_the_other_is() {
        let (handed, key) = meet(this_process, this_process);
        handed.unwrap();
        assert_eq!(key.unwrap(), Some(KEY));
    }

    #[test]
    fn an_asker_that_is_not_the_helper_gets_no_key() {
        let (handed, key) = meet(|_| false, this_process);
        assert_eq!(handed.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(!matches!(key, Ok(Some(_))));
    }

    #[test]
    fn a_key_from_another_program_is_not_taken() {
        let (_, key) = meet(this_process, |_| false);
        assert_eq!(key.unwrap(), None);
    }

    #[test]
    fn a_service_that_is_gone_is_an_error() {
        let name = Counter::open().unwrap().name().to_string();
        assert!(ask(&name, this_process, SOON).is_err());
    }
}
