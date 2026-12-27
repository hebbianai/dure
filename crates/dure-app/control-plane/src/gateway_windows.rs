//! Nobody reaches a backend on Windows from another computer yet.

use crate::{ControlPlaneError, GatewayOptions};

pub async fn gateway(_options: GatewayOptions) -> Result<(), ControlPlaneError> {
    Err(ControlPlaneError::Invalid(
        "Dure on Windows can't be reached from another computer yet",
    ))
}
