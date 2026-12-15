use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const BUDGET: Duration = Duration::from_millis(50);
/// A read that waits far past the budget, as one stuck in the kernel.
const STUCK: Duration = Duration::from_secs(2);

fn unread(start_time: u64, name: &str) -> Unread {
    Unread {
        start_time: Some(start_time),
        name: name.to_owned(),
        zombie: false,
    }
}

/// A reader whose reads of `stuck_pids` never come back in time, counting
/// every read it starts.
fn reader(stuck_pids: &'static [u32], reads: Arc<AtomicUsize>) -> CommandReader {
    CommandReader::with(
        Arc::new(move |pid, _: &Unread| {
            reads.fetch_add(1, Ordering::SeqCst);
            if stuck_pids.contains(&pid) {
                thread::sleep(STUCK);
            }
            Some(format!("/usr/bin/tool-{pid}"))
        }),
        BUDGET,
    )
}

fn commands(reads: &[Read]) -> Vec<(u32, &str)> {
    reads
        .iter()
        .map(|read| (read.pid, read.command.as_str()))
        .collect()
}

#[test]
fn a_batch_is_read_in_order() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(&[], Arc::clone(&reads));
    let read = reader.read(vec![(1, unread(10, "one")), (2, unread(20, "two"))]);
    assert_eq!(
        commands(&read),
        [(1, "/usr/bin/tool-1"), (2, "/usr/bin/tool-2")]
    );
    assert_eq!(read[1].start_time, Some(20));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

#[test]
fn a_read_stuck_in_the_kernel_costs_one_budget_once() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(&[2], Arc::clone(&reads));
    let started = Instant::now();
    let read = reader.read(vec![
        (1, unread(10, "one")),
        (2, unread(20, "nfs-tool")),
        (3, unread(30, "three")),
    ]);
    assert!(started.elapsed() < STUCK, "{:?}", started.elapsed());
    // What came before the stuck read is kept; what came after is still
    // unread, for the next batch.
    assert_eq!(commands(&read), [(1, "/usr/bin/tool-1")]);

    let started = Instant::now();
    let read = reader.read(vec![(2, unread(20, "nfs-tool")), (3, unread(30, "three"))]);
    assert!(started.elapsed() < BUDGET * 10, "{:?}", started.elapsed());
    #[cfg(target_os = "macos")]
    let shown = "(nfs-tool)";
    #[cfg(target_os = "linux")]
    let shown = "[nfs-tool]";
    // The stuck process is shown by its name without another read, and a new
    // reader reads the rest.
    assert_eq!(commands(&read), [(2, shown), (3, "/usr/bin/tool-3")]);
    assert_eq!(reads.load(Ordering::SeqCst), 3);
}

#[test]
fn a_new_process_with_a_stuck_ones_pid_is_read() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(&[], Arc::clone(&reads));
    reader.lock().stuck.insert((7, Some(70)));
    let read = reader.read(vec![(7, unread(71, "later"))]);
    assert_eq!(commands(&read), [(7, "/usr/bin/tool-7")]);
}

#[test]
fn past_the_stuck_readers_bound_no_command_line_is_read() {
    let reads = Arc::new(AtomicUsize::new(0));
    let reader = reader(&[], Arc::clone(&reads));
    {
        let mut state = reader.lock();
        for pid in 0..u32::try_from(MAX_STUCK_READERS).unwrap() {
            state.stuck.insert((1000 + pid, Some(1)));
        }
    }
    let read = reader.read(vec![(5, unread(50, "five"))]);
    #[cfg(target_os = "macos")]
    assert_eq!(commands(&read), [(5, "(five)")]);
    #[cfg(target_os = "linux")]
    assert_eq!(commands(&read), [(5, "[five]")]);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}
