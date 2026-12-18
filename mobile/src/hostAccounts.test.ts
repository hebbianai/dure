import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { heldAccounts, heldRowKey, rememberedBoxes, sameAccount } from "./hostAccounts";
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

describe("heldAccounts", () => {
  it("names the Host's hub that holds each server, and no other", () => {
    const [key] = table.account.host_key_fingerprints;
    const servers = [
      { id: "server-dev", username: "dev", host_key_fingerprint: key },
      { id: "server-root", username: "root", host_key_fingerprint: key },
      { id: "server-elsewhere", username: "dev", host_key_fingerprint: "SHA256:another" },
    ];
    const held = heldAccounts(
      [hub("SHA256:laptop", "Laptop"), hub("SHA256:host", "Build box", table.account)],
      servers,
      [],
      (row) => row.box_label,
    );
    expect([...held.servers]).toEqual([["server-dev", { hubId: "SHA256:host", label: "Build box" }]]);
  });

  /** A computer names a box by its own id, and the account by the user and
   *  the one key its connection verified: the key alone is another person's
   *  account on the same machine. Two computers may both call a box the same. */
  it("names the Host's hub that holds each computer's box, by computer", () => {
    const [key] = table.account.host_key_fingerprints;
    const box = (box_id: string, user: string, fingerprint: string) => ({
      box_id,
      user,
      host_key_fingerprints: [fingerprint],
    });
    const held = heldAccounts(
      [hub("SHA256:host", "Build box", table.account)],
      [],
      [
        {
          hubId: "SHA256:laptop",
          boxes: [box("ssh-1", "dev", key), box("ssh-2", "root", key), box("ssh-3", "dev", "SHA256:another")],
        },
        { hubId: "SHA256:studio", boxes: [box("ssh-1", "root", key)] },
        { hubId: "SHA256:older" },
        { hubId: "SHA256:host", account: table.account, boxes: [box("ssh-1", "dev", key)] },
      ],
      (row) => row.box_label,
    );
    const boxes = [...held.boxes].map(([id, each]) => [id, [...each.keys()]]);
    expect(boxes).toEqual([
      ["SHA256:laptop", ["ssh-1"]],
      ["SHA256:studio", []],
      ["SHA256:older", []],
    ]);
  });

  /** Two hubs of one account, such as a Host paired again after it was
   *  reinstalled: the first by id holds it, whatever order they come in. */
  it("gives an account two hubs claim to the first by id", () => {
    const [key] = table.account.host_key_fingerprints;
    const server = [{ id: "server-dev", username: "dev", host_key_fingerprint: key }];
    const both = [hub("SHA256:b", "New", table.account), hub("SHA256:a", "Old", table.account)];
    const held = heldAccounts(both, server, [], (row) => row.box_label);
    expect(held.servers.get("server-dev")?.hubId).toBe("SHA256:a");
    // The new hub's own rows are that one account's too, so none is doubled.
    expect(held.hubs.get("SHA256:b")).toEqual({ hubId: "SHA256:a", label: "Old" });
    // It is named as the hub that answers is, or the one that last did.
    const named = (listings: { hubId: string; reachable: boolean }[]) =>
      heldAccounts(both, server, listings, (row) => row.box_label).servers.get("server-dev")?.label;
    expect(named([{ hubId: "SHA256:b", reachable: true }])).toBe("New");
    expect(named([{ hubId: "SHA256:b", reachable: false }])).toBe("New");
    expect(named([{ hubId: "SHA256:a", reachable: true }, { hubId: "SHA256:b", reachable: false }])).toBe("Old");
  });
});

describe("rememberedBoxes", () => {
  it("keeps what a computer last said of a box it could not read now, while it lists sessions there", () => {
    const box = (box_id: string, user: string) => ({ box_id, user, host_key_fingerprints: ["SHA256:key"] });
    const before = [box("ssh-1", "dev"), box("ssh-2", "dev"), box("ssh-3", "dev")];
    const sessions = [
      { box_id: "this-laptop", runs_on: "ssh-1" },
      { box_id: "ssh-2" },
    ];
    expect(rememberedBoxes([box("ssh-2", "root")], before, sessions)).toEqual([
      box("ssh-2", "root"),
      box("ssh-1", "dev"),
    ]);
    expect(rememberedBoxes(undefined, undefined, sessions)).toEqual([]);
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
