use std::time::Duration;

use dure_app::CLIENT_OUTBOX_MAX_WAIT_MS_V1;

pub(crate) const REQUEST_IO_TIMEOUT: Duration = Duration::from_secs(2);
// Response deadlines bound client waiting. request_execution keeps admitted,
// durable effects alive so a disconnect cannot leave their journaled state
// half-applied. The larger budget still avoids needless retry traffic on a
// loaded machine (owner decision 2026-09-01).
pub(crate) const REQUEST_DEADLINE: Duration = Duration::from_secs(20);
pub(crate) const WORKFLOW_REQUEST_DEADLINE: Duration = Duration::from_secs(180);

/// How long a read may hold its request, beyond what an ordinary request
/// may: the longest wait it may ask for.
pub(crate) const OUTBOX_READ_WAIT: Duration = Duration::from_millis(CLIENT_OUTBOX_MAX_WAIT_MS_V1);

/// The longest response deadline `policy_for` can assign. A relay that
/// forwards requests without reading their operation must allow this long, or
/// it reports a failure for work the backend is still allowed to finish.
pub(super) fn longest_response_deadline(
    request_deadline: Duration,
    workflow_deadline: Duration,
) -> Duration {
    request_deadline.max(workflow_deadline)
}
