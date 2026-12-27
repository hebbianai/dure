//! Read-only evidence for an exact local Host that no longer owns a socket of
//! its endpoint.

use std::path::Path;

use crate::held_process::{SocketsAt, sockets_at};
use crate::{
    EndpointKind, LocalProcessGenerationStatus, SessionDescriptor, probe_local_process_generation,
};

/// A failed handshake alone cannot authorize replacement. Prove, between two
/// observations of the same live process generation, a complete census of
/// the Host's sockets in which none is named by the session's endpoint:
/// neither the one it listens on nor a connection that one accepted, which
/// keeps the name. The Host has sockets that reach no session, as when it
/// serves or asks the process sampler, and those are not the endpoint's. A
/// socket that cannot be read, open files that changed while they were read,
/// an incomplete census or an unsupported platform preserves the source.
/// This is not a probe of provider activity.
#[must_use]
pub fn local_host_socket_owner_absent(session: &SessionDescriptor) -> bool {
    session.endpoint.kind == EndpointKind::UnixSocket
        && socket_owner_absent(
            || probe_local_process_generation(&session.host_process).ok(),
            || {
                let endpoint = Path::new(&session.endpoint.address);
                sockets_at(session.host_process.process_id, endpoint)
                    .ok()
                    .and_then(owns_endpoint_socket)
            },
        )
}

fn socket_owner_absent(
    mut generation: impl FnMut() -> Option<LocalProcessGenerationStatus>,
    census: impl FnOnce() -> Option<bool>,
) -> bool {
    generation() == Some(LocalProcessGenerationStatus::Live)
        && census() == Some(false)
        && generation() == Some(LocalProcessGenerationStatus::Live)
}

/// Whether the census found a socket of the endpoint. None when one it could
/// not read may be that socket.
fn owns_endpoint_socket(sockets: SocketsAt) -> Option<bool> {
    if sockets.named {
        Some(true)
    } else if sockets.unread {
        None
    } else {
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_that_cannot_be_read_may_be_the_endpoints() {
        let sockets = |named, unread| SocketsAt {
            listens: false,
            named,
            unread,
        };
        assert_eq!(owns_endpoint_socket(sockets(false, false)), Some(false));
        assert_eq!(owns_endpoint_socket(sockets(false, true)), None);
        for unread in [false, true] {
            assert_eq!(owns_endpoint_socket(sockets(true, unread)), Some(true));
        }
    }

    #[test]
    fn only_a_complete_socket_free_live_generation_is_admitted() {
        for sockets in [None, Some(true), Some(false)] {
            for before in [
                None,
                Some(LocalProcessGenerationStatus::Absent),
                Some(LocalProcessGenerationStatus::Live),
            ] {
                for after in [
                    None,
                    Some(LocalProcessGenerationStatus::Absent),
                    Some(LocalProcessGenerationStatus::Live),
                ] {
                    let mut states = [before, after].into_iter();
                    assert_eq!(
                        socket_owner_absent(|| states.next().flatten(), || sockets),
                        sockets == Some(false)
                            && before == Some(LocalProcessGenerationStatus::Live)
                            && after == before,
                    );
                }
            }
        }
    }
}
