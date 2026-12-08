//! A relay for what a real one does not do: it takes any registration, announces
//! callers for as long as it is told to, and either pairs the hub's dials with
//! nobody or leaves them without an answer.

use dure_hub_protocol::frame;
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayChallenge, RelayControlEvent,
    RelayHello, RelayRole, encode_nonce,
};
use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

pub(crate) struct OddRelay {
    pub(crate) endpoint: String,
    /// The hub's dials as they come, each with its socket.
    pub(crate) dials: Receiver<(RelayHello, TcpStream)>,
}

impl OddRelay {
    /// Announce `callers` in turn, named `caller-0` and on.
    pub(crate) fn start(callers: usize, pairs: bool) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let (sender, dials) = channel();
        std::thread::spawn(move || {
            let (mut control, _) = listener.accept().unwrap();
            register_anyone(&mut control);
            let mut announcing = control.try_clone().unwrap();
            std::thread::spawn(move || {
                for caller in 0..callers {
                    let connection_id = format!("caller-{caller}");
                    let incoming = RelayControlEvent::Incoming { connection_id };
                    if write(&mut announcing, &incoming).is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            while let Ok((dial, _)) = listener.accept() {
                if answer(dial, pairs, &sender).is_none() {
                    return;
                }
            }
            drop(control);
        });
        Self { endpoint, dials }
    }
}

fn register_anyone(control: &mut TcpStream) {
    frame::read_bytes(control, MAX_RELAY_FRAME_BYTES).unwrap();
    let challenge = RelayChallenge {
        relay_protocol_version: RELAY_PROTOCOL_VERSION,
        nonce: encode_nonce(&[1; 32]),
    };
    write(control, &challenge).unwrap();
    frame::read_bytes(control, MAX_RELAY_FRAME_BYTES).unwrap();
    write(control, &RelayControlEvent::Registered).unwrap();
}

/// `None` once the test has gone.
fn answer(mut dial: TcpStream, pairs: bool, dials: &Sender<(RelayHello, TcpStream)>) -> Option<()> {
    let Ok(hello) = frame::read::<RelayHello, _>(&mut dial, MAX_RELAY_FRAME_BYTES) else {
        return Some(());
    };
    if pairs && hello.role == RelayRole::HubData {
        let _ = write(&mut dial, &RelayAnswer::Paired);
    }
    dials.send((hello, dial)).ok()
}

fn write(stream: &mut TcpStream, document: &impl serde::Serialize) -> std::io::Result<()> {
    stream.write_all(&frame::encode(document, MAX_RELAY_FRAME_BYTES).unwrap())
}
