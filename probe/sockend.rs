// Does ending a socket on a copied handle wake a reader on the first one? Throwaway.
use std::{io::Read, net::{Shutdown, TcpListener, TcpStream}, os::windows::io::AsRawSocket, sync::mpsc, thread, time::{Duration, Instant}};
#[link(name = "kernel32")]
unsafe extern "system" { fn CancelIoEx(file: *mut core::ffi::c_void, overlapped: *mut core::ffi::c_void) -> i32; }
#[derive(Clone, Copy, Debug)]
enum How { ShutdownOnly, ShutdownThenCancel, CancelOnly }
fn once(how: How, limit: Option<Duration>, before: Duration) -> (Duration, String, String) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut data = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (_peer, _) = listener.accept().unwrap();
    data.set_read_timeout(limit).unwrap();
    let copy = data.try_clone().unwrap();
    let (said, ready) = mpsc::channel(); let (done, end) = mpsc::channel();
    let reader = thread::spawn(move || { said.send(()).unwrap(); let first = data.read(&mut [0]); done.send((Instant::now(), format!("{first:?}"))).unwrap(); format!("{:?}", data.read(&mut [0])) });
    ready.recv().unwrap(); thread::sleep(before);
    let from = Instant::now();
    if !matches!(how, How::CancelOnly) { copy.shutdown(Shutdown::Both).unwrap(); }
    if !matches!(how, How::ShutdownOnly) { unsafe { CancelIoEx(copy.as_raw_socket() as *mut _, std::ptr::null_mut()); } }
    match end.recv_timeout(Duration::from_secs(4)) {
        Ok((at, first)) => (at.saturating_duration_since(from), first, reader.join().unwrap()),
        Err(_) => { drop(_peer); let _ = reader.join(); (Duration::from_secs(4), "NOT WOKEN in 4 s".into(), String::new()) }
    }
}
fn main() {
    let mut runs = Vec::new();
    for how in [How::ShutdownOnly, How::CancelOnly, How::ShutdownThenCancel] {
        for limit in [None, Some(Duration::from_secs(60))] {
            for before in [0u64, 1, 50] {
                // Cancel alone can come before the reader waits; it is only asked about a reader that does.
                if matches!(how, How::CancelOnly) && before < 50 { continue; }
                let count = if matches!(how, How::ShutdownThenCancel) { 200 } else { 8 };
                runs.push(thread::spawn(move || {
                    let each: Vec<_> = (0..count).map(|_| once(how, limit, Duration::from_millis(before))).collect();
                    let stuck = each.iter().filter(|e| e.1.starts_with("NOT")).count();
                    let slowest = each.iter().map(|e| e.0).max().unwrap();
                    let mut ends: Vec<_> = each.iter().map(|e| format!("{} then {}", e.1, e.2)).collect(); ends.sort(); ends.dedup();
                    println!("## {how:?} limit {limit:?} after {before} ms: {stuck} of {count} not woken, slowest {slowest:?}, reads {ends:?}");
                }));
            }
        }
    }
    for run in runs { run.join().unwrap(); }
}
