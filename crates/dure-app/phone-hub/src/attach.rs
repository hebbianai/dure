//! An `Attach` request: the phone's connection becomes the terminal stream of
//! one box's Hmux sessions.
//!
//! This desktop's own box is served by a local `hmux mobile-gateway` process;
//! a remote host is reached over SSH. Either way the frames are copied
//! through as they are, observed only for the terminal width
//! ([`super::terminal_width`]). A box this hub does not know gets nothing.

use super::listener::TlsConnection;
use super::server::{GatewayProcess, ServedHub};
use super::terminal_width::{self, ConnectionObserver, Direction};
use std::process::Stdio;
use std::sync::Arc;

/// Serve the terminal stream of `box_id` until either side closes.
pub(super) fn serve(tls: TlsConnection, hub: &ServedHub<'_>, writable: bool, box_id: &str) {
    if let Some(gateway) = hub.gateway.filter(|gateway| gateway.box_id == box_id) {
        let observer = hub
            .terminal_widths
            .map(|widths| widths.connect(terminal_width::Route::local()));
        serve_gateway(tls, gateway, writable, observer);
    } else if let Some(host) = hub.source.remote_host(box_id) {
        match hub.source.remote_gateway(&host, writable) {
            Ok(config) => {
                let observer = hub
                    .terminal_widths
                    .map(|widths| widths.connect(terminal_width::Route::remote(host.id.clone())));
                serve_remote_gateway(tls, config, observer);
            }
            Err(error) => eprintln!("[hub] Could not open the remote Hmux gateway: {error}"),
        }
    }
}

fn serve_remote_gateway(
    tls: TlsConnection,
    config: hmux_ssh_transport::SshExecConfig,
    observer: Option<Arc<ConnectionObserver>>,
) {
    use hmux_client::transport::{
        DEFAULT_MAX_FRAME_BYTES, FrameWriter as _, TransportInterrupt as _,
    };

    let Ok((mut reader, mut writer, interrupt)) = dure_hub_protocol::tls::split(tls) else {
        return;
    };
    let Ok(mut ssh) = hmux_ssh_transport::SshExecDialer::open_halves(config) else {
        return;
    };
    std::thread::scope(|scope| {
        let ssh_interrupt = Arc::clone(&ssh.interrupt);
        let upstream_observer = observer.clone();
        let upstream = scope.spawn(move || {
            while let Ok(Some(frame)) = read_hmux_frame(&mut reader, DEFAULT_MAX_FRAME_BYTES) {
                if let Some(observer) = &upstream_observer {
                    observer.observe(Direction::Upstream, &frame);
                }
                if ssh.writer.write_frame(&frame).is_err() {
                    break;
                }
            }
            if let Some(observer) = &upstream_observer {
                observer.close();
            }
        });
        let _ = terminal_width::copy_observed(
            &mut ssh.reader,
            &mut writer,
            observer.as_deref(),
            Direction::Downstream,
        );
        interrupt.interrupt();
        ssh_interrupt.interrupt();
        let _ = upstream.join();
    });
}

fn read_hmux_frame(
    reader: &mut impl std::io::Read,
    maximum: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut prefix = [0_u8; 4];
    if reader.read(&mut prefix[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut prefix[1..])?;
    let length = u32::from_be_bytes(prefix) as usize;
    if length > maximum {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Hmux frame exceeds the protocol limit",
        ));
    }
    let mut frame = Vec::with_capacity(4 + length);
    frame.extend_from_slice(&prefix);
    frame.resize(4 + length, 0);
    reader.read_exact(&mut frame[4..])?;
    Ok(Some(frame))
}

fn serve_gateway(
    tls: TlsConnection,
    gateway: &GatewayProcess,
    writable: bool,
    observer: Option<Arc<ConnectionObserver>>,
) {
    if let Some(Err(detail)) = gateway.verify.as_ref().map(|check| check()) {
        eprintln!("[hub] Did not start hmux mobile-gateway: {detail}");
        return;
    }
    let Ok((mut reader, mut writer, interrupt)) = dure_hub_protocol::tls::split(tls) else {
        return;
    };
    // The discovery root is the explicit flag. No inherited override names
    // another root or binary: the gateway serves the box the host chose.
    let mut child = match std::process::Command::new(&gateway.binary)
        .env_remove("DURE_HMUX_BIN")
        .env_remove("HMUX_DISCOVERY_ROOT")
        .env_remove("HMUX_CLI")
        .arg("--discovery-root")
        .arg(&gateway.discovery_root)
        .arg("mobile-gateway")
        .arg("--role")
        .arg(if writable { "controller" } else { "observer" })
        .env("SSH_ORIGINAL_COMMAND", "dure-hub")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("[hub] Could not start hmux mobile-gateway: {error}");
            return;
        }
    };
    let (Some(mut input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };

    std::thread::scope(|scope| {
        let upstream_observer = observer.clone();
        let upstream = scope.spawn(move || {
            terminal_width::copy_observed(
                &mut reader,
                &mut input,
                upstream_observer.as_deref(),
                Direction::Upstream,
            )
        });
        let _ = terminal_width::copy_observed(
            &mut output,
            &mut writer,
            observer.as_deref(),
            Direction::Downstream,
        );
        interrupt.interrupt();
        let _ = child.kill();
        let _ = upstream.join();
    });
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_gateway_frame_boundary_is_preserved_and_bounded() {
        let mut encoded = 3_u32.to_be_bytes().to_vec();
        encoded.extend_from_slice(b"abc");
        assert_eq!(
            read_hmux_frame(&mut encoded.as_slice(), 3).unwrap(),
            Some(encoded)
        );

        let error = read_hmux_frame(&mut 4_u32.to_be_bytes().as_slice(), 3).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(read_hmux_frame(&mut [].as_slice(), 3).unwrap(), None);
    }
}
