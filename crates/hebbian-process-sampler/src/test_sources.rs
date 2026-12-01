//! Process sources that stand in for `ps` in the census and client tests.

use crate::ProcessRecord;
use crate::census::{ProcessSource, ProcessTable};
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

pub(crate) struct CountingSource {
    pub(crate) samples: AtomicUsize,
    pub(crate) table: ProcessTable,
}

impl ProcessSource for CountingSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        self.samples.fetch_add(1, Ordering::SeqCst);
        Ok(self.table.clone())
    }
}

pub(crate) struct FailingSource {
    pub(crate) samples: AtomicUsize,
}

impl ProcessSource for FailingSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        self.samples.fetch_add(1, Ordering::SeqCst);
        Err(io::Error::other("injected sample failure"))
    }
}

/// Succeeds once, then every later census fails, as on a machine that has
/// just become too loaded for `ps` to finish inside its budget.
pub(crate) struct FailsAfterFirstSource {
    pub(crate) samples: AtomicUsize,
    pub(crate) table: ProcessTable,
}

impl ProcessSource for FailsAfterFirstSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        if self.samples.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(self.table.clone())
        } else {
            Err(io::Error::other("injected later census failure"))
        }
    }
}

pub(crate) struct SlowSource {
    pub(crate) samples: AtomicUsize,
    pub(crate) delay: Duration,
}

impl ProcessSource for SlowSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        self.samples.fetch_add(1, Ordering::SeqCst);
        thread::sleep(self.delay);
        Ok(ProcessTable::default())
    }
}

pub(crate) struct AppearingProcessSource {
    pub(crate) samples: AtomicUsize,
    pub(crate) pid: u32,
}

impl ProcessSource for AppearingProcessSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        let sample = self.samples.fetch_add(1, Ordering::SeqCst);
        Ok(if sample == 0 {
            ProcessTable::default()
        } else {
            ProcessTable {
                records: vec![ProcessRecord {
                    pid: self.pid,
                    parent_pid: 1,
                    session_id: self.pid,
                    command: "/bin/sh".into(),
                }],
                ..ProcessTable::default()
            }
        })
    }
}

pub(crate) struct BlockingRefreshSource {
    pub(crate) samples: AtomicUsize,
    pub(crate) table: ProcessTable,
    pub(crate) fail_refresh: bool,
    pub(crate) refresh_started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) release_refresh: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl ProcessSource for BlockingRefreshSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        if self.samples.fetch_add(1, Ordering::SeqCst) > 0 {
            if let Some(refresh_started) = self.refresh_started.lock().unwrap().take() {
                refresh_started.send(()).unwrap();
            }
            self.release_refresh.lock().unwrap().recv().unwrap();
            if self.fail_refresh {
                return Err(io::Error::other("injected fresh census failure"));
            }
        }
        Ok(self.table.clone())
    }
}

pub(crate) struct PanickingRefreshSource {
    pub(crate) samples: AtomicUsize,
    pub(crate) table: ProcessTable,
    pub(crate) refresh_started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) release_refresh: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl ProcessSource for PanickingRefreshSource {
    fn sample(&self, _timeout: Duration) -> io::Result<ProcessTable> {
        let sample = self.samples.fetch_add(1, Ordering::SeqCst);
        if sample == 1 {
            if let Some(refresh_started) = self.refresh_started.lock().unwrap().take() {
                refresh_started.send(()).unwrap();
            }
            self.release_refresh.lock().unwrap().recv().unwrap();
            panic!("injected process census panic");
        }
        Ok(self.table.clone())
    }
}
