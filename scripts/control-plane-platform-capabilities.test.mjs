import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 } from "../cli/lib/backend-capabilities.mjs";
import {
  CONTROL_PLANE_CAPABILITIES,
  KNOWN_CONTROL_PLANE_CAPABILITIES,
  capabilitiesForPlatform,
  capabilitiesOnAnyPlatform,
  parseBuildIdentityManifest,
} from "../cli/lib/control-plane-contract.mjs";

const REPOSITORY_MANIFEST = JSON.parse(
  readFileSync(new URL("../cli/lib/control-plane-build-identity.json", import.meta.url), "utf8"),
);

it("announces native conversation forks on every platform", () => {
  expect(REPOSITORY_MANIFEST.identity.capabilities).toContain("agent_spawn.conversation_fork.v1");
});

/** The repository manifest with two shared names and `platformCapabilities`. */
function manifest(platformCapabilities) {
  const value = structuredClone(REPOSITORY_MANIFEST);
  value.identity.capabilities = ["shared.one", "shared.two"];
  value.identity.platformCapabilities = platformCapabilities;
  return value;
}

describe("a backend's own platform names", () => {
  const identity = parseBuildIdentityManifest(
    manifest({ linux: ["linux.only", "linux.also"] }),
  );
  const linuxBackend = capabilitiesForPlatform(identity, "linux");

  it("a Linux CLI's local backend says the shared list, then the Linux names", () => {
    // The exact probe compares the local backend with this list.
    expect(linuxBackend).toEqual(["shared.one", "shared.two", "linux.only", "linux.also"]);
  });

  it("a macOS or Windows CLI's local backend says the shared list alone", () => {
    expect(capabilitiesForPlatform(identity, "darwin")).toEqual(["shared.one", "shared.two"]);
    expect(capabilitiesForPlatform(identity, "win32")).toEqual(["shared.one", "shared.two"]);
  });

  it("a macOS CLI knows every name of a remote Linux backend", () => {
    // What it keeps of what that backend serves is what it knows: nothing
    // the Linux backend says is dropped because the CLI runs elsewhere.
    const known = capabilitiesOnAnyPlatform(identity);
    expect(linuxBackend.filter((capability) => known.includes(capability))).toEqual(linuxBackend);
  });

  it("reads Node's darwin as macos and win32 as windows", () => {
    const each = parseBuildIdentityManifest(
      manifest({ linux: ["linux.only"], macos: ["macos.only"], windows: ["windows.only"] }),
    );
    expect(capabilitiesForPlatform(each, "linux")).toEqual(["shared.one", "shared.two", "linux.only"]);
    expect(capabilitiesForPlatform(each, "darwin")).toEqual(["shared.one", "shared.two", "macos.only"]);
    expect(capabilitiesForPlatform(each, "win32")).toEqual(["shared.one", "shared.two", "windows.only"]);
    expect(capabilitiesForPlatform(each, "freebsd")).toEqual(["shared.one", "shared.two"]);
  });

  it("knows a name two platforms add once", () => {
    const both = parseBuildIdentityManifest(
      manifest({ linux: ["usage.v1", "linux.only"], macos: ["usage.v1"] }),
    );
    expect(capabilitiesOnAnyPlatform(both)).toEqual(["shared.one", "shared.two", "usage.v1", "linux.only"]);
  });

  it("this CLI knows its own platform's list and every other name", () => {
    expect(KNOWN_CONTROL_PLANE_CAPABILITIES).toEqual(expect.arrayContaining([...CONTROL_PLANE_CAPABILITIES]));
    expect(new Set(KNOWN_CONTROL_PLANE_CAPABILITIES).size).toBe(KNOWN_CONTROL_PLANE_CAPABILITIES.length);
  });

  it("a manifest without the map lists the shared names everywhere", () => {
    const value = structuredClone(REPOSITORY_MANIFEST);
    delete value.identity.platformCapabilities;
    const shared = parseBuildIdentityManifest(value);
    expect(capabilitiesForPlatform(shared, "linux")).toEqual(value.identity.capabilities);
  });

  it("refuses an entry unless it adds new names within the limit, as the backend does", () => {
    const tooMany = Array.from(
      { length: MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 - 1 },
      (_, index) => `linux.${index}`,
    );
    for (const platformCapabilities of [
      { freebsd: ["bsd.only"] },
      { darwin: ["macos.only"] },
      { linux: [] },
      { linux: ["shared.one"] },
      { linux: ["linux.only", "linux.only"] },
      { linux: ["not a token"] },
      { linux: tooMany },
      ["linux.only"],
      null,
      "linux.only",
    ]) {
      expect(() => parseBuildIdentityManifest(manifest(platformCapabilities)), JSON.stringify(platformCapabilities))
        .toThrow("the control-plane build identity manifest is invalid");
    }
    const atTheLimit = tooMany.slice(1);
    expect(() => parseBuildIdentityManifest(manifest({ linux: atTheLimit }))).not.toThrow();
    expect(capabilitiesForPlatform(parseBuildIdentityManifest(manifest({})), "linux")).toEqual([
      "shared.one",
      "shared.two",
    ]);
    const unknown = manifest({ linux: ["linux.only"] });
    unknown.identity.other = true;
    expect(() => parseBuildIdentityManifest(unknown)).toThrow(
      "the control-plane build identity manifest is invalid",
    );
  });
});

it("advertises the optional local context operation on every platform", () => {
  expect(CONTROL_PLANE_CAPABILITIES).toContain("agent_runtime.reduce_context.v1");
});

it("knows Grok collection on remote Linux backends and advertises it only on Linux", () => {
  const identity = parseBuildIdentityManifest(REPOSITORY_MANIFEST);
  const grok = "account_usage.collect.grok.v1";
  expect(KNOWN_CONTROL_PLANE_CAPABILITIES).toContain(grok);
  expect(capabilitiesForPlatform(identity, "linux")).toContain(grok);
  expect(capabilitiesForPlatform(identity, "darwin")).not.toContain(grok);
  expect(capabilitiesForPlatform(identity, "win32")).not.toContain(grok);
});

it("advertises commitments on macOS and Linux only while staying known everywhere", () => {
  const identity = parseBuildIdentityManifest(REPOSITORY_MANIFEST);
  const cap = "commitments.v1";
  expect(KNOWN_CONTROL_PLANE_CAPABILITIES).toContain(cap);
  expect(capabilitiesForPlatform(identity, "linux")).toContain(cap);
  expect(capabilitiesForPlatform(identity, "darwin")).toContain(cap);
  expect(capabilitiesForPlatform(identity, "win32")).not.toContain(cap);
});

it("advertises resource reservations on macOS and Linux only while staying known everywhere", () => {
  const identity = parseBuildIdentityManifest(REPOSITORY_MANIFEST);
  const cap = "resource_reservation.v1";
  expect(KNOWN_CONTROL_PLANE_CAPABILITIES).toContain(cap);
  expect(capabilitiesForPlatform(identity, "linux")).toContain(cap);
  expect(capabilitiesForPlatform(identity, "darwin")).toContain(cap);
  expect(capabilitiesForPlatform(identity, "win32")).not.toContain(cap);
});
