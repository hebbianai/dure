// Compile provider_extension and private_record with their unit tests in a
// separate test program so the library tests stay within memory limits (#3323).
pub(crate) use dure_control_plane::ControlPlaneError;

pub(crate) fn now_ms() -> Result<i64, ControlPlaneError> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ControlPlaneError::ClockUnavailable)?;
    i64::try_from(duration.as_millis()).map_err(|_| ControlPlaneError::ClockUnavailable)
}

#[allow(dead_code, reason = "only the script writer is used on Windows")]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

#[allow(
    dead_code,
    reason = "the library uses the remaining private_record helpers"
)]
#[path = "provider_extension/private_record.rs"]
mod private_record;

#[allow(dead_code, reason = "workflow fixtures use the remaining test helpers")]
#[path = "provider_extension/provider_extension.rs"]
mod provider_extension;
