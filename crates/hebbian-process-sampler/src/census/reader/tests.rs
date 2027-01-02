use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const STUCK_AFTER_HERE: Duration = Duration::from_millis(50);
/// A read that waits far past `STUCK_AFTER_HERE`, as one stuck in the kernel.
const STUCK: Duration = Duration::from_millis(1500);

fn unread(start_time: u64, name: &str) -> Unread {
    Unread {
        start_time: Some(start_time),
        name: name.to_owned(),
        zombie: false,
    }
}

/// A reader whose reads take `delay(pid)`, counting every read it starts.
fn reader(
    delay: impl Fn(u32) -> Duration + Send + Sync + 'static,
    reads: Arc<AtomicUsize>,
) -> CommandReader {
    reader_bound_by(delay, reads, STUCK_AFTER_HERE)
}

/// The same, with reads stuck after `stuck_after`.
fn reader_bound_by(
    delay: impl Fn(u32) -> Duration + Send + Sync + 'static,
    reads: Arc<AtomicUsize>,
    stuck_after: Duration,
) -> CommandReader {
    CommandReader::with(
        Arc::new(move |pid, _: &Unread| {
            reads.fetch_add(1, Ordering::SeqCst);
            thread::sleep(delay(pid));
            Some((format!("/usr/bin/tool-{pid}"), None))
        }),
        stuck_after,
    )
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn commands(reads: &[Read]) -> Vec<(u32, &str)> {
    reads
        .iter()
        .map(|read| (read.pid, read.command.as_str()))
        .collect()
}

#[cfg(any(target_os = "macos", windows))]
fn shown(name: &str) -> String {
    format!("({name})")
}

#[cfg(target_os = "linux")]
fn shown(name: &str) -> String {
    format!("[{name}]")
}

#[test]
fn a_batch_is_read_in_order() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(|_| Duration::ZERO, Arc::clone(&reads));
    let read = reader.read(vec![(1, unread(10, "one")), (2, unread(20, "two"))], soon());
    assert_eq!(
        commands(&read),
        [(1, "/usr/bin/tool-1"), (2, "/usr/bin/tool-2")]
    );
    assert_eq!(read[1].start_time, Some(20));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

#[test]
fn reads_that_are_slow_but_each_within_the_bound_are_never_stuck() {
    let reads = Arc::new(AtomicUsize::new(0));
    // Together far past the bound, each well within it, with room for a
    // sleep that a loaded machine stretches.
    let reader = reader_bound_by(
        |_| Duration::from_millis(100),
        Arc::clone(&reads),
        Duration::from_millis(500),
    );
    let batch = (1..=10)
        .map(|pid| (pid, unread(u64::from(pid), "tool")))
        .collect();
    let read = reader.read(batch, soon());
    assert_eq!(read.len(), 10);
    assert!(
        read.iter()
            .all(|read| read.command.starts_with("/usr/bin/tool-"))
    );
    assert!(reader.lock().stuck.is_empty());
}

#[test]
fn a_stuck_read_costs_one_bound_and_holds_its_process_until_it_returns() {
    let reads = Arc::new(AtomicUsize::new(0));
    // Only its first read of pid 2 is stuck.
    let stuck_once = AtomicUsize::new(0);
    let reader = reader(
        move |pid| {
            if pid == 2 && stuck_once.fetch_add(1, Ordering::SeqCst) == 0 {
                STUCK
            } else {
                Duration::ZERO
            }
        },
        Arc::clone(&reads),
    );
    let started = Instant::now();
    let read = reader.read(
        vec![
            (1, unread(10, "one")),
            (2, unread(20, "nfs-tool")),
            (3, unread(30, "three")),
        ],
        soon(),
    );
    assert!(started.elapsed() < STUCK, "{:?}", started.elapsed());
    // What came before the stuck read is kept; what came after is still
    // unread.
    assert_eq!(commands(&read), [(1, "/usr/bin/tool-1")]);

    // The stuck process shows its name without another read, and a new
    // reader reads the rest, without waiting on the stuck read.
    let started = Instant::now();
    let read = reader.read(
        vec![(2, unread(20, "nfs-tool")), (3, unread(30, "three"))],
        soon(),
    );
    assert!(started.elapsed() < STUCK, "{:?}", started.elapsed());
    let name = shown("nfs-tool");
    assert_eq!(
        commands(&read),
        [(2, name.as_str()), (3, "/usr/bin/tool-3")]
    );
    assert_eq!(reads.load(Ordering::SeqCst), 3);

    // Once the stuck read returns, its process is read again.
    let deadline = Instant::now() + STUCK * 2;
    while !reader.lock().stuck.is_empty() {
        assert!(Instant::now() < deadline, "the stuck read never returned");
        thread::sleep(Duration::from_millis(10));
    }
    let read = reader.read(vec![(2, unread(20, "nfs-tool"))], soon());
    assert_eq!(commands(&read), [(2, "/usr/bin/tool-2")]);
}

#[test]
fn a_batch_queued_behind_a_stuck_read_is_read_by_the_next_reader() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = Arc::new(reader(
        |pid| if pid == 2 { STUCK } else { Duration::ZERO },
        Arc::clone(&reads),
    ));
    let first = {
        let reader = Arc::clone(&reader);
        thread::spawn(move || reader.read(vec![(2, unread(20, "nfs-tool"))], soon()))
    };
    // Queue a batch behind the stuck read on the same reader.
    while reader.lock().reading.is_empty() {
        thread::sleep(Duration::from_millis(1));
    }
    let queued = reader.read(vec![(5, unread(50, "five"))], soon());
    // Its own process is not blamed: it is still unread, for the next reader.
    assert!(queued.is_empty());
    assert!(!reader.lock().stuck.values().any(|stuck| stuck.0 == 5));
    assert!(first.join().unwrap().is_empty());
    let read = reader.read(vec![(5, unread(50, "five"))], soon());
    assert_eq!(commands(&read), [(5, "/usr/bin/tool-5")]);
    // Once the stuck read returns, the reader left waiting starts no read
    // for the batch nobody waits for any more.
    let deadline = Instant::now() + STUCK * 2;
    while !reader.lock().stuck.is_empty() {
        assert!(Instant::now() < deadline, "the stuck read never returned");
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(50));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

#[test]
fn a_stuck_first_read_is_called_stuck_soon_after_the_bound() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(|_| STUCK, Arc::clone(&reads));
    let started = Instant::now();
    let read = reader.read(vec![(2, unread(20, "nfs-tool"))], soon());
    assert!(read.is_empty());
    // Soon after the bound: neither when the read returns nor at the
    // request's deadline, five seconds away.
    assert!(started.elapsed() < STUCK, "{:?}", started.elapsed());
    assert!(reader.lock().stuck.values().any(|stuck| stuck.0 == 2));
    let read = reader.read(vec![(2, unread(20, "nfs-tool"))], soon());
    assert!(read[0].stuck);
}

