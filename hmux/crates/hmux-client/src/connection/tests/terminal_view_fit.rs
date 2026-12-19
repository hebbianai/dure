//! A terminal that its Host, started before #2522 was fixed, can't show.

use super::*;
use crate::{FittedTerminalSurface, attach_fitted_terminal_surface};
use hmux_local_platform::transport::fd::{FdFrameReader, UnixSocketFrameWriter};
use hmux_session_protocol::{ResizeReceipt, ResizeReceiptState};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

/// What a released Host answers an attach to a terminal it can't show.
fn refusal() -> ClientError {
    ClientError::HostRefused {
        code: crate::HostErrorCode::TransportClosed,
        message: "Hmux could not prepare the initial terminal viewport: \
                  terminal viewport capture requires 16777217 bytes, maximum is 16777216"
            .into(),
        retry: crate::RetryDirective::Reconnect,
    }
}

/// A writer on a terminal of this size. Its Host takes one resize and reports
/// the size it was asked for.
fn writer(columns: u16, rows: u16, resized: mpsc::Sender<(u16, u16)>) -> LocalConnection {
    #[derive(Debug)]
    struct NoopInterrupt;
    impl TransportInterrupt for NoopInterrupt {
        fn interrupt(&self) {}
    }

    let (client, mut host) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let send = |host: &mut UnixStream, frame_id, body| {
            let frame = WireFrame {
                protocol_version: PROTOCOL_V1,
                frame_id,
                body,
            };
            host.write_all(&codec().encode(&frame).unwrap()).unwrap();
        };
        codec().read_from(&mut host).unwrap();
        let ack = hello_ack(&[
            "screen_snapshot",
            "live_output",
            "terminal_input",
            "terminal_resize",
        ]);
        let mut screen = screen_snapshot(ack.current_output_seq);
        (screen.columns, screen.rows) = (columns, rows);
        send(&mut host, 1, FrameBody::HelloAck(ack));
        send(&mut host, 2, FrameBody::ScreenSnapshot(screen));
        // A terminal that is small already is left alone.
        let Ok(frame) = codec().read_from(&mut host) else {
            return;
        };
        let FrameBody::Resize(resize) = frame.body else {
            panic!("the writer only resizes");
        };
        // First, so the next attach sees the new size.
        resized.send((resize.columns, resize.rows)).unwrap();
        send(
            &mut host,
            3,
            FrameBody::ResizeReceipt(ResizeReceipt {
                request_id: resize.request_id,
                controller_generation: resize.controller_generation,
                rows: Some(resize.rows),
                columns: Some(resize.columns),
                state: ResizeReceiptState::AppliedToTerminal,
                reason: None,
            }),
        );
        // Read until the writer detaches.
        while codec().read_from(&mut host).is_ok() {}
    });
    LocalConnection::attach_over_transport(
        AttachedTransport::relayed(
            Box::new(FdFrameReader::new(client.try_clone().unwrap())),
            Box::new(UnixSocketFrameWriter::new(client)),
            Arc::new(NoopInterrupt),
        ),
        fence(),
        "attach-secret".to_string(),
        ConnectionOptions::new(LocalAttachRole::Controller, None),
    )
    .unwrap()
}

/// Attaches to a terminal of this size on a Host that shows at most `shown`
/// cells. Returns the answer and every size the terminal was given.
fn attach(
    size: (u16, u16),
    shown: u32,
) -> (Result<FittedTerminalSurface, ClientError>, Vec<(u16, u16)>) {
    let (resized, sizes) = mpsc::channel();
    let size = RefCell::new(size);
    let given = RefCell::new(Vec::new());
    let take_new_size = || {
        while let Ok(new) = sizes.try_recv() {
            given.borrow_mut().push(new);
            size.replace(new);
        }
    };
    let answer = attach_fitted_terminal_surface(
        || {
            take_new_size();
            let (columns, rows) = *size.borrow();
            if u32::from(columns) * u32::from(rows) > shown {
                return Err(refusal());
            }
            Ok(terminal_surface_with_live_host().0)
        },
        || {
            let (columns, rows) = *size.borrow();
            Ok(writer(columns, rows, resized.clone()))
        },
        |error: &ClientError| Some(error),
    );
    take_new_size();
    (answer, given.into_inner())
}

#[test]
fn a_terminal_too_large_for_its_host_is_shown_smaller() {
    let (fitted, sizes) = attach((788, 137), 94_000);
    assert_eq!(fitted.unwrap().cell_limit, Some(80_000));
    assert_eq!(sizes, [(583, 137)]);
}

#[test]
fn a_terminal_its_host_shows_keeps_its_size() {
    let (fitted, sizes) = attach((591, 137), 94_000);
    assert_eq!(fitted.unwrap().cell_limit, None);
    assert!(sizes.is_empty());
}

#[test]
fn a_screen_full_of_links_takes_another_step() {
    let (fitted, sizes) = attach((788, 137), 45_000);
    assert_eq!(fitted.unwrap().cell_limit, Some(39_935));
    assert_eq!(sizes, [(583, 137), (291, 137)]);
}

#[test]
fn a_refusal_the_size_does_not_explain_is_reported() {
    let (fitted, sizes) = attach((788, 137), 0);
    assert!(fitted.err().unwrap().is_terminal_too_large_to_show());
    assert_eq!(sizes, [(583, 137), (291, 137)]);
}

#[test]
fn a_terminal_another_pane_has_made_smaller_is_left_as_it_is() {
    let refused = Cell::new(false);
    let (resized, sizes) = mpsc::channel();
    // Refused at 788x137. Before the writer is there, it is 583x137 already.
    let fitted = attach_fitted_terminal_surface(
        || match refused.replace(true) {
            false => Err(refusal()),
            true => Ok(terminal_surface_with_live_host().0),
        },
        || Ok(writer(583, 137, resized.clone())),
        |error: &ClientError| Some(error),
    );
    assert_eq!(fitted.unwrap().cell_limit, Some(80_000));
    assert!(sizes.try_recv().is_err());
}

#[test]
fn another_refusal_never_touches_the_size() {
    let answer = attach_fitted_terminal_surface(
        || Err(ClientError::ProtocolVersionMismatch),
        || panic!("no writer is needed"),
        |error: &ClientError| Some(error),
    );
    assert!(matches!(
        answer.err(),
        Some(ClientError::ProtocolVersionMismatch)
    ));
}
