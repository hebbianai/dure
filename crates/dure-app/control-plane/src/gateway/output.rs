use tokio::time::Duration;

const GATEWAY_OUTPUT_POLL_INTERVAL: Duration = Duration::from_millis(100);

fn is_pipe_or_socket(fd: std::os::fd::RawFd) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return false;
    }
    let mode = unsafe { stat.assume_init().st_mode } & libc::S_IFMT;
    mode == libc::S_IFIFO || mode == libc::S_IFSOCK
}

fn output_reader_gone(fd: std::os::fd::RawFd) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    let polled = unsafe { libc::poll(&mut pfd, 1, 0) };
    polled > 0 && (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0
}

/// Resolves once `fd` (a pipe or Unix socket whose reader is the gateway's
/// caller, such as `sshd`) has no reader left. Never resolves for other file
/// descriptors such as regular files or `/dev/null`.
pub(crate) async fn output_peer_closed(fd: std::os::fd::RawFd) {
    if !is_pipe_or_socket(fd) {
        std::future::pending::<()>().await;
        return;
    }
    let mut interval = tokio::time::interval(GATEWAY_OUTPUT_POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if output_reader_gone(fd) {
            return;
        }
    }
}
