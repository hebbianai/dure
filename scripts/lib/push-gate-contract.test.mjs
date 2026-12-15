import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  ALL_JAVASCRIPT_GATE_SCRIPT,
  PUSH_GATE_NEEDS,
  PUSH_GATE_ORDER,
  PUSH_GATE_SCRIPTS,
  describePushGateNeeds,
  pushGateNeeds,
  pushGatePlan,
  pushGateRunsOn,
} from "./push-gate-contract.mjs";

const PACKAGE_SCRIPTS = JSON.parse(
  readFileSync(new URL("../../package.json", import.meta.url), "utf8"),
).scripts;
const APPLE_SILICON_MAC = { platform: "darwin", arch: "arm64" };
const INTEL_MAC = { platform: "darwin", arch: "x64" };
const LINUX = { platform: "linux", arch: "x64" };
const WINDOWS = { platform: "win32", arch: "x64" };

/** The script's command line with every root package script it calls expanded. */
function scriptChain(name, seen = new Set()) {
  if (seen.has(name)) return "";
  seen.add(name);
  const body = PACKAGE_SCRIPTS[name] ?? "";
  const called = [...body.matchAll(/(?:^|[\s&|;(])pnpm\s+(?:run\s+)?([\w:.-]+)/g)]
    .map(([, script]) => script)
    .filter((script) => Object.hasOwn(PACKAGE_SCRIPTS, script));
  return [body, ...called.map((script) => scriptChain(script, seen))].join("\n");
}

describe("push gate needs", () => {
  it("says what every suite needs", () => {
    expect(Object.keys(PUSH_GATE_NEEDS).sort()).toEqual([...PUSH_GATE_ORDER].sort());
  });

  it("lists the Rust toolchains each suite's package script runs", () => {
    for (const scope of PUSH_GATE_ORDER) {
      const chain = scriptChain(PUSH_GATE_SCRIPTS[scope]);
      const { rust } = pushGateNeeds(scope);
      if (/\bcargo\s+\+1\.85\.0\b/.test(chain)) expect(rust, scope).toContain("1.85.0");
      if (/\bcargo\s+(?!\+)/.test(chain)) expect(rust, scope).toContain("pinned");
      if (!/\bcargo\b/.test(chain) && scope !== "script-tests") expect(rust, scope).toEqual([]);
    }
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
      const needs = pushGateNeeds(scope);
      expect(pushGateRunsOn(needs, APPLE_SILICON_MAC)).toBe(true);
      for (const computer of [INTEL_MAC, LINUX, WINDOWS]) {
        expect(pushGateRunsOn(needs, computer)).toBe(false);
      }
    }
  });

  it("keeps the Unix-only suites off Windows and puts no limit on the rest", () => {
    const unixOnly = ["qa-tooling", "script-tests", "sampler", "terminal-state-protocol"];
    const appleSiliconOnly = ["hmux-core", "desktop"];
    for (const scope of PUSH_GATE_ORDER) {
      const needs = pushGateNeeds(scope);
      if (appleSiliconOnly.includes(scope)) continue;
      expect(pushGateRunsOn(needs, INTEL_MAC), scope).toBe(true);
      expect(pushGateRunsOn(needs, LINUX), scope).toBe(true);
      expect(pushGateRunsOn(needs, WINDOWS), scope).toBe(!unixOnly.includes(scope));
    }
  });

  it("describes the host and the Rust toolchains, and nothing for a Node suite", () => {
    expect(describePushGateNeeds(pushGateNeeds("frontend"))).toBe("");
    expect(describePushGateNeeds(pushGateNeeds("app-core"))).toBe("Rust from rust-toolchain.toml");
    expect(describePushGateNeeds(pushGateNeeds("script-tests"))).toBe(
      "macOS or Linux; Rust from rust-toolchain.toml",
    );
    expect(describePushGateNeeds(pushGateNeeds("terminal-state-protocol"))).toBe(
      "macOS or Linux; Rust 1.85.0",
    );
    expect(describePushGateNeeds(pushGateNeeds("hmux-core"))).toBe(
      "a Mac with Apple silicon; Rust from rust-toolchain.toml and 1.85.0",
    );
  });

  it("gives a planned script the needs of every suite it runs", () => {
    expect(pushGatePlan(["frontend"])).toEqual([
      { scope: "frontend", script: "verify:push:frontend", needs: pushGateNeeds("frontend") },
    ]);
    // With every scope selected, the frontend's script runs the script tests too.
    const allJavaScript = pushGatePlan([...PUSH_GATE_ORDER]).find(
      ({ script }) => script === ALL_JAVASCRIPT_GATE_SCRIPT,
    );
    expect(allJavaScript.needs).toEqual({ host: "unix", rust: ["pinned"] });
  });

  it("refuses a scope it does not know", () => {
    expect(() => pushGateNeeds("nope")).toThrow("missing needs for scope: nope");
  });
});