#[test]
fn a_new_process_with_a_stuck_ones_pid_is_read() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(|_| Duration::ZERO, Arc::clone(&reads));
    reader.lock().stuck.insert(99, (7, Some(70)));
    let read = reader.read(vec![(7, unread(71, "later"))], soon());
    assert_eq!(commands(&read), [(7, "/usr/bin/tool-7")]);
}

#[test]
fn with_every_reader_stuck_no_command_line_is_read() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(|_| Duration::ZERO, Arc::clone(&reads));
    {
        let mut state = reader.lock();
        for stuck in 0..u32::try_from(MAX_STUCK_READS).unwrap() {
            state
                .stuck
                .insert(u64::from(stuck), (1000 + stuck, Some(1)));
        }
    }
    let read = reader.read(vec![(5, unread(50, "five"))], soon());
    let name = shown("five");
    assert_eq!(commands(&read), [(5, name.as_str())]);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_read_past_the_requests_deadline_is_left_for_later() {
    // The second read waits until the test lets it go: past the deadline,
    // with a bound far past it, so it is left unread and not stuck.
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let reader = CommandReader::with(
        Arc::new(move |pid, _: &Unread| {
            if pid == 2 {
                let _ = gate.lock().unwrap().recv();
            }
            Some((format!("/usr/bin/tool-{pid}"), None))
        }),
        STUCK,
    );
    let read = reader.read(
        vec![(1, unread(10, "one")), (2, unread(20, "two"))],
        Instant::now() + Duration::from_millis(200),
    );
    assert_eq!(commands(&read), [(1, "/usr/bin/tool-1")]);
    assert!(reader.lock().stuck.is_empty());
    drop(release);
}
