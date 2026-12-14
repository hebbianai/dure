import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  PUSH_GATE_NEEDS,
  PUSH_GATE_ORDER,
  describePushGateNeeds,
  pushGateRunsOn,
} from "./push-gate-contract.mjs";

const PACKAGE_SCRIPTS = JSON.parse(
  readFileSync(new URL("../../package.json", import.meta.url), "utf8"),
).scripts;
const APPLE_SILICON_MAC = { platform: "darwin", arch: "arm64" };
const INTEL_MAC = { platform: "darwin", arch: "x64" };
const LINUX = { platform: "linux", arch: "x64" };
const WINDOWS = { platform: "win32", arch: "x64" };

describe("push gate needs", () => {
  it("says what every suite needs", () => {
    expect(Object.keys(PUSH_GATE_NEEDS).sort()).toEqual([...PUSH_GATE_ORDER].sort());
  });

  it("names a package script for the Linux part of an Apple-silicon suite", () => {
    for (const [scope, { host, onLinux }] of Object.entries(PUSH_GATE_NEEDS)) {
      if (onLinux === undefined) continue;
      expect(host, scope).toBe("apple-silicon");
      expect(PACKAGE_SCRIPTS[onLinux], onLinux).toEqual(expect.any(String));
    }
  });

  it("keeps the suites that build the Ghostty core to a Mac with Apple silicon", () => {
    for (const scope of ["hmux-core", "desktop"]) {
      expect(pushGateRunsOn(scope, APPLE_SILICON_MAC)).toBe(true);
      for (const computer of [INTEL_MAC, LINUX, WINDOWS]) {
        expect(pushGateRunsOn(scope, computer)).toBe(false);
      }
    }
  });

  it("keeps the shell-script suites off Windows and puts no limit on the rest", () => {
    expect(pushGateRunsOn("sampler", LINUX)).toBe(true);
    expect(pushGateRunsOn("sampler", WINDOWS)).toBe(false);
    expect(pushGateRunsOn("terminal-state-protocol", WINDOWS)).toBe(false);
    for (const computer of [INTEL_MAC, LINUX, WINDOWS]) {
      expect(pushGateRunsOn("frontend", computer)).toBe(true);
      expect(pushGateRunsOn("app-core", computer)).toBe(true);
    }
  });

  it("describes the host and the Rust toolchains, and nothing for a Node suite", () => {
    expect(describePushGateNeeds("frontend")).toBe("");
    expect(describePushGateNeeds("app-core")).toBe("Rust from rust-toolchain.toml");
    expect(describePushGateNeeds("terminal-state-protocol")).toBe("macOS or Linux; Rust 1.85.0");
    expect(describePushGateNeeds("hmux-core")).toBe(
      "a Mac with Apple silicon; Rust from rust-toolchain.toml and 1.85.0",
    );
  });

  it("refuses a scope it does not know", () => {
    expect(() => describePushGateNeeds("nope")).toThrow("missing needs for scope: nope");
  });
});
