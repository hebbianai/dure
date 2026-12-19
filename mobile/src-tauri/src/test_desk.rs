//! A computer for tests of what this phone asks over one connection each: it
//! answers from a script and remembers every request.

use crate::hub_client::HubClientError;
use dure_hub_protocol::hello::{self, HubRequest};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{Cursor, Read, Write};
use std::rc::Rc;

/// One connection: what the computer answers, and a shared record of
/// what the phone sent on it.
pub(crate) struct Stream {
    reply: Cursor<Vec<u8>>,
    sent: Rc<RefCell<Vec<u8>>>,
}
impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.reply.read(bytes)
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.sent.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A computer that answers each connection with the next reply, and
/// remembers every request.
#[derive(Default)]
pub(crate) struct Desk {
    replies: VecDeque<Vec<u8>>,
    sent: Vec<Rc<RefCell<Vec<u8>>>>,
}
impl Desk {
    pub(crate) fn answering(replies: impl IntoIterator<Item = Vec<u8>>) -> Self {
        Self {
            replies: replies.into_iter().collect(),
            sent: Vec::new(),
        }
    }
    pub(crate) fn dial(&mut self) -> Result<Stream, HubClientError> {
        let reply = self
            .replies
            .pop_front()
            .ok_or_else(|| HubClientError::Unreachable("no answer".into()))?;
        let sent = Rc::new(RefCell::new(Vec::new()));
        self.sent.push(sent.clone());
        Ok(Stream {
            reply: Cursor::new(reply),
            sent,
        })
    }
    pub(crate) fn requests(&self) -> Vec<HubRequest> {
        self.sent
            .iter()
            .map(|sent| {
                let hello = hello::read_hello(&mut Cursor::new(sent.borrow().clone())).unwrap();
                assert_eq!(hello.token, "paired-token");
                hello.request
            })
            .collect()
    }
}

/// The computer took the greeting.
pub(crate) fn ack() -> Vec<u8> {
    hello::encode_ack("device-1", "Phone").unwrap()
}
