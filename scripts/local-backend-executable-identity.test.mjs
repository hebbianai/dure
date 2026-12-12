import { describe, expect, it } from "vitest";
import { sameInstallation } from "../cli/lib/local-backend-executable-identity.mjs";

const controlPlane = Object.freeze({
  executablePath: "/opt/dure/bin/dure-control-plane",
  executableDevice: "41",
  executableInode: "7",
  executableSize: "1024",
  executableModified: "1700000000:5",
  executableSha256: "a".repeat(64),
});

const hmux = Object.freeze({
  executablePath: "/opt/dure/bin/hmux",
  executableDevice: "41",
  executableInode: "8",
  executableSize: "2048",
  executableModified: "1700000000:6",
  executableSha256: "b".repeat(64),
  runtimeExecutablePath: "/opt/dure/bin/hmux-runtime",
  runtimeExecutableDevice: "41",
  runtimeExecutableInode: "9",
  runtimeExecutableSize: "4096",
  runtimeExecutableModified: "1700000000:7",
  runtimeExecutableSha256: "c".repeat(64),
  discoveryRoot: "/home/dure/.dure/state/hmux-hosts",
  discoveryDevice: "42",
  discoveryInode: "10",
});

describe("sameInstallation", () => {
  it("keeps an installation whose filesystems were mounted with other device numbers", () => {
    expect(sameInstallation(controlPlane, { ...controlPlane, executableDevice: "65" })).toBe(true);
    expect(
      sameInstallation(hmux, {
        ...hmux,
        executableDevice: "65",
        runtimeExecutableDevice: "66",
        discoveryDevice: "67",
      }),
    ).toBe(true);
  });

  it("names another installation when any other recorded field differs", () => {
    for (const [key, value] of Object.entries(controlPlane)) {
      if (key === "executableDevice") continue;
      expect(sameInstallation(controlPlane, { ...controlPlane, [key]: `${value}0` }), key).toBe(false);
    }
    for (const [key, value] of Object.entries(hmux)) {
      if (key.endsWith("Device")) continue;
      expect(sameInstallation(hmux, { ...hmux, [key]: `${value}0` }), key).toBe(false);
    }
  });

  it("names no installation for a missing or incomplete record", () => {
    expect(sameInstallation(null, hmux)).toBe(false);
    expect(sameInstallation(undefined, controlPlane)).toBe(false);
    const { discoveryInode: _omitted, ...incomplete } = hmux;
    expect(sameInstallation(incomplete, hmux)).toBe(false);
  });
});
