//! What goes wrong in the hub's library (`dure_phone_hub`), in the backend's
//! log. The app uses the library too, so it knows nothing of this log.

use dure_phone_hub::trouble::{self, HubTrouble, ListStep, TerminalStep};

use crate::backend_log::event::{
    Count, Event, FileStep, OwnFile, PhoneTerminalStep, Reason, SystemCode, TeamStep,
    open_files_low, own_file_failed, phone_frame_not_sent, phone_notice_sent_plain,
    phone_terminal_failed, phone_terminal_replies_set_aside, team_store_failed,
    team_store_recovered,
};
use crate::backend_log::record_once_open;

/// From now on, for all of this process. Also what comes before the log is
/// open is in it.
pub(crate) fn record_library_troubles() {
    trouble::report_to(|trouble, errno| record_once_open(event_of(trouble, errno)));
}

fn event_of(trouble: HubTrouble, errno: Option<i32>) -> Event {
    let errno = errno.map(SystemCode);
    match trouble {
        HubTrouble::Terminal(step) => {
            let (step, why) = match step {
                TerminalStep::OtherHost(why) => (PhoneTerminalStep::OtherHost, why),
                TerminalStep::Verify => (PhoneTerminalStep::Verify, None),
                TerminalStep::Capabilities => (PhoneTerminalStep::Capabilities, None),
                TerminalStep::Start => (PhoneTerminalStep::Start, None),
            };
            phone_terminal_failed(step, why.and_then(Reason::of), errno)
        }
        HubTrouble::PairedPhones(step) => {
            let step = match step {
                ListStep::Read => FileStep::Read,
                ListStep::Write => FileStep::Write,
            };
            own_file_failed(OwnFile::PairedPhones, step, errno)
        }
        HubTrouble::KeptHostKey => own_file_failed(OwnFile::KeptHostKeys, FileStep::Remove, errno),
        HubTrouble::FrameNotSent(what) => phone_frame_not_sent(Reason::of(what)),
        HubTrouble::OpenFilesLow { limit, needed } => {
            open_files_low(limit.map(Count), Count(needed), errno)
        }
        HubTrouble::TeamCallNotJudged => {
            team_store_failed(TeamStep::Admit, Reason::of("no_session_value"), errno)
        }
        HubTrouble::TeamStoreRecovered => team_store_recovered(),
        HubTrouble::NoticeSentPlain => phone_notice_sent_plain(),
        HubTrouble::TerminalRepliesSetAside => phone_terminal_replies_set_aside(),
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trouble_of_the_library_keeps_its_step_and_the_systems_number() {
        let full = event_of(
            HubTrouble::PairedPhones(ListStep::Write),
            Some(libc::ENOSPC),
        );
        assert_eq!(full.name(), "own_file_failed");
        assert_eq!(full.field("file"), Some(&"paired_phones".into()));
        assert_eq!(full.field("step"), Some(&"write".into()));
        assert_eq!(full.field("errno"), Some(&libc::ENOSPC.into()));

        let low = HubTrouble::OpenFilesLow {
            limit: Some(256),
            needed: 1500,
        };
        let low = event_of(low, None);
        assert_eq!(low.name(), "open_files_low");
        assert_eq!(low.field("limit"), Some(&256.into()));
        assert_eq!(low.field("needed"), Some(&1500.into()));

        let unreachable = TerminalStep::OtherHost(Some("unreachable"));
        let closed = event_of(HubTrouble::Terminal(unreachable), None);
        assert_eq!(closed.name(), "phone_terminal_failed");
        assert_eq!(closed.field("step"), Some(&"other_host".into()));
        assert_eq!(closed.field("reason"), Some(&"unreachable".into()));

        let large = event_of(HubTrouble::FrameNotSent("session_list"), None);
        assert_eq!(large.field("what"), Some(&"session_list".into()));

        let plain = event_of(HubTrouble::NoticeSentPlain, None);
        assert_eq!(plain.name(), "phone_notice_sent_plain");

        let aside = event_of(HubTrouble::TerminalRepliesSetAside, None);
        assert_eq!(aside.name(), "phone_terminal_replies_set_aside");
        assert_eq!(aside.field_count(), 0);
    }
}
