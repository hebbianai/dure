import { comparePackageVersions } from "./package-version.mjs";

// What a Dure reader older than 0.2.94 can't read, and what to tell the
// people who still run one (#1289, #1813). Readers since 0.2.94 accept 1024
// backend capabilities and a 1 MiB profile catalog; older ones accept 128
// capabilities and a 64 KiB catalog and refuse the whole answer or catalog
// past that. Such a reader is an agent session's orchestration server (and
// the CLI it pins) or an app. The first release that passes a limit says so
// in its notes (scripts/lib/release-notes.mjs), and `dure doctor` says the
// same next to each older reader it finds on this computer.

const OLDER_READER_RELEASE = "0.2.94";

export const OLDER_READER_LIMITS = Object.freeze({
  capabilities: 128,
  profileCatalogBytes: 64 * 1024,
});

export const OLDER_READER_NOTICES = Object.freeze({
  capabilities:
    "An agent session or app older than 0.2.94 stops reaching this backend " +
    "until it is restarted or updated.",
  profileCatalog:
    "An agent session or app older than 0.2.94 on a computer with many backend " +
    "profiles stops reading them until it is restarted or updated.",
});

/** Whether a reader of `version` (build metadata allowed) predates 0.2.94;
 * false when the version can't be read. */
export function isOlderReader(version) {
  return comparePackageVersions(version, OLDER_READER_RELEASE) < 0;
}

/** The notices for an older reader on a computer whose backend lists
 * `advertisedCapabilities` and whose profile catalog holds
 * `profileCatalogBytes`; a value that is not a number passes no limit. */
export function olderReaderNotices({ advertisedCapabilities, profileCatalogBytes }) {
  return [
    ...(advertisedCapabilities > OLDER_READER_LIMITS.capabilities
      ? [OLDER_READER_NOTICES.capabilities]
      : []),
    ...(profileCatalogBytes > OLDER_READER_LIMITS.profileCatalogBytes
      ? [OLDER_READER_NOTICES.profileCatalog]
      : []),
  ];
}
