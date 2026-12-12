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

// The support rule (CONTRIBUTING.md, "Backend capabilities"):
// 1. A build advertises only what the oldest reader still in use accepts.
//    Clients and backends update independently, and a reader refuses a
//    capability list or profile catalog larger than its own limit.
// 2. A new subsystem takes one capability and negotiates its features inside
//    its own contract, as phone_hub.v1 does and the planned team.v1 will.
//
// Readers released before #1289 accept at most 128 capabilities and a 64 KiB
// profile catalog, so the advertised limit and the catalog write size stay
// there. Raising them is a staged compatibility change: it waits at least 7
// days after the first release whose readers accept the larger limits, needs
// the lead's go-ahead, and its pull request names the oldest release that
// still breaks.
const OLDEST_READER_CAPABILITIES = 128;
const OLDEST_READER_CATALOG_BYTES = 64 * 1024;
// Free slots kept so a fix can still add a capability while a raise waits.
const RESERVED_CAPABILITY_SLOTS = 2;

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
