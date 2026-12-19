import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { pinnedCopy, pinnedHostKeys, pinsAKey, profileKnownHostsName } from "../cli/lib/backend-ssh-options.mjs";

// The bytes of a backend profile's pinned copy of host keys, which the app
// (crates/dure-app/backend-client/src/pinned_keys.rs) is held to as well.
// This computer's backend seals their digest into each consent for a remote
// backend's messages, so the two writers must agree byte for byte (#2232).
const shared = JSON.parse(
  readFileSync(
    fileURLToPath(
      new URL("../crates/dure-app/backend-client/testdata/profile-pins.json", import.meta.url),
    ),
    "utf8",
  ),
);

describe("a backend profile's pinned copy of host keys", () => {
  it.each(shared.copies.map((entry) => [entry.name, entry]))(
    "holds the bytes the app writes: %s",
    (_name, { host, port, keys, copy }) => {
      expect(pinnedCopy(profileKnownHostsName(host, port), keys)).toBe(copy);
    },
  );

  it.each(shared.pinsAKey.map((entry) => [entry.name, entry]))(
    "pins a key or none as the app reads it: %s",
    (_name, { copy, pins }) => {
      expect(pinsAKey(Buffer.from(copy, "utf8"))).toBe(pins);
    },
  );

  it("names the keys a copy pins, whatever name they are filed under, and none where a line could let in another (#2498)", () => {
    const keys = [{ keyType: "ssh-rsa", blob: "AAAArsa" }, { keyType: "ssh-ed25519", blob: "AAAAed" }];
    const named = ["ssh-ed25519 AAAAed", "ssh-rsa AAAArsa"];
    const copy = pinnedCopy("build.example.test", keys);
    expect(pinnedHostKeys(copy)).toEqual(named);
    expect(pinnedHostKeys(pinnedCopy("[10.0.0.5]:2222", [...keys].reverse()))).toEqual(named);
    expect(pinnedHostKeys(`# Dure stopped trusting ssh-ed25519 SHA256:x\n\n${copy}${copy}`)).toEqual(named);
    expect(pinnedHostKeys("")).toEqual([]);
    for (const other of [
      "@cert-authority * ssh-ed25519 AAAAca", "|1|c2FsdA==|aGFzaA== ssh-ed25519 AAAAhashed",
      "*.example.test ssh-ed25519 AAAAany", "not-a-line",
    ]) {
      expect(pinnedHostKeys(`${copy}${other}\n`), other).toBeNull();
    }
  });
});
