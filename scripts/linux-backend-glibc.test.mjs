import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { buildLinuxBackend, zigBuild } from "./build-linux-backend.mjs";
import { dureCliBundleEnvironment } from "./lib/dure-cli-bundle-environment.mjs";
import { requireGlibcAtMost } from "./lib/linux-glibc.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/** What readelf says of a program that needs `versions` for `symbols`. */
const said = (versions, symbols = []) => [
  "Version needs section '.gnu.version_r' contains 2 entries:",
  " Addr: 0x0000000000002f70  Offset: 0x002f70  Link: 7 (.dynstr)",
  "  000000: Version: 1  File: libc.so.6  Cnt: 2",
  ...versions.map((version, index) => `  0x00${index}0:   Name: ${version}  Flags: none  Version: ${index + 4}`),
  "Symbol table '.dynsym' contains 3 entries:",
  "   Num:    Value          Size Type    Bind   Vis      Ndx Name",
  ...symbols.map((symbol, index) => `    ${index}: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND ${symbol} (4)`),
].join("\n");

describe("the glibc an executable may need", () => {
  const check = (versions, symbols) => () => requireGlibcAtMost("/staged/bin/dure-control-plane", [2, 28], said(versions, symbols));

  it("is the one servers have, or an older one", () => {
    expect(check(["GLIBC_2.17", "GLIBC_2.2.5", "GLIBC_2.28"], ["read@GLIBC_2.2.5", "fcntl64@GLIBC_2.28"])).not.toThrow();
    // A static program needs none.
    expect(check([], [])).not.toThrow();
  });

  it("is refused above it, with the program, the version and the symbols", () => {
    expect(check(["GLIBC_2.28", "GLIBC_2.34"], ["read@GLIBC_2.2.5", "dlsym@GLIBC_2.34", "pthread_create@GLIBC_2.34"])).toThrow(
      "dure-control-plane must start with glibc 2.28, but it needs GLIBC_2.34 for dlsym, pthread_create",
    );
    expect(check(["GLIBC_3.0"])).toThrow("needs GLIBC_3.0");
    expect(check(["GLIBC_2.34"], ["a", "b", "c", "d", "e", "f", "g"].map((name) => `${name}@GLIBC_2.34`))).toThrow("a, b, c, d, e and 2 more");
  });

  it("isn't taken for granted when readelf says nothing", () => {
    expect(() => requireGlibcAtMost("/staged/bin/node", [2, 28], "\n")).toThrow("readelf said nothing about node");
  });

  it("is refused for what only a newer loader knows", () => {
    expect(check(["GLIBC_2.17", "GLIBC_ABI_DT_RELR"])).toThrow("needs GLIBC_ABI_DT_RELR");
  });
});

describe("the backend's build", () => {
  it.each([
    ["x64", "x86_64-unknown-linux-gnu", "x86_64-linux-gnu.2.28", "X86_64"],
    ["arm64", "aarch64-unknown-linux-gnu", "aarch64-linux-gnu.2.28", "AARCH64"],
  ])("compiles and links %s with Zig, for the oldest glibc a server may have", (arch, target, zigTarget, upper) => {
    const build = zigBuild({ arch, zig: "/zig/zig", root: "/repository" });
    const compiler = "/repository/scripts/zig-linux-gnu-cc.sh";
    expect(build).toEqual({
      target,
      environment: {
        DURE_ZIG: "/zig/zig",
        DURE_ZIG_TARGET: zigTarget,
        [`CC_${target.replaceAll("-", "_")}`]: compiler,
        [`AR_${target.replaceAll("-", "_")}`]: "/repository/scripts/zig-linux-gnu-ar.sh",
        [`CARGO_TARGET_${upper}_UNKNOWN_LINUX_GNU_LINKER`]: compiler,
      },
    });
  });

  it("is what the packaged CLI takes, and nothing the caller's environment names", () => {
    const given = {
      PATH: "/usr/bin",
      CARGO_TARGET_DIR: "/target",
      DURE_CONTROL_PLANE_BIN: "/elsewhere/dure-control-plane",
      DURE_CLAUDE_PROCESS_RELAY_BIN: "/elsewhere/dure-claude-process-relay",
      DURE_CLI_BUILD_ID: "mine",
      DURE_HMUX_BIN: "/elsewhere/hmux",
      HMUX_BUILD_ID: "mine",
      CARGO_BUILD_TARGET: "x86_64-unknown-linux-gnu",
    };
    const bundle = (backend) =>
      dureCliBundleEnvironment({ environment: given, root: "/repository", revision: "abc", target: "x86_64-unknown-linux-gnu", backend });
    const own = {
      PATH: "/usr/bin",
      CARGO_TARGET_DIR: "/target",
      DURE_APP_CHANNEL: "stable",
      DURE_CLI_SOURCE_REVISION: "abc",
      DURE_HMUX_BIN: "/repository/src-tauri/binaries/hmux-x86_64-unknown-linux-gnu",
      DURE_HMUX_RUNTIME_BIN: "/repository/src-tauri/binaries/hmux-runtime-x86_64-unknown-linux-gnu",
      DURE_HMUX_BUILD_ID: "release-abc",
    };
    expect(bundle("/stage/backend")).toEqual({ ...own, DURE_CONTROL_PLANE_BIN: "/stage/backend/dure-control-plane" });
    // A Mac's bundle builds its backend itself.
    expect(bundle(undefined)).toEqual(own);
  });

  it("is refused where it can't be made", async () => {
    await expect(buildLinuxBackend({ output: "/nowhere", platform: "darwin", arch: "arm64" })).rejects.toThrow("not on darwin arm64");
    await expect(buildLinuxBackend({ output: "/nowhere", platform: "linux", arch: "riscv64" })).rejects.toThrow("not on linux riscv64");
  });

  it.skipIf(process.platform === "win32")("gives Zig its target and every argument but those for gcc alone", () => {
    const root = mkdtempSync(join(tmpdir(), "dure-zig-cc-"));
    roots.push(root);
    const zig = join(root, "zig");
    writeFileSync(zig, '#!/bin/sh\nfor argument do printf "%s\\n" "$argument"; done\n');
    chmodSync(zig, 0o755);
    const compiler = resolve("scripts/zig-linux-gnu-cc.sh");
    const env = { PATH: process.env.PATH, DURE_ZIG: zig, DURE_ZIG_TARGET: "x86_64-linux-gnu.2.28" };
    const given = [
      "--target=x86_64-unknown-linux-gnu", "-m64", "-O2", "two words.c", "-fuse-ld=lld",
      "-B/rust/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld", "-Wl,--as-needed", "-Wl,-O1", "-o", "out",
    ];
    expect(execFileSync(compiler, given, { env, encoding: "utf8" }).trimEnd().split("\n")).toEqual([
      "cc", "-target", "x86_64-linux-gnu.2.28", "-O2", "two words.c", "-Wl,--as-needed", "-o", "out",
    ]);
    expect(spawnSync(compiler, given, { env: { PATH: process.env.PATH }, encoding: "utf8" }).status).toBe(2);
  });
});
