//! Whether a session that recorded no exit has ended all the same.

use crate::{LocalProcessGenerationStatus, SessionDescriptor, probe_local_process_generation};

/// Whether the OS proves this session's Host and provider gone: the exact
/// generation of each has left the process table.
///
/// A Host that dies without recording an exit, as every Host does when its
/// computer restarts, leaves a ready manifest that answers no probe. Once
/// both of its processes are proven gone, that session has ended. Anything
/// less proves nothing: a Host that can't be reached is no proof that its
/// processes exited, and a generation that can't be read is not called gone.
#[must_use]
pub fn local_session_processes_gone(session: &SessionDescriptor) -> bool {
    [&session.host_process, &session.provider_process]
        .into_iter()
        .all(|process| {
            matches!(
                probe_local_process_generation(process),
                Ok(LocalProcessGenerationStatus::Absent)
            )
        })
}
