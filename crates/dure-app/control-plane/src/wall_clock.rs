use crate::ControlPlaneError;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now_ms() -> Result<i64, ControlPlaneError> {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ControlPlaneError::Invalid("system clock is before the Unix epoch"))?
        .as_millis();
    i64::try_from(value).map_err(|_| ControlPlaneError::Invalid("system clock is out of range"))
}
