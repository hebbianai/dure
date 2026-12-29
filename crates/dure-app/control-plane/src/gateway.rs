//! The bytes between a client that starts this process and this computer's
//! backend: a client on another computer through its `ssh`, and on Windows
//! Dure's own command line.

use tokio::io::{AsyncRead, AsyncWrite};

use crate::{ControlPlaneError, GatewayOptions, valid_generation};
use relay::relay_gateway_watching;

#[cfg(unix)]
mod output;
#[cfg(unix)]
#[path = "gateway/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "gateway/windows.rs"]
mod platform;
mod relay;

async fn gateway_with_io<R, W, F>(
    options: GatewayOptions,
    input: R,
    output: W,
    output_closed: F,
) -> Result<(), ControlPlaneError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: std::future::Future<Output = ()>,
{
    if !valid_generation(&options.expected_generation) {
        return Err(ControlPlaneError::Invalid(
            "gateway endpoint identity is invalid",
        ));
    }
    let stream = platform::open(&options).await?;
    relay_gateway_watching(stream, input, output, output_closed).await
}

pub async fn gateway(options: GatewayOptions) -> Result<(), ControlPlaneError> {
    gateway_with_io(
        options,
        tokio::io::stdin(),
        tokio::io::stdout(),
        platform::output_closed(),
    )
    .await
}
