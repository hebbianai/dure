// Reads a file only this user may change, such as the local backend's descriptor
// or a backend profile catalog, through one verified open descriptor.
import { closeSync, constants as fsConstants, fstatSync, openSync } from "node:fs";
import { readVerifiedDescriptorText } from "./fd-verified-read.mjs";
import { LocalBackendError } from "./local-backend-error.mjs";

function fail(code, options) {
  throw new LocalBackendError(code, options);
}

// The backend and this CLI publish an owner file whole: a new file renamed over
// the old one, or linked into place before its temporary name is removed. Either
// changes the file's ctime, so a read that overlaps it fails the identity
// re-check although every file it could see is whole, as when a backend this
// CLI just restarted publishes its descriptor. The path is opened and checked
// again, and a change during every attempt is still refused.
const OWNER_FILE_READ_ATTEMPTS = 3;
const ownerFileChanged = Symbol("owner file changed while it was read");

export function readOwnerFile(path, maximum) {
  for (let attempt = 1; ; attempt += 1) {
    const text = readOwnerFileOnce(path, maximum);
    if (text !== ownerFileChanged) return text;
    if (attempt === OWNER_FILE_READ_ATTEMPTS) {
      fail("local_backend_descriptor_changed");
    }
  }
}

function readOwnerFileOnce(path, maximum) {
  let descriptor;
  try {
    descriptor = openSync(
      path,
      fsConstants.O_RDONLY |
        (fsConstants.O_NOFOLLOW ?? 0) |
        (fsConstants.O_CLOEXEC ?? 0),
    );
    const stat = fstatSync(descriptor, { bigint: true });
    if (
      !stat.isFile() ||
      stat.size < 1n ||
      stat.size > BigInt(maximum) ||
      (stat.mode & 0o077n) !== 0n ||
      (typeof process.getuid === "function" &&
        stat.uid !== BigInt(process.getuid()))
    ) {
      fail("local_backend_descriptor_unsafe");
    }
    return readVerifiedDescriptorText(descriptor, stat) ?? ownerFileChanged;
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    if (error?.code === "ENOENT") return null;
    fail("local_backend_descriptor_unavailable", { cause: error });
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
  }
}
