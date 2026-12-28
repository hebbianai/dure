use super::*;

#[test]
fn only_a_matching_status_and_tag_can_report_success_or_absence() {
    for (code, frame) in [
        (Some(0), &[][..]),
        (Some(0), &[99]),
        (Some(99), &[99]),
        (Some(11), &[11, 0xff]),
        (Some(0), &[10]),
        (Some(10), &[0]),
        (Some(10), &[10, 42]),
        (Some(10), &[]),
        (Some(11), &[10]),
        (None, &[0]),
    ] {
        for operation in [Operation::Read, Operation::Write(1), Operation::Delete] {
            assert!(
                matches!(operation.reply(code, frame), Err(Error::NoDefaultStore)),
                "{code:?} {frame:?}"
            );
        }
    }
    assert!(Operation::Read.reply(Some(0), &[0]).unwrap().is_empty());
    assert_eq!(
        Operation::Read.reply(Some(0), &[0, 10, 11]).unwrap(),
        [10, 11]
    );
    assert!(matches!(
        Operation::Read.reply(Some(10), &[10]),
        Err(Error::NoEntry)
    ));
    assert!(matches!(
        Operation::Read.reply(Some(11), &[11, b'x']),
        Err(Error::PlatformFailure(_))
    ));
    assert!(Operation::Delete.reply(Some(0), &[0, 1]).is_err());
}

#[test]
fn oversized_frames_are_rejected_instead_of_truncated() {
    for limit in [MAX_VALUE_BYTES + 1, MAX_VALUE_BYTES + MAX_HEADER_BYTES] {
        let frame = vec![1; limit + 2];
        assert_eq!(read_frame(&frame[..limit], limit).unwrap().len(), limit);
        let mut input = frame.as_slice();
        assert_eq!(
            read_frame(&mut input, limit).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(input.len(), 1);
    }
}

#[test]
fn secret_service_can_report_a_direct_fdo_disconnect() {
    // Like secret_service::Error::ZbusFdo, this wrapper exposes the FDO error as its source.
    let failure = |error| Error::PlatformFailure(Box::new(Error::PlatformFailure(Box::new(error))));
    assert!(disconnected(&failure(zbus::fdo::Error::Disconnected(
        String::new()
    ))));
    assert!(!disconnected(&failure(zbus::fdo::Error::TimedOut(
        String::new()
    ))));
    assert!(!disconnected(&failure(zbus::fdo::Error::AccessDenied(
        String::new()
    ))));
}

#[test]
fn ignored_worker_returns_to_the_harness_unless_explicitly_started() {
    for mode in ["--ignored", "--include-ignored"] {
        let output = Command::new("/proc/self/exe")
            .args([mode, "--exact", "keystore::linux::worker"])
            .env_remove("DURE_TEST_KEYRING_WORKER")
            .output()
            .unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

#[test]
fn the_peer_must_be_the_parent_with_the_same_effective_user() {
    // SAFETY: these calls take no arguments and return the caller's process credentials.
    let (pid, uid) = unsafe { (libc::getppid(), libc::geteuid()) };
    let parent = libc::ucred { pid, uid, gid: 0 };
    assert!(is_parent(parent.into()));
    assert!(!is_parent(
        libc::ucred {
            pid: pid + 1,
            ..parent
        }
        .into()
    ));
    assert!(!is_parent(
        libc::ucred {
            uid: uid ^ 1,
            ..parent
        }
        .into()
    ));
}

#[test]
fn worker_input_is_close_on_exec_and_only_the_request_times_out() {
    use std::os::fd::AsRawFd;
    let (client, input) = UnixStream::pair().unwrap();
    // SAFETY: input owns this descriptor throughout the test. Simulate inherited stdin.
    assert_eq!(
        unsafe { libc::fcntl(input.as_raw_fd(), libc::F_SETFD, 0) },
        0
    );
    let worker = request_socket(&input).unwrap();
    for socket in [&input, &worker] {
        // SAFETY: the socket remains open for the call.
        assert_eq!(
            unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) },
            libc::FD_CLOEXEC
        );
    }
    assert!(worker
        .read_timeout()
        .unwrap()
        .is_some_and(|timeout| timeout <= std::time::Duration::from_secs(10)));
    assert_eq!(client.read_timeout().unwrap(), None);
}

#[test]
fn failed_exchange_kills_and_reaps_the_worker() {
    use std::os::unix::process::ExitStatusExt;
    let child = Command::new("sleep").arg("2").spawn().unwrap();
    assert_eq!(reap(child, true).unwrap().signal(), Some(libc::SIGKILL));
}

#[test]
fn reply_ends_even_if_another_descriptor_is_still_open() {
    let (client, worker) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    let _also_open = worker.try_clone().unwrap();
    assert_eq!(write_reply(&worker, 0, b"value").unwrap(), 0);
    assert_eq!(&**read_frame(&client, 6).unwrap(), b"\0value");
}

#[test]
fn only_the_single_private_argument_selects_the_keyring_worker() {
    let selects = |args: &[&str]| is_worker_invocation(args.iter().map(std::ffi::OsString::from));
    assert!(selects(&["--dure-keyring"]));
    assert!(!selects(&[]));
    assert!(!selects(&["--other"]));
    assert!(!selects(&["--dure-keyring", "extra"]));
}
