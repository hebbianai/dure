//! The daemon: accepts same-user connections on the sampler socket and answers
//! each request from one shared census.

use crate::census::{ProcessSource, SharedSamplerState};
use crate::wire::{
    IO_TIMEOUT, REQUEST_BYTES, SamplerRequest, SamplerResponse, decode_request, encode_attestation,
    encode_response, read_exact_before, write_all_before,
};
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
use std::os::unix::prelude::AsRawFd;
use std::sync::mpsc::{TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The accept loop answers an overflowing queue itself, so the bound has to be
/// small enough that one unreadable client cannot stall accepting.
const OVERLOAD_REPLY_TIMEOUT: Duration = Duration::from_millis(50);
pub(crate) const MAX_SAMPLER_WORKERS: usize = 4;
const MAX_PENDING_CONNECTIONS: usize = 32;

pub(crate) fn serve(
    listener: UnixListener,
    expected_uid: u32,
    freshness: Duration,
    source: Arc<dyn ProcessSource>,
) {
    let sampler = Arc::new(SharedSamplerState::new(freshness, source));
    let (connections_tx, connections_rx) = sync_channel(MAX_PENDING_CONNECTIONS);
    let worker_count = spawn_sampler_workers(
        connections_rx,
        sampler,
        |worker_index, receiver, sampler| {
            thread::Builder::new()
                .name(format!("hebbian-process-sampler-{worker_index}"))
                .spawn(move || sampler_worker(receiver, sampler))
                .map(|_| ())
        },
    );
    if worker_count == 0 {
        return;
    }

    for incoming in listener.incoming() {
        let Ok(stream) = incoming else {
            continue;
        };
        if peer_uid(&stream) != Some(expected_uid) {
            continue;
        }
        match connections_tx.try_send(stream) {
            Ok(()) => {}
            // Dropping the stream would reach the client as a bare EOF, which
            // is the signature of a peer that cannot speak this protocol at
            // all — and would demote a merely busy daemon to temporarily
            // unusable. Overload is transient, so say so.
            Err(TrySendError::Full(stream)) => refuse_overloaded_connection(stream),
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
}

fn spawn_sampler_workers<F>(
    connections_rx: std::sync::mpsc::Receiver<UnixStream>,
    sampler: Arc<SharedSamplerState>,
    mut spawn: F,
) -> usize
where
    F: FnMut(
        usize,
        Arc<Mutex<std::sync::mpsc::Receiver<UnixStream>>>,
        Arc<SharedSamplerState>,
    ) -> io::Result<()>,
{
    let connections_rx = Arc::new(Mutex::new(connections_rx));
    let mut worker_count = 0;
    for worker_index in 0..MAX_SAMPLER_WORKERS {
        if spawn(
            worker_index,
            Arc::clone(&connections_rx),
            Arc::clone(&sampler),
        )
        .is_ok()
        {
            worker_count += 1;
        }
    }
    // Do not keep a receiver alive in the accept thread. If every worker exits,
    // the next enqueue observes Disconnected and tears down the stale listener.
    worker_count
}

fn sampler_worker(
    connections_rx: Arc<Mutex<std::sync::mpsc::Receiver<UnixStream>>>,
    sampler: Arc<SharedSamplerState>,
) {
    loop {
        let stream = {
            let Ok(receiver) = connections_rx.lock() else {
                return;
            };
            let Ok(stream) = receiver.recv() else {
                return;
            };
            stream
        };
        handle_connection(stream, &sampler);
    }
}

fn refuse_overloaded_connection(mut stream: UnixStream) {
    let deadline = Instant::now() + OVERLOAD_REPLY_TIMEOUT;
    if write_all_before(&mut stream, &encode_attestation(), deadline).is_err() {
        return;
    }
    if let Ok(encoded) = encode_response(SamplerResponse::Unavailable) {
        let _ = write_all_before(&mut stream, &encoded, deadline);
    }
}

fn handle_connection(mut stream: UnixStream, sampler: &SharedSamplerState) {
    let request_deadline = Instant::now() + IO_TIMEOUT;
    // Attest before reading anything. A client speaking another version must
    // be told what this daemon serves rather than left to infer it from a
    // closed socket, and writing first costs no extra round trip: the request
    // is already in flight while this is being written.
    if write_all_before(&mut stream, &encode_attestation(), request_deadline).is_err() {
        return;
    }
    let mut request = [0_u8; REQUEST_BYTES];
    if read_exact_before(&mut stream, &mut request, request_deadline).is_err() {
        return;
    }
    let Ok(request) = decode_request(request) else {
        return;
    };
    let response = match request {
        SamplerRequest::Agent(root_pid) => match sampler.agent_process(root_pid) {
            Ok(Some(process)) => SamplerResponse::Agent(process),
            Ok(None) => SamplerResponse::None,
            Err(_) => SamplerResponse::Unavailable,
        },
        SamplerRequest::Foreground(root_pid) => match sampler.foreground_process(root_pid) {
            Ok(Some(process)) => SamplerResponse::Foreground(process),
            Ok(None) => SamplerResponse::None,
            Err(_) => SamplerResponse::Unavailable,
        },
        SamplerRequest::TreeUsage(root_pid) => match sampler.process_tree_usage(root_pid) {
            Ok(Some(usage)) => SamplerResponse::TreeUsage(usage),
            Ok(None) => SamplerResponse::None,
            Err(_) => SamplerResponse::Unavailable,
        },
        SamplerRequest::Snapshot => match sampler.process_snapshot() {
            Ok(snapshot) => SamplerResponse::Snapshot(snapshot),
            Err(_) => SamplerResponse::Unavailable,
        },
        SamplerRequest::FreshSnapshot => match sampler.fresh_process_snapshot() {
            Ok(snapshot) => SamplerResponse::Snapshot(snapshot),
            Err(_) => SamplerResponse::Unavailable,
        },
        SamplerRequest::CompleteSnapshot {
            required_pid,
            max_age_ms,
        } => match sampler.complete_process_snapshot_containing(
            required_pid,
            Duration::from_millis(u64::from(max_age_ms)),
        ) {
            Ok(snapshot) => SamplerResponse::Snapshot(snapshot),
            Err(_) => SamplerResponse::Unavailable,
        },
    };
    let encoded =
        encode_response(response).or_else(|_| encode_response(SamplerResponse::Unavailable));
    if let Ok(encoded) = encoded {
        let _ = write_all_before(&mut stream, &encoded, Instant::now() + IO_TIMEOUT);
    }
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    (result == 0).then_some(credentials.uid)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let mut uid = 0;
    let mut gid = 0;
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (result == 0).then_some(uid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
fn peer_uid(_stream: &UnixStream) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_FRESHNESS;
    use crate::census::ProcessTable;
    use crate::test_sources::CountingSource;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn failed_worker_spawns_drop_the_connection_receiver() {
        let sampler = Arc::new(SharedSamplerState::new(
            DEFAULT_FRESHNESS,
            Arc::new(CountingSource {
                samples: AtomicUsize::new(0),
                table: ProcessTable::default(),
            }),
        ));
        let (connections_tx, connections_rx) = sync_channel(1);

        let worker_count = spawn_sampler_workers(
            connections_rx,
            sampler,
            |_worker_index, _receiver, _sampler| {
                Err(io::Error::other("injected worker spawn failure"))
            },
        );

        assert_eq!(worker_count, 0);
        let (stream, _peer) = UnixStream::pair().unwrap();
        assert!(matches!(
            connections_tx.try_send(stream),
            Err(TrySendError::Disconnected(_))
        ));
    }
}
