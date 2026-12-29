//! What goes wrong in the hub, for the process it runs in.
//!
//! The backend's log holds no text from run time (#2570). So a process that
//! keeps such a log is told what happened as one of a closed list, with the
//! system's number, and never gets an error's own words. In any other process
//! both are printed.

use std::fmt;
use std::sync::OnceLock;

/// One thing that went wrong.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HubTrouble {
    /// A phone's terminal did not open.
    Terminal(TerminalStep),
    /// The list of paired phones could not be read or written.
    PairedPhones(ListStep),
    /// A host key Dure kept for the person could not be taken out, though the
    /// person's own replaced it.
    KeptHostKey,
    /// This was too large for a frame, so it was not sent. The other side only
    /// sees that no answer came. It is named by a code, such as
    /// `session_list`.
    FrameNotSent(&'static str),
    /// This process may hold fewer files open than the hub can need. The limit
    /// is not there when the system did not tell it.
    OpenFilesLow { limit: Option<u64>, needed: u64 },
    /// Whether a team's device may come in was not found out: its session has no
    /// value to check the device's proof against.
    TeamCallNotJudged,
    /// A team's store that had failed answers again.
    TeamStoreRecovered,
    /// The push service refused a message that names a notice and no agent,
    /// as one from before such messages does, so it went once more as the
    /// service's own sentence: the phone shows no words (#1297).
    NoticeSentPlain,
    /// A damaged terminal reply record was set aside after all reservations expired.
    TerminalRepliesSetAside,
}

/// How far a phone's terminal had come.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalStep {
    /// Reaching the other Host it runs on, with the code for why not.
    /// An older app gives none, as does a failure without a known cause.
    OtherHost(Option<&'static str>),
    /// Checking that the program is the one the host chose.
    Verify,
    /// Asking the program what it can do.
    Capabilities,
    Start,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListStep {
    Read,
    Write,
}

impl fmt::Display for HubTrouble {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Terminal(step) => write!(formatter, "A phone's terminal did not open ({step:?})"),
            Self::PairedPhones(ListStep::Read) => {
                formatter.write_str("The list of paired phones could not be read")
            }
            Self::PairedPhones(ListStep::Write) => {
                formatter.write_str("The list of paired phones could not be saved")
            }
            Self::KeptHostKey => formatter.write_str("A host key Dure kept was not taken out"),
            Self::FrameNotSent(what) => write!(formatter, "Too large to send: {what}"),
            Self::OpenFilesLow { needed, .. } => write!(
                formatter,
                "The phone hub may need {needed} open files; connections may fail with \"too many open files\""
            ),
            Self::TeamCallNotJudged => formatter.write_str("A team's device could not be judged"),
            Self::TeamStoreRecovered => formatter.write_str("A team's store works again"),
            Self::TerminalRepliesSetAside => {
                formatter.write_str("Set aside a damaged terminal reply record")
            }
            Self::NoticeSentPlain => {
                formatter.write_str("A command's message went to a phone without its words")
            }
        }
    }
}

/// Takes a trouble and the system's number for why.
pub type Reporter = fn(HubTrouble, Option<i32>);

static REPORTER: OnceLock<Reporter> = OnceLock::new();

/// From now on this process's troubles go to `reporter` and are not printed.
/// The first one stays.
pub fn report_to(reporter: Reporter) {
    let _ = REPORTER.set(reporter);
}

/// Report a trouble. `words` are for a process that prints it.
#[allow(clippy::print_stderr)]
pub(crate) fn report(trouble: HubTrouble, errno: Option<i32>, words: &dyn fmt::Display) {
    #[cfg(test)]
    REPORTED.with_borrow_mut(|reported| reported.push((trouble, errno)));
    match REPORTER.get() {
        Some(reporter) => reporter(trouble, errno),
        None => eprintln!("[hub] {trouble}: {words}"),
    }
}

#[cfg(test)]
thread_local! {
    static REPORTED: std::cell::RefCell<Vec<(HubTrouble, Option<i32>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What this test's thread reported since it last asked.
#[cfg(test)]
pub(crate) fn take_reported() -> Vec<(HubTrouble, Option<i32>)> {
    REPORTED.take()
}
