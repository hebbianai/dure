//! Exact-host Settings reads and edits. Storing choices confers no
//! capability to use a kind in a start or a suggestion.

use dure_app::{DomainStoreErrorV1, WorkLevelEditV1, WorkLevelWriteV1};
use serde_json::{Value, json};

use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub(crate) const CAPABILITY: &str = "work_levels.v1";
pub(crate) const GET: &str = "work_levels.get";
pub(crate) const PUT: &str = "work_levels.put";

fn invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("request_invalid")
        .with_message("Check the request to read or edit the work choices.")
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    if let DomainStoreErrorV1::InvalidRecord { reason, .. } = error {
        return invalid().with_message(&reason);
    }
    BackendDispatchError::terminal("backend_operation_failed")
        .with_message("Dure couldn't read or save the work choices on this computer.")
}

pub(crate) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|cap| cap == CAPABILITY)
    {
        return Err(BackendDispatchError::terminal(
            "backend_capability_required",
        ));
    }
    let (document, conflict) = match request.operation.as_str() {
        GET if request.body == json!({"schemaVersion":1}) => (
            state.store.work_levels(None).await.map_err(store_error)?,
            false,
        ),
        PUT => {
            let edit: WorkLevelEditV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| invalid())?;
            match state
                .store
                .edit_work_level(&edit)
                .await
                .map_err(store_error)?
            {
                WorkLevelWriteV1::Saved(document) => {
                    if document.revision != edit.expected_revision {
                        state.start_queue.tracker.clear_probe_caches();
                        state.start_queue.wake.notify_one();
                    }
                    (document, false)
                }
                WorkLevelWriteV1::Conflict(current) => (current, true),
            }
        }
        _ => return Err(invalid()),
    };
    Ok(json!({"schemaVersion":1,"document":document,"conflict":conflict}))
}
