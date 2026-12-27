"""Transfer one account-wide build lock to a finite command, without a daemon.

One native build runs at a time per account. `--slots N`, which
scripts/lib/native-build-slot.mjs passes on a host that runs nothing but one
build, lets that many of its independent builds run side by side; each takes
one lock file.
"""

import errno
import fcntl
import os
import re
import stat
import sys
import time

MAX_SLOTS = 8
USAGE = "usage: native-build-slot.py <root> [--slots N] -- <command> [args...]"
WAITING = "Waiting for the native build slot; running builds are not interrupted."
ACQUIRED = "Native build slot acquired."


def require_private(metadata, kind):
    if metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
        raise ValueError(f"native build slot {kind} must be owner-only")


def slot_count(value):
    if not re.fullmatch(r"[1-9][0-9]*", value) or int(value) > MAX_SLOTS:
        raise ValueError(f"--slots must be a whole number from 1 to {MAX_SLOTS}")
    return int(value)


def lock_name(index):
    # The first slot keeps the file every earlier build locks.
    return "build.lock" if index == 0 else f"build-{index + 1}.lock"


def open_lock(directory, name):
    flags = os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK
    try:
        # Elect one creator. Concurrent nonexclusive O_CREAT calls can
        # fail with ENOENT on macOS even though the directory still exists.
        descriptor = os.open(name, flags | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=directory)
    except FileExistsError:
        descriptor = os.open(name, flags, dir_fd=directory)
    try:
        metadata = os.fstat(descriptor)
        require_private(metadata, "file")
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
            raise ValueError("native build slot must be a regular file with one link")
    except BaseException:
        os.close(descriptor)
        raise
    return descriptor


def try_lock(descriptor):
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except OSError as error:
        if error.errno not in (errno.EAGAIN, errno.EACCES):
            raise
        return False


def acquire(root, count=1):
    if not os.path.isabs(root):
        raise ValueError("native build slot root must be absolute")
    os.makedirs(root, mode=0o700, exist_ok=True)
    directory = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    descriptors = []
    held = None
    try:
        directory_metadata = os.fstat(directory)
        require_private(directory_metadata, "directory")
        for index in range(count):
            descriptors.append((lock_name(index), open_lock(directory, lock_name(index))))
        held = next((slot for slot in descriptors if try_lock(slot[1])), None)
        if held is None:
            print(WAITING, file=sys.stderr, flush=True)
            if count == 1:
                fcntl.flock(descriptors[0][1], fcntl.LOCK_EX)
                held = descriptors[0]
            while held is None:
                # flock cannot wait for the first of several files; a short
                # poll does, and costs nothing next to a build.
                time.sleep(0.25)
                held = next((slot for slot in descriptors if try_lock(slot[1])), None)
            print(ACQUIRED, file=sys.stderr, flush=True)
        name, descriptor = held
        metadata = os.fstat(descriptor)
        current = os.stat(name, dir_fd=directory, follow_symlinks=False)
        current_directory = os.stat(root, follow_symlinks=False)
        if (
            (current.st_dev, current.st_ino) != (metadata.st_dev, metadata.st_ino)
            or (current_directory.st_dev, current_directory.st_ino)
            != (directory_metadata.st_dev, directory_metadata.st_ino)
        ):
            raise ValueError("native build slot identity changed while waiting")
        # Keep the same inode forever. Unlinking it would let new callers lock
        # another file while existing waiters still refer to this one.
        os.set_inheritable(descriptor, True)
        return descriptor
    except BaseException:
        held = None
        raise
    finally:
        for _, other in descriptors:
            if held is None or other != held[1]:
                os.close(other)
        os.close(directory)


def main(arguments):
    root, rest = (arguments[0], arguments[1:]) if arguments else (None, [])
    count = 1
    if rest[:1] == ["--slots"] and len(rest) >= 2:
        count = slot_count(rest[1])
        rest = rest[2:]
    if root is None or len(rest) < 2 or rest[0] != "--":
        raise ValueError(USAGE)
    descriptor = acquire(root, count)
    try:
        # exec retains the lock in the actual command. A dead Node launcher
        # cannot release admission while its compiler is still running.
        os.execvpe(rest[1], rest[1:], os.environ)
    finally:
        os.close(descriptor)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except KeyboardInterrupt:
        print("Native build cancelled.", file=sys.stderr)
        sys.exit(130)
    except (OSError, ValueError) as error:
        print(f"Native build was not started: {error}", file=sys.stderr)
        sys.exit(1)
