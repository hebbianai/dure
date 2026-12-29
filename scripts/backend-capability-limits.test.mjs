import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  MAX_ACCEPTED_BACKEND_CAPABILITIES_V1,
  MAX_ADVERTISED_BACKEND_CAPABILITIES_V1,
} from "../cli/lib/backend-capabilities.mjs";
import {
  MAX_BACKEND_PROFILES_READ_BYTES,
  MAX_BACKEND_PROFILES_WRITE_BYTES,
} from "../cli/lib/backend-profiles.mjs";
import {
  capabilitiesForPlatform,
  parseBuildIdentityManifest,
} from "../cli/lib/control-plane-contract.mjs";
import {
  OLDER_READER_LIMITS,
  OLDER_READER_NOTICES,
  olderReaderNotices,
} from "../cli/lib/older-readers.mjs";
import { releaseCompatibilityNotes } from "./lib/release-notes.mjs";

// The support rule (CONTRIBUTING.md, "Backend capabilities"):
// 1. A build advertises only what the oldest reader still in use accepts.
//    Clients and backends update independently, and a reader refuses a
//    capability list or profile catalog larger than its own limit.
// 2. A new subsystem takes one capability and negotiates its features inside
//    its own contract, as phone_hub.v1 does and the planned team.v1 will.
//
// Readers since v0.2.94 (#1289, slice 1, published 2026-12-07) accept 1024
// capabilities and a 1 MiB profile catalog. Since slice 2, a week after
// v0.2.94 was released, builds advertised up to 256 and wrote up to 1 MiB.
// Two byte-bounded readers in released versions before the 64 KiB / 256 KiB
// raise (through at least v0.3.98) kept 16 KiB limits: the desktop app's
// `install.json` reader (`dure_cli_install.rs`, which fills at ~365 realistic
// names) and the CLI's `projects.resolve` / `projects.register` reader
// (`client-project-backend.mjs`). Builds therefore advertise up to 352 until
// at least 7 days after the first release whose readers allow 64 KiB
// (`install.json`) and the normal 256 KiB transport response limit; then the
// step to 512 names the last release before that fix (at least v0.3.98) as
// the oldest release whose byte-bounded readers break. Readers of v0.2.93 and older
// accept 128 names and 64 KiB catalogs, so they already refuse a backend that
// lists more than 128, a catalog that stores such a profile, and any catalog
// over 64 KiB (about 12 profiles at 126 capabilities each). The release notes
// and `dure doctor` tell people who still run one to restart or update it
// (cli/lib/older-readers.mjs).
// Raising a limit again is the same staged change: readers learn the larger
// limit first, the raise waits at least 7 days after the first release that
// has it, needs the lead's go-ahead, and its pull request names the oldest
// release that still breaks.
const ADVERTISED_CAPABILITIES = 352;
const OLDEST_READER_CAPABILITIES = 1024;
const OLDEST_READER_CATALOG_BYTES = 1024 * 1024;
// Free slots kept so features can still land while the next raise waits.
const RESERVED_CAPABILITY_SLOTS = 16;

describe("backend capability limits", () => {
  it("keeps free capability slots under the advertised limit", () => {
    // The platform whose build lists the most, whichever this test runs on.
    const identity = parseBuildIdentityManifest(
      JSON.parse(
        readFileSync(new URL("../cli/lib/control-plane-build-identity.json", import.meta.url), "utf8"),
      ),
    );
    const used = Math.max(
      ...["linux", "darwin", "win32"].map(
        (platform) => capabilitiesForPlatform(identity, platform).length,
      ),
    );
    const free = MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 - used;
    expect(
      free,
      `the control-plane manifest lists ${used} of ${MAX_ADVERTISED_BACKEND_CAPABILITIES_V1} capabilities, ` +
        `leaving fewer than ${RESERVED_CAPABILITY_SLOTS} free. Negotiate the new feature inside an ` +
        "existing capability or its subsystem's own contract (CONTRIBUTING.md, \"Backend " +
        "capabilities\"), or raise the advertised limit as a staged change (#1289).",
    ).toBeGreaterThanOrEqual(RESERVED_CAPABILITY_SLOTS);
  });

  it("tells people who still run a reader older than 0.2.94 to restart or update it", () => {
    // Past a pre-0.2.94 reader's limit, the first release says so in its notes
    // and `dure doctor` says the same next to each older reader (#1813).
    const past = {
      advertisedCapabilities: OLDER_READER_LIMITS.capabilities + 1,
      profileCatalogBytes: OLDER_READER_LIMITS.profileCatalogBytes + 1,
    };
    const release = releaseCompatibilityNotes(
      { contains: () => true, advertisedCapabilities: () => past.advertisedCapabilities },
      [],
    );
    for (const notice of Object.values(OLDER_READER_NOTICES)) {
      expect(notice).toMatch(/until it is restarted or updated\.$/);
      expect(release).toContain(notice);
      expect(olderReaderNotices(past)).toContain(notice);
    }
    expect(
      olderReaderNotices({
        advertisedCapabilities: OLDER_READER_LIMITS.capabilities,
        profileCatalogBytes: OLDER_READER_LIMITS.profileCatalogBytes,
      }),
    ).toEqual([]);
  });

  it("advertises the limit the support rule names", () => {
    // Changing it is a staged compatibility change (see above), never a way
    // to make room for one feature.
    expect(MAX_ADVERTISED_BACKEND_CAPABILITIES_V1).toBe(ADVERTISED_CAPABILITIES);
  });

  it("advertises and writes no more than the oldest reader in use accepts", () => {
    expect(MAX_ADVERTISED_BACKEND_CAPABILITIES_V1).toBeLessThanOrEqual(
      OLDEST_READER_CAPABILITIES,
    );
    expect(MAX_BACKEND_PROFILES_WRITE_BYTES).toBeLessThanOrEqual(
      OLDEST_READER_CATALOG_BYTES,
    );
  });

  it("accepts every list and catalog a build may advertise or write", () => {
    expect(MAX_ADVERTISED_BACKEND_CAPABILITIES_V1).toBeLessThanOrEqual(
      MAX_ACCEPTED_BACKEND_CAPABILITIES_V1,
    );
    expect(MAX_BACKEND_PROFILES_WRITE_BYTES).toBeLessThanOrEqual(
      MAX_BACKEND_PROFILES_READ_BYTES,
    );
  });
});
