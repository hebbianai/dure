import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { heldRowKey, heldServers, sameAccount } from "./hostAccounts";
import type { HubRow } from "./ipc";

/** The table the protocol crate reads too (`HostMachine::is_reached_as`). */
const table = JSON.parse(
  readFileSync(
    resolve(__dirname, "../../crates/dure-hub-protocol/testdata/host-accounts-v1.json"),
    "utf8",
  ),
) as {
  schemaVersion: number;
  account: { user: string; host_key_fingerprints: string[] };
  cases: { about: string; user: string; hostKeyFingerprint: string; same: boolean }[];
};

const hub = (id: string, label: string, account?: HubRow["account"]): HubRow => ({
  id,
  box_label: label,
  endpoint: "build.example:0",
  relay_offered: true,
  ...(account ? { account } : {}),
});

describe("sameAccount", () => {
  it("reaches an account as its user at one of its keys, by the shared table", () => {
    expect(table.schemaVersion).toBe(1);
    for (const testCase of table.cases) {
      expect(
        sameAccount(table.account, testCase.user, testCase.hostKeyFingerprint),
        testCase.about,
      ).toBe(testCase.same);
    }
  });
});

describe("heldServers", () => {
  it("names the Host's hub that holds each server, and no other", () => {
    const [key] = table.account.host_key_fingerprints;
    const servers = [
      { id: "server-dev", username: "dev", host_key_fingerprint: key },
      { id: "server-root", username: "root", host_key_fingerprint: key },
      { id: "server-elsewhere", username: "dev", host_key_fingerprint: "SHA256:another" },
    ];
    const held = heldServers(
      [hub("SHA256:laptop", "Laptop"), hub("SHA256:host", "Build box", table.account)],
      servers,
      (row) => row.box_label,
    );
    expect([...held]).toEqual([["server-dev", { hubId: "SHA256:host", label: "Build box" }]]);
  });

  /** Two hubs of one account, such as a Host paired again after it was
   *  reinstalled: the first by id holds it, whatever order they come in. */
  it("gives an account two hubs claim to the first by id", () => {
    const [key] = table.account.host_key_fingerprints;
    const server = [{ id: "server-dev", username: "dev", host_key_fingerprint: key }];
    const both = [hub("SHA256:b", "New", table.account), hub("SHA256:a", "Old", table.account)];
    expect(heldServers(both, server, (row) => row.box_label).get("server-dev")?.hubId).toBe(
      "SHA256:a",
    );
  });
});

describe("heldRowKey", () => {
  it("never equals a session id, and names the hub", () => {
    const holder = { hubId: "SHA256:host", label: "Build box" };
    const key = heldRowKey(holder, "session-1");
    expect(key).not.toBe("session-1");
    expect(key).not.toBe(heldRowKey({ ...holder, hubId: "SHA256:other" }, "session-1"));
  });
});
