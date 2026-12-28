// Reads a file only this user may change, such as the local backend's descriptor
// or a backend profile catalog, through one verified open descriptor.
import { readVerifiedOwnerBytes } from "./fd-verified-read.mjs";
import { profileCatalogStaging } from "./profile-file-staging.mjs";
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

export function readOwnerFile(path, maximum, { platform = process.platform, intent = false, staging } = {}) {
  const prefix = intent ? "local_backend_replacement_intent_" : "local_backend_descriptor_";
  try {
    return readVerifiedOwnerBytes(path, maximum, {
      platform,
      staging: platform === "win32" && !intent ? staging ?? profileCatalogStaging(path) : undefined,
      attempts: intent ? 1 : OWNER_FILE_READ_ATTEMPTS,
      refuse: (reason) => fail(prefix + (reason === "too_large" ? "unsafe" : reason)),
    }).toString("utf8");
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    if (error?.code === "ENOENT") return null;
    fail(prefix + "unavailable", { cause: error });
  }
}
