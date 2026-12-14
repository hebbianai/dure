import { describe, expect, it } from "vitest";
import {
  MAX_ACCEPTED_BACKEND_CAPABILITIES_V1,
  MAX_ADVERTISED_BACKEND_CAPABILITIES_V1,
} from "../cli/lib/backend-capabilities.mjs";
import {
  MAX_BACKEND_PROFILES_READ_BYTES,
  MAX_BACKEND_PROFILES_WRITE_BYTES,
} from "../cli/lib/backend-profiles.mjs";
import { CONTROL_PLANE_CAPABILITIES } from "../cli/lib/control-plane-contract.mjs";
import { PRE_0_2_94_READER_CAPABILITIES } from "./lib/release-notes.mjs";

// The support rule (CONTRIBUTING.md, "Backend capabilities"):
// 1. A build advertises only what the oldest reader still in use accepts.
//    Clients and backends update independently, and a reader refuses a
//    capability list or profile catalog larger than its own limit.
// 2. A new subsystem takes one capability and negotiates its features inside
//    its own contract, as phone_hub.v1 does and the planned team.v1 will.
//
// Readers since v0.2.94 (#1289, slice 1) accept 1024 capabilities and a 1 MiB
// profile catalog. Since slice 2, a week after v0.2.94 was released, builds
// advertise up to 256 and write up to 1 MiB. Readers of v0.2.93 and older
// accept 128 and 64 KiB, so they refuse a backend that lists more than 128, a
// catalog that stores such a profile, and any catalog over 64 KiB (about 12
// profiles at 126 capabilities each). Release notes tell people who still run
// one to restart or update it (scripts/lib/release-notes.mjs).
// Raising a limit again is the same staged change: readers learn the larger
// limit first, the raise waits at least 7 days after the first release that
// has it, needs the lead's go-ahead, and its pull request names the oldest
// release that still breaks.
const ADVERTISED_CAPABILITIES = 256;
const OLDEST_READER_CAPABILITIES = 1024;
const OLDEST_READER_CATALOG_BYTES = 1024 * 1024;
// Free slots kept so features can still land while the next raise waits.
const RESERVED_CAPABILITY_SLOTS = 16;

describe("backend capability limits", () => {
  it("keeps free capability slots under the advertised limit", () => {
    const used = CONTROL_PLANE_CAPABILITIES.length;
    const free = MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 - used;
    expect(
      free,
      `the control-plane manifest lists ${used} of ${MAX_ADVERTISED_BACKEND_CAPABILITIES_V1} capabilities, ` +
        `leaving fewer than ${RESERVED_CAPABILITY_SLOTS} free. Negotiate the new feature inside an ` +
        "existing capability or its subsystem's own contract (CONTRIBUTING.md, \"Backend " +
        "capabilities\"), or raise the advertised limit as a staged change (#1289).",
    ).toBeGreaterThanOrEqual(RESERVED_CAPABILITY_SLOTS);
  });

  it("lists no more than readers before 0.2.94 accept until dure doctor names their fix", () => {
    // The release notes are ready: the first release that lists more says
    // "An agent session or app older than 0.2.94 stops reaching this backend
    // until it is restarted or updated." `dure doctor`'s line for such a reader
    // must name the same fix before that release (#1813); then check that line
    // here instead.
    expect(
      CONTROL_PLANE_CAPABILITIES.length,
      `the control-plane manifest lists ${CONTROL_PLANE_CAPABILITIES.length} capabilities. Readers ` +
        `older than 0.2.94 accept ${PRE_0_2_94_READER_CAPABILITIES}, and \`dure doctor\` does not yet ` +
        "tell people who still run one to restart or update it (#1813).",
    ).toBeLessThanOrEqual(PRE_0_2_94_READER_CAPABILITIES);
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
