import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { pinnedCopy, pinsAKey, profileKnownHostsName } from "../cli/lib/backend-ssh-options.mjs";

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
});
