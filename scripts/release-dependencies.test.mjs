import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterAll, afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { rustToolchainTestEnvironment } from "./lib/rust-toolchain-test-environment.mjs";
import {
  depInfoFiles,
  dependencyEntries,
  ownCrateNames,
  pack,
  releaseDependencies,
  buildToolchain,
  settleFileTimes,
  unpack,
} from "./release-dependencies.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
function scratch() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-dependencies-"));
  roots.push(root);
  return root;
}
// The permission bits a file created here keeps, as tar gives an ordinary user
// the archived mode less the umask.
function keptMode(mode) {
  const probe = path.join(scratch(), "probe");
  fs.writeFileSync(probe, "", { mode: 0o777 });
  return mode & fs.statSync(probe).mode & 0o777;
}
function write(root, files) {
  for (const file of files) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), file);
  }
}
// A unit's fingerprint folder as Cargo writes it: lib-x holds the unit's
// fingerprint, 16 hex digits of the number's little-endian bytes, and
// lib-x.json the fingerprint numbers of the units it was built from. The
// numbers are past what a JavaScript number holds exactly, as Cargo's are.
// With `time`, the fingerprint is that old.
function unit(root, profile, name, number, dependencies = [], { time } = {}) {
  const folder = path.join(root, profile, ".fingerprint", name);
  fs.mkdirSync(folder, { recursive: true });
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64LE(BigInt(number));
  fs.writeFileSync(path.join(folder, "lib-x"), bytes.toString("hex"));
  fs.writeFileSync(
    path.join(folder, "lib-x.json"),
    `{"rustc":11722972603611519644,"features":"[]","deps":[${dependencies
      .map((dependency) => `[10906402600214287920,"x",false,${dependency}]`)
      .join(",")}],"local":[{"CheckDepInfo":{"dep_info":"x","checksum":false}}]}`,
  );
  if (time) fs.utimesSync(path.join(folder, "lib-x"), time, time);
}
// The dep-info Cargo gives an own unit, dated to the start of its compilation,
// and rustc's list of the files it read, relative to the workspace.
function compiled(root, profile, name, files, start) {
  const reference = path.join(root, profile, ".fingerprint", name, "dep-lib-x");
  fs.writeFileSync(reference, "");
  fs.utimesSync(reference, start, start);
  const id = UNIT.exec(name)[2];
  const list = path.join(root, profile, "deps", `${UNIT.exec(name)[1].replaceAll("-", "_")}-${id}.d`);
  fs.mkdirSync(path.dirname(list), { recursive: true });
  fs.writeFileSync(list, `${list}: ${files.join(" ")}\n\n${files.map((file) => `${file}:`).join("\n")}\n`);
}
const UNIT = /^(.+)-([0-9a-f]{16})$/;
const ID = (digit) => digit.repeat(16);
const N = (digit) => `${digit}${"0".repeat(15)}${digit.repeat(3)}`;

describe("ownCrateNames", () => {
  test("names every path package of the lockfile and every member target, also with underscores", () => {
    const lockfile = [
      "version = 4",
      "",
      "[[package]]",
      'name = "serde"',
      'version = "1.0.200"',
      'source = "registry+https://github.com/rust-lang/crates.io-index"',
      "",
      "[[package]]",
      'name = "agent-orchestration"',
      'version = "0.1.0"',
      "",
      "[[package]]",
      'name = "tauri-runtime"',
      'version = "2.9.1"',
      "",
    ].join("\n");
    const metadata = {
      packages: [{ name: "dure-control-plane", targets: [{ name: "dure" }, { name: "dure-control-plane" }] }],
    };
    expect([...ownCrateNames({ lockfile, metadata })].sort()).toEqual([
      "agent-orchestration",
      "agent_orchestration",
      "dure",
      "dure-control-plane",
      "dure_control_plane",
      "tauri-runtime",
      "tauri_runtime",
    ]);
  });
});

describe("depInfoFiles", () => {
  test("reads the files of every rule, with escaped spaces, and no comment", () => {
    const text = [
      "/w/target/release/deps/libx-1.rlib: src/lib.rs src/a\\ b.rs /abs/gen.rs",
      "/w/target/release/deps/x-1.d: src/lib.rs src/a\\ b.rs /abs/gen.rs",
      "",
      "src/lib.rs:",
      "src/a\\ b.rs:",
      "# env-dep:CARGO_PKG_VERSION=0.1.0",
      "",
    ].join("\n");
    expect([...depInfoFiles(text)]).toEqual(["src/lib.rs", "src/a b.rs", "/abs/gen.rs"]);
  });
});

describe("dependencyEntries", () => {
  const own = new Set(["dure-app", "dure_app", "dure"]);
  const host = "ws/target/release";
  const musl = "ws/target/remote-build/x86_64-unknown-linux-musl/release";

  test("keeps the units the own crates' newest builds use, through other units and across profiles", () => {
    const root = scratch();
    // dure-app (musl) uses serde (musl), which uses the serde_derive proc
    // macro (host) and its build script's run (musl); that run uses the
    // script's compiled unit (host), which uses cc (host).
    unit(root, musl, `dure-app-${ID("1")}`, N("1"), [N("2")]);
    compiled(root, musl, `dure-app-${ID("1")}`, [], new Date());
    unit(root, musl, `serde-${ID("2")}`, N("2"), [N("3"), N("4")]);
    unit(root, host, `serde_derive-${ID("3")}`, N("3"));
    unit(root, musl, `serde-${ID("4")}`, N("4"), [N("5")]);
    unit(root, host, `serde-${ID("5")}`, N("5"), [N("6")]);
    unit(root, host, `cc-${ID("6")}`, N("6"));
    // An older serde that nothing reaches any more, and a unit whose
    // fingerprint can't be read.
    unit(root, musl, `serde-${ID("7")}`, N("7"));
    fs.mkdirSync(path.join(root, musl, ".fingerprint", `zip-${ID("8")}`), { recursive: true });
    fs.writeFileSync(path.join(root, musl, ".fingerprint", `zip-${ID("8")}`, "lib-zip.json"), "{}");
    // dure-app from before its dependencies changed, with a zip only it used.
    unit(root, musl, `dure-app-${ID("9")}`, N("9"), [N("8")], { time: new Date("2026-11-01T00:00:00Z") });
    unit(root, musl, `zip-${ID("a")}`, N("8"));
    write(root, [
      `${musl}/deps/libserde-${ID("2")}.rlib`,
      `${musl}/deps/serde-${ID("2")}.d`,
      `${musl}/deps/libserde-${ID("7")}.rlib`,
      `${musl}/deps/libdure_app-${ID("1")}.rlib`,
      `${musl}/deps/libdure_app-${ID("9")}.rlib`,
      `${musl}/deps/libzip-${ID("a")}.rlib`,
      `${musl}/build/serde-${ID("4")}/out/generated.rs`,
      `${musl}/dure`,
      `${host}/deps/libserde_derive-${ID("3")}.dylib`,
      `${host}/build/serde-${ID("5")}/build-script-build`,
      `${host}/deps/libcc-${ID("6")}.rlib`,
      `${host}/bundle/macos/Dure.app/Contents/Info.plist`,
      `${host}/incremental/serde-${ID("2")}/s-1/dep-graph.bin`,
      // A folder that only looks like a profile: it has no .fingerprint.
      "ws/target/ghostty/build/deps/vt.o",
      "ws/target/CACHEDIR.TAG",
    ]);
    expect(dependencyEntries(root, ["ws/target"], own)).toEqual(
      [
        `${musl}/.fingerprint/dure-app-${ID("1")}`,
        `${musl}/.fingerprint/serde-${ID("2")}`,
        `${musl}/.fingerprint/serde-${ID("4")}`,
        `${musl}/build/serde-${ID("4")}`,
        `${musl}/deps/dure_app-${ID("1")}.d`,
        `${musl}/deps/libdure_app-${ID("1")}.rlib`,
        `${musl}/deps/libserde-${ID("2")}.rlib`,
        `${musl}/deps/serde-${ID("2")}.d`,
        `${host}/.fingerprint/serde_derive-${ID("3")}`,
        `${host}/.fingerprint/serde-${ID("5")}`,
        `${host}/.fingerprint/cc-${ID("6")}`,
        `${host}/build/serde-${ID("5")}`,
        `${host}/deps/libserde_derive-${ID("3")}.dylib`,
        `${host}/deps/libcc-${ID("6")}.rlib`,
      ].sort(),
    );
  });

  test("keeps a unit in every folder that holds it, as builds of the same crates give it one fingerprint", () => {
    const root = scratch();
    // Hmux's runtime and its SSH host programs compile the same crates for one
    // target in two folders, each with its own host folder, and a second
    // workspace compiles the same macro for the host.
    const runtime = "ws/target/x86_64-unknown-linux-musl/release";
    const hosts = [host, "ws/target/remote-build/release", "other/target/release"];
    for (const profile of [runtime, musl]) {
      unit(root, profile, `dure-app-${ID("1")}`, N("1"), [N("2"), N("3")]);
      compiled(root, profile, `dure-app-${ID("1")}`, [], new Date());
      unit(root, profile, `serde-${ID("2")}`, N("2"));
      write(root, [`${profile}/deps/libserde-${ID("2")}.rlib`]);
    }
    for (const profile of hosts) {
      unit(root, profile, `serde_derive-${ID("3")}`, N("3"));
      write(root, [`${profile}/deps/libserde_derive-${ID("3")}.dylib`]);
    }
    unit(root, "other/target/release", `dure-${ID("4")}`, N("4"), [N("3")]);
    compiled(root, "other/target/release", `dure-${ID("4")}`, [], new Date());
    expect(dependencyEntries(root, ["ws/target", "other/target"], own)).toEqual(
      [
        ...[runtime, musl].flatMap((profile) => [
          `${profile}/.fingerprint/dure-app-${ID("1")}`,
          `${profile}/.fingerprint/serde-${ID("2")}`,
          `${profile}/deps/dure_app-${ID("1")}.d`,
          `${profile}/deps/libserde-${ID("2")}.rlib`,
        ]),
        ...hosts.flatMap((profile) => [
          `${profile}/.fingerprint/serde_derive-${ID("3")}`,
          `${profile}/deps/libserde_derive-${ID("3")}.dylib`,
        ]),
        `other/target/release/.fingerprint/dure-${ID("4")}`,
        `other/target/release/deps/dure-${ID("4")}.d`,
      ].sort(),
    );
  });

  test("leaves out an own unit Cargo would compile again: a file it read is newer than its compilation, gone or unknown", () => {
    const root = scratch();
    const start = new Date("2026-12-01T10:00:00Z");
    const before = new Date("2026-12-01T09:00:00Z");
    const after = new Date("2026-12-01T11:00:00Z");
    write(root, ["ws/app/src/main.rs", "ws/core/src/lib.rs", "ws/view/src/lib.rs", "generated/schema.rs"]);
    for (const file of ["ws/app/src/main.rs", "ws/core/src/lib.rs", "generated/schema.rs"])
      fs.utimesSync(path.join(root, file), before, before);
    // view's file was written during the build, after its compilation began.
    fs.utimesSync(path.join(root, "ws/view/src/lib.rs"), after, after);
    const names = new Set(["app", "core", "view", "gone", "plain"]);
    unit(root, host, `app-${ID("1")}`, N("1"), [N("2"), N("3"), N("4"), N("5")]);
    compiled(root, host, `app-${ID("1")}`, ["app/src/main.rs", path.join(root, "generated/schema.rs")], start);
    unit(root, host, `core-${ID("2")}`, N("2"));
    compiled(root, host, `core-${ID("2")}`, ["core/src/lib.rs"], start);
    unit(root, host, `view-${ID("3")}`, N("3"));
    compiled(root, host, `view-${ID("3")}`, ["view/src/lib.rs"], start);
    unit(root, host, `gone-${ID("4")}`, N("4"));
    compiled(root, host, `gone-${ID("4")}`, ["gone/src/lib.rs"], start);
    // A compiled unit without rustc's list of what it read.
    unit(root, host, `plain-${ID("5")}`, N("5"));
    fs.writeFileSync(path.join(root, host, ".fingerprint", `plain-${ID("5")}`, "dep-lib-x"), "");
    expect(dependencyEntries(root, ["ws/target"], names)).toEqual([
      `${host}/.fingerprint/app-${ID("1")}`,
      `${host}/.fingerprint/core-${ID("2")}`,
      `${host}/deps/app-${ID("1")}.d`,
      `${host}/deps/core-${ID("2")}.d`,
    ]);
  });

  test("keeps an own build script's run only while no file it watches is newer than its output, and no unit of a program", () => {
    const root = scratch();
    const ran = new Date("2026-12-01T10:00:00Z");
    const before = new Date("2026-12-01T09:00:00Z");
    const after = new Date("2026-12-01T11:00:00Z");
    write(root, ["ws/core/resources/Info.plist", "ws/view/data.txt", "shared/proof.h", "ws/assets/logo.svg"]);
    for (const file of ["ws/core/resources/Info.plist", "shared/proof.h"]) fs.utimesSync(path.join(root, file), before, before);
    // view's watched file was written back during the build, after its script ran.
    fs.utimesSync(path.join(root, "ws/view/data.txt"), after, after);
    const run = (name, number, paths) => {
      const folder = path.join(root, host, ".fingerprint", name);
      fs.mkdirSync(folder, { recursive: true });
      const bytes = Buffer.alloc(8);
      bytes.writeBigUInt64LE(BigInt(number));
      fs.writeFileSync(path.join(folder, "run-build-script-build-script-build"), bytes.toString("hex"));
      const local = paths ? [{ RerunIfChanged: { output: "x", paths } }, { RerunIfEnvChanged: { var: "X", val: null } }] : [];
      fs.writeFileSync(path.join(folder, "run-build-script-build-script-build.json"), JSON.stringify({ deps: [], local }));
      const output = path.join(root, host, "build", name, "output");
      write(root, [path.relative(root, output)]);
      fs.utimesSync(output, ran, ran);
    };
    const names = new Set(["app", "core", "view", "assets", "lost", "hmux-cli"]);
    unit(root, host, `app-${ID("1")}`, N("1"), [N("2"), N("3"), N("4"), N("5"), N("6")]);
    compiled(root, host, `app-${ID("1")}`, [], ran);
    run(`core-${ID("2")}`, N("2"), ["resources/Info.plist", path.join(root, "shared/proof.h")]);
    run(`view-${ID("3")}`, N("3"), ["data.txt"]);
    // A script that watches a folder, one whose package has no known folder,
    // and the run of a program's script.
    run(`assets-${ID("4")}`, N("4"), ["."]);
    run(`lost-${ID("5")}`, N("5"), ["data.txt"]);
    run(`hmux-cli-${ID("6")}`, N("6"));
    const folders = new Map([
      ["core", path.join(root, "ws/core")],
      ["view", path.join(root, "ws/view")],
      ["assets", path.join(root, "ws/assets")],
    ]);
    expect(dependencyEntries(root, ["ws/target"], names, { folders, programs: new Set(["hmux-cli"]) })).toEqual([
      `${host}/.fingerprint/app-${ID("1")}`,
      `${host}/.fingerprint/core-${ID("2")}`,
      `${host}/build/core-${ID("2")}`,
      `${host}/deps/app-${ID("1")}.d`,
    ]);
    // A program's own units are left out too; what it was built from stays.
    expect(dependencyEntries(root, ["ws/target"], names, { folders, programs: new Set(["app"]) })).toEqual([
      `${host}/.fingerprint/core-${ID("2")}`,
      `${host}/.fingerprint/hmux-cli-${ID("6")}`,
      `${host}/build/core-${ID("2")}`,
      `${host}/build/hmux-cli-${ID("6")}`,
    ]);
  });

  test("keeps shared native hmux/dure-app dependencies once and ignores versioned final binary folders without fingerprints", () => {
    const root = scratch();
    const hmuxRelease = "hmux/target/release";
    const appRelease = "crates/dure-app/target/release";
    const names = new Set([
      "hmux-cli", "hmux_cli", "hmux-runtime", "hmux_runtime", "hmux-host", "hmux_host",
      "dure-control-plane", "dure_control_plane", "dure-session-runtime", "dure_session_runtime",
    ]);
    // Native hmux sidecar + native macOS remote tree share hmux/target/release intermediates,
    // while versioned remote outputs live under remote-agent-tools/<build>/<triple>/release with no .fingerprint.
    unit(root, hmuxRelease, `hmux-runtime-${ID("1")}`, N("1"), [N("2"), N("3")]);
    compiled(root, hmuxRelease, `hmux-runtime-${ID("1")}`, [], new Date());
    unit(root, hmuxRelease, `hmux-host-${ID("2")}`, N("2"), [N("3")]);
    compiled(root, hmuxRelease, `hmux-host-${ID("2")}`, [], new Date());
    unit(root, hmuxRelease, `tokio-${ID("3")}`, N("3"));
    // Unified crates/dure-app build compiles dure-control-plane + dure-session-runtime in one release profile.
    unit(root, appRelease, `dure-control-plane-${ID("4")}`, N("4"), [N("5"), N("6")]);
    compiled(root, appRelease, `dure-control-plane-${ID("4")}`, [], new Date());
    unit(root, appRelease, `dure-session-runtime-${ID("5")}`, N("5"), [N("6")]);
    compiled(root, appRelease, `dure-session-runtime-${ID("5")}`, [], new Date());
    unit(root, appRelease, `sqlx-${ID("6")}`, N("6"));
    write(root, [
      `${hmuxRelease}/deps/libhmux_host-${ID("2")}.rlib`,
      `${hmuxRelease}/deps/libtokio-${ID("3")}.rlib`,
      `${hmuxRelease}/hmux-runtime`,
      "hmux/target/remote-agent-tools/0.3.96+abc.dure/aarch64-apple-darwin/release/hmux",
      "hmux/target/remote-agent-tools/0.3.96+abc.dure/aarch64-apple-darwin/release/hmux-runtime",
      `${appRelease}/deps/libdure_session_runtime-${ID("5")}.rlib`,
      `${appRelease}/deps/libsqlx-${ID("6")}.rlib`,
      `${appRelease}/dure-control-plane`,
      `${appRelease}/dure-git-checkout-helper`,
    ]);
    expect(
      dependencyEntries(root, ["hmux/target", "crates/dure-app/target"], names, {
        programs: new Set(["hmux-cli", "hmux-runtime"]),
      }),
    ).toEqual(
      [
        `${appRelease}/.fingerprint/dure-control-plane-${ID("4")}`,
        `${appRelease}/.fingerprint/dure-session-runtime-${ID("5")}`,
        `${appRelease}/.fingerprint/sqlx-${ID("6")}`,
        `${appRelease}/deps/dure_control_plane-${ID("4")}.d`,
        `${appRelease}/deps/dure_session_runtime-${ID("5")}.d`,
        `${appRelease}/deps/libdure_session_runtime-${ID("5")}.rlib`,
        `${appRelease}/deps/libsqlx-${ID("6")}.rlib`,
        `${hmuxRelease}/.fingerprint/hmux-host-${ID("2")}`,
        `${hmuxRelease}/.fingerprint/tokio-${ID("3")}`,
        `${hmuxRelease}/deps/hmux_host-${ID("2")}.d`,
        `${hmuxRelease}/deps/libhmux_host-${ID("2")}.rlib`,
        `${hmuxRelease}/deps/libtokio-${ID("3")}.rlib`,
      ].sort(),
    );
  });

  test("keeps nothing when no own crate was built, and finds nothing where no Cargo target is", () => {
    const root = scratch();
    unit(root, host, `serde-${ID("2")}`, N("2"));
    write(root, [`${host}/deps/libserde-${ID("2")}.rlib`]);
    expect(dependencyEntries(root, ["ws/target"], own)).toEqual([]);
    expect(dependencyEntries(scratch(), ["ws/target"], own)).toEqual([]);
  });
});

const gitEnvironment = withoutLocalGitOverrides();
function git(root, ...args) {
  return execFileSync("git", args, { cwd: root, encoding: "utf8", env: gitEnvironment, stdio: ["ignore", "pipe", "pipe"] }).trim();
}
// A repository with every file under `root` in one commit; returns its id.
function commitAll(root, message = "build") {
  if (!fs.existsSync(path.join(root, ".git"))) {
    git(root, "init", "-q", "-b", "main");
    git(root, "config", "user.name", "Release Dependencies Test");
    git(root, "config", "user.email", "release-dependencies@example.test");
    git(root, "config", "commit.gpgSign", "false");
    fs.writeFileSync(path.join(root, ".gitignore"), "target/\n");
  }
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", message);
  return git(root, "rev-parse", "HEAD");
}
function archiveRecord(archive) {
  return JSON.parse(execFileSync("tar", ["-xOf", archive, "release-dependencies.json"], { encoding: "utf8" }));
}

describe("pack and unpack", () => {
  const names = () => new Set(["dure-app", "dure_app"]);
  function built() {
    const root = scratch();
    write(root, ["src-tauri/src/lib.rs", "src-tauri/Cargo.toml", "hmux/Cargo.toml"]);
    const commit = commitAll(root);
    const old = new Date("2026-12-01T09:00:00Z");
    fs.utimesSync(path.join(root, "src-tauri/src/lib.rs"), old, old);
    unit(root, "src-tauri/target/release", `dure-app-${ID("1")}`, N("1"), [N("2"), N("3")]);
    compiled(root, "src-tauri/target/release", `dure-app-${ID("1")}`, ["src/lib.rs"], new Date("2026-12-01T10:00:00Z"));
    unit(root, "src-tauri/target/release", `zip-${ID("2")}`, N("2"));
    unit(root, "hmux/target/release", `ring-${ID("3")}`, N("3"));
    write(root, [
      `src-tauri/target/release/deps/libdure_app-${ID("1")}.rlib`,
      `src-tauri/target/release/deps/libzip-${ID("2")}.rlib`,
      `src-tauri/target/release/dure`,
      `hmux/target/release/build/ring-${ID("3")}/build-script-build`,
    ]);
    // A file the build left changed, which the next release must compile from.
    fs.appendFileSync(path.join(root, "hmux/Cargo.toml"), "# changed by the build\n");
    return { root, commit };
  }

  test("bring the units back with their times and modes, and name the commit and the files changed when they were built", () => {
    const { root, commit } = built();
    const script = path.join(root, `hmux/target/release/build/ring-${ID("3")}/build-script-build`);
    fs.chmodSync(script, 0o755);
    const time = new Date("2026-12-01T10:00:00Z");
    fs.utimesSync(script, time, time);
    const archive = path.join(scratch(), "dependencies.tar");
    // One workspace's own crate may be built from another's units.
    expect(pack(archive, ["hmux", "src-tauri"], { root, names })).toBe(7);
    const record = { commit, changed: ["hmux/Cargo.toml"], toolchain: buildToolchain() };
    expect(archiveRecord(archive)).toEqual(record);

    const fresh = scratch();
    const settled = [];
    const settle = (where, kept) => settled.push([where, kept]);
    expect(unpack(archive, ["hmux", "src-tauri"], { root: fresh, settle })).toBe(true);
    expect(settled).toEqual([[fresh, record]]);
    const restored = path.join(fresh, `hmux/target/release/build/ring-${ID("3")}/build-script-build`);
    expect(fs.statSync(restored).mode & 0o777).toBe(keptMode(0o755));
    expect(fs.statSync(restored).mtimeMs).toBe(time.getTime());
    for (const file of [`deps/libzip-${ID("2")}.rlib`, `deps/libdure_app-${ID("1")}.rlib`, `.fingerprint/dure-app-${ID("1")}`])
      expect(fs.existsSync(path.join(fresh, "src-tauri/target/release", file))).toBe(true);
    expect(fs.existsSync(path.join(fresh, "src-tauri/target/release/dure"))).toBe(false);
    expect(fs.existsSync(path.join(fresh, "release-dependencies.json"))).toBe(false);
    // Nothing of the packing or the extraction stays beside the archive.
    expect(fs.readdirSync(path.dirname(archive))).toEqual(["dependencies.tar"]);
  });

  test("unpack leaves out an archive built with another toolchain, or one that names none", () => {
    const { root } = built();
    const archive = path.join(scratch(), "dependencies.tar");
    pack(archive, ["hmux", "src-tauri"], { root, names, toolchain: "darwin arm64; Apple clang version 17.0.0; SDK 15.5 24F74" });
    const fresh = scratch();
    const settle = () => {
      throw new Error("nothing is settled");
    };
    const toolchain = "darwin arm64; Apple clang version 17.0.3; SDK 15.5 24F74";
    expect(unpack(archive, ["hmux", "src-tauri"], { root: fresh, settle, toolchain })).toBe(false);
    expect(fs.readdirSync(fresh)).toEqual([]);
    expect(fs.readdirSync(path.dirname(archive))).toEqual(["dependencies.tar"]);

    // An archive from before the record named its toolchain.
    const unnamed = path.join(scratch(), "dependencies.tar");
    execFileSync("tar", ["-cf", unnamed, "-C", root, `hmux/target/release/.fingerprint/ring-${ID("3")}`]);
    expect(unpack(unnamed, ["hmux"], { root: fresh, settle })).toBe(false);
    expect(fs.readdirSync(fresh)).toEqual([]);

    // The first line of each tool's version, or that it is missing.
    const versions = { cc: "cc (Ubuntu 13.3.0) 13.3.0\nCopyright", ld: "GNU ld 2.42\nCopyright", xcrun: "15.5\n" };
    const read = (command) => {
      if (command === "ld" && process.platform === "darwin") throw new Error("not asked");
      if (!(command in versions)) throw new Error(`${command} is missing`);
      return versions[command];
    };
    const tail = process.platform === "darwin" ? "SDK 15.5 15.5" : "GNU ld 2.42";
    expect(buildToolchain(read)).toBe(`${process.platform} ${process.arch}; cc (Ubuntu 13.3.0) 13.3.0; ${tail}`);
    expect(buildToolchain(() => { throw new Error("missing"); })).toMatch(/; no cc; /);
  });

  test("pack writes no archive when there is nothing to keep", () => {
    const archive = path.join(scratch(), "dependencies.tar");
    expect(pack(archive, ["hmux"], { root: scratch(), names })).toBe(0);
    expect(fs.existsSync(archive)).toBe(false);
  });

  test("unpack refuses an archive with anything outside the named targets and extracts none of it", () => {
    const archive = path.join(scratch(), "dependencies.tar");
    pack(archive, ["hmux", "src-tauri"], { root: built().root, names });
    const fresh = scratch();
    expect(() => unpack(archive, ["src-tauri"], { root: fresh, settle: () => {} })).toThrow(
      /^the archive holds hmux\/target\/release\/.+, outside the Cargo targets$/,
    );
    expect(fs.readdirSync(fresh)).toEqual([]);

    const run = (command, args) => (args[0] === "-tf" ? "hmux/target/../../escape\n" : "");
    expect(() => unpack(archive, ["hmux"], { root: fresh, run })).toThrow("outside the Cargo targets");
  });

  test("an extraction that fails leaves no target behind, so Cargo compiles everything", () => {
    const folder = scratch();
    const archive = path.join(folder, "dependencies.tar");
    const fresh = scratch();
    const run = (command, args) => {
      if (args[0] === "-tf") return `hmux/target/release/deps/libserde-${ID("2")}.rlib\n`;
      write(args[3], [`hmux/target/release/deps/libserde-${ID("2")}.rlib`]);
      throw new Error("tar: truncated input");
    };
    expect(() => unpack(archive, ["hmux"], { root: fresh, run })).toThrow("truncated input");
    expect(fs.existsSync(path.join(fresh, "hmux/target"))).toBe(false);
    expect(fs.readdirSync(folder)).toEqual([]);
  });

  test("unpack leaves Cargo targets that exist already alone", () => {
    const fresh = scratch();
    write(fresh, ["hmux/target/release/dure"]);
    const run = () => {
      throw new Error("tar must not run");
    };
    expect(unpack("dependencies.tar", ["hmux"], { root: fresh, run })).toBe(false);
    expect(fs.existsSync(path.join(fresh, "hmux/target/release/dure"))).toBe(true);
  });
});

describe("settleFileTimes", () => {
  const SETTLED = new Date("2000-01-01T00:00:00Z").getTime();

  test("gives the files that are as at the archive's commit the old time, and every other one the time now", () => {
    const root = scratch();
    const outside = path.join(scratch(), "outside.rs");
    write(root, ["numbers/src/lib.rs", "numbers/src/table.rs", "words/src/lib.rs", "app/src/main.rs", "Cargo.toml", "Cargo.lock"]);
    write(path.dirname(outside), ["outside.rs"]);
    fs.symlinkSync(outside, path.join(root, "linked.rs"));
    // Cargo reads table.rs through this link, which may have led elsewhere.
    fs.symlinkSync("numbers/src/table.rs", path.join(root, "table.rs"));
    const commit = commitAll(root);
    fs.writeFileSync(path.join(root, "words/src/lib.rs"), "changed since");
    commitAll(root, "next");
    fs.writeFileSync(path.join(root, "app/src/main.rs"), "changed in this checkout");
    write(root, ["untracked.rs"]);
    const checkout = new Date(Math.floor(Date.now() / 1000) * 1000);
    const files = ["numbers/src/lib.rs", "numbers/src/table.rs", "app/src/main.rs", "Cargo.toml", "Cargo.lock", "untracked.rs", ".gitignore"];
    for (const file of [...files, outside]) fs.utimesSync(path.resolve(root, file), checkout, checkout);
    // A changed file that is older than the archive's units gets the time now as well.
    const old = new Date("2026-01-01T00:00:00Z");
    fs.utimesSync(path.join(root, "words/src/lib.rs"), old, old);
    const logs = [];
    // Cargo.lock differed from the commit when the units were built.
    expect(settleFileTimes(root, { commit, changed: ["Cargo.lock"] }, { log: (line) => logs.push(line) })).toBe(5);
    const time = (file) => fs.lstatSync(path.resolve(root, file)).mtimeMs;
    const all = [...files, "words/src/lib.rs", "linked.rs", "table.rs", outside];
    expect(Object.fromEntries(all.map((file) => [file, time(file) === SETTLED]))).toEqual({
      "numbers/src/lib.rs": true,
      "numbers/src/table.rs": false,
      "words/src/lib.rs": false,
      "app/src/main.rs": false,
      "Cargo.toml": true,
      "Cargo.lock": false,
      "untracked.rs": false,
      ".gitignore": true,
      "linked.rs": true,
      "table.rs": true,
      [outside]: false,
    });
    for (const file of ["words/src/lib.rs", "numbers/src/table.rs", "app/src/main.rs", "Cargo.lock"])
      expect(time(file)).toBeGreaterThanOrEqual(checkout.getTime());
    expect(time("untracked.rs")).toBe(checkout.getTime());
    expect(time(outside)).toBe(checkout.getTime());
    // Git's index has the old times, so git status need not read those files again.
    const stale = git(root, "diff-files", "--name-only").split("\n");
    expect(stale).toContain("app/src/main.rs");
    for (const file of ["numbers/src/lib.rs", "Cargo.toml", ".gitignore"]) expect(stale).not.toContain(file);
    expect(logs).toEqual([`5 files are as at ${commit} and get the old time; 4 others get the time now`]);
  });

  test("leaves every file its checkout time without a record, with a commit this checkout cannot be compared with, another .gitattributes or a changed link", () => {
    const root = scratch();
    write(root, ["numbers/src/lib.rs"]);
    const commit = commitAll(root);
    const checkout = new Date(Math.floor(Date.now() / 1000) * 1000);
    fs.utimesSync(path.join(root, "numbers/src/lib.rs"), checkout, checkout);
    const logs = [];
    const log = (line) => logs.push(line);
    for (const record of [null, { commit: "main", changed: [] }, { commit, changed: "Cargo.lock" }])
      expect(settleFileTimes(root, record, { log })).toBe(0);
    expect(settleFileTimes(root, { commit: "f".repeat(40), changed: [] }, { log })).toBe(0);
    // A folder of a checkout is not its top.
    expect(settleFileTimes(path.join(root, "numbers"), { commit, changed: [] }, { log })).toBe(0);
    // A changed link may lead outside the checkout, to a file of any time.
    fs.symlinkSync("numbers/src/lib.rs", path.join(root, "data.rs"));
    commitAll(root, "link");
    expect(settleFileTimes(root, { commit, changed: [] }, { log })).toBe(0);
    // Another .gitattributes may check the same commit out as other bytes.
    write(root, [".gitattributes"]);
    commitAll(root, "attributes");
    fs.utimesSync(path.join(root, "numbers/src/lib.rs"), checkout, checkout);
    expect(settleFileTimes(root, { commit, changed: [] }, { log })).toBe(0);
    expect(fs.statSync(path.join(root, "numbers/src/lib.rs")).mtimeMs).toBe(checkout.getTime());
    expect(logs).toEqual([
      ...Array(3).fill("Every file keeps its checkout time: the archive does not say which commit its units were built from"),
      `Every file keeps its checkout time: this checkout cannot be compared with ${"f".repeat(40)}`,
      `Every file keeps its checkout time: this checkout cannot be compared with ${commit}`,
      `Every file keeps its checkout time: the link data.rs changed since ${commit}, and may lead outside the checkout`,
      `Every file keeps its checkout time: .gitattributes changed since ${commit}`,
    ]);
  });
});

describe("a release that starts from the archive, with Cargo", () => {
  // The fixture's Cargo builds in its own target, as a release does, whatever
  // Cargo's own configuration says. Its output stays plain text, so the
  // Compiling and Fresh lines read below carry no color codes, even in a job
  // that sets CARGO_TERM_COLOR=always for every step. The fixture's workspace
  // lies outside the repository, whose rust-toolchain.toml then picks no Rust:
  // the fixture's Cargo and the one pack and unpack run keep the pinned Rust,
  // which a host with no rustup default needs.
  const rustToolchain = rustToolchainTestEnvironment();
  beforeAll(() => {
    for (const [key, value] of Object.entries(rustToolchain)) vi.stubEnv(key, value);
  });
  afterAll(() => vi.unstubAllEnvs());
  const environment = {
    ...Object.fromEntries(
      Object.entries(process.env).filter(
        ([name]) => !/^(CARGO_TARGET_DIR|CARGO_BUILD_.+|CARGO_INCREMENTAL|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|RUSTC_WRAPPER)$/.test(name),
      ),
    ),
    ...rustToolchain,
  };
  function cargo(root, ...args) {
    const env = { ...environment, CARGO_TARGET_DIR: path.join(root, "ws/target"), CARGO_TERM_COLOR: "never" };
    const result = spawnSync("cargo", args, { cwd: path.join(root, "ws"), encoding: "utf8", env });
    if (result.status !== 0) throw new Error(`cargo ${args.join(" ")} failed: ${result.error ?? result.stderr}`);
    return result.stderr;
  }
  // The crates Cargo compiled and the ones it took as they were.
  function build(root) {
    const units = { Compiling: [], Fresh: [] };
    for (const [, state, name] of cargo(root, "build", "--release", "--offline", "-v").matchAll(/^\s+(Compiling|Fresh) (\S+) v/gm))
      units[state].push(name);
    return { Compiling: units.Compiling.sort(), Fresh: units.Fresh.sort() };
  }
  const crate = (name, dependencies = "") =>
    `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${dependencies}`;
  function files(root, contents) {
    for (const [file, text] of Object.entries(contents)) {
      fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
      fs.writeFileSync(path.join(root, file), text);
    }
  }
  // app prints what numbers and words give; words' build script makes its
  // value from data.txt, which it watches. Returns the commit.
  function workspace(root) {
    files(root, {
      "ws/Cargo.toml": '[workspace]\nmembers = ["app", "numbers", "words"]\nresolver = "2"\n',
      "ws/app/Cargo.toml": crate("app", '\n[dependencies]\nnumbers = { path = "../numbers" }\nwords = { path = "../words" }\n'),
      "ws/app/src/main.rs": 'fn main() {\n    println!("{} {}", numbers::value(), words::value());\n}\n',
      "ws/numbers/Cargo.toml": crate("numbers"),
      "ws/numbers/src/lib.rs": "pub fn value() -> u32 {\n    1\n}\n",
      "ws/words/Cargo.toml": crate("words"),
      "ws/words/build.rs": [
        "fn main() {",
        '    println!("cargo:rerun-if-changed=data.txt");',
        '    let value = std::fs::read_to_string("data.txt").unwrap();',
        '    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());',
        '    std::fs::write(out.join("value.txt"), value.trim()).unwrap();',
        "}",
        "",
      ].join("\n"),
      "ws/words/data.txt": "one\n",
      "ws/words/src/lib.rs": 'pub fn value() -> &\'static str {\n    include_str!(concat!(env!("OUT_DIR"), "/value.txt"))\n}\n',
    });
    cargo(root, "generate-lockfile", "--offline");
    return commitAll(root);
  }
  const printed = (root) => execFileSync(path.join(root, "ws/target/release/app"), { encoding: "utf8" });
  // Each release checks out afresh from `source`, where the last one built,
  // and starts from an archive.
  function releases(parent, source) {
    const root = path.join(parent, "checkout");
    let count = 0;
    return (commit, archive, settle) => {
      if (fs.existsSync(root)) fs.renameSync(root, path.join(parent, `release-${++count}`));
      git(parent, "clone", "-q", source, root);
      git(root, "checkout", "-q", "--detach", commit);
      expect(unpack(archive, ["ws"], { root, ...(settle ? { settle } : {}) })).toBe(true);
      return build(root);
    };
  }
  function source(parent, root) {
    const moved = path.join(parent, "source");
    fs.renameSync(root, moved);
    return moved;
  }

  test("compiles a path crate whose file changed and what is built on it, and nothing else", () => {
    const parent = scratch();
    const root = path.join(parent, "checkout");
    const built = workspace(root);
    expect(build(root).Compiling).toEqual(["app", "numbers", "words"]);
    const archive = path.join(parent, "kept", "dependencies.tar");
    pack(archive, ["ws"], { root });
    fs.writeFileSync(path.join(root, "ws/numbers/src/lib.rs"), "pub fn value() -> u32 {\n    2\n}\n");
    const changed = commitAll(root, "numbers changes");
    const release = releases(parent, source(parent, root));

    expect(release(built, archive)).toEqual({ Compiling: [], Fresh: ["app", "numbers", "words"] });
    expect(release(changed, archive)).toEqual({ Compiling: ["app", "numbers"], Fresh: ["words"] });
    expect(printed(root)).toBe("2 one\n");
    // Without the commit, every file is new to Cargo.
    expect(release(changed, archive, (where) => settleFileTimes(where, null))).toEqual({
      Compiling: ["app", "numbers", "words"],
      Fresh: [],
    });
  });

  test("hands what it built on to the next release, without the programs", () => {
    const parent = scratch();
    const root = path.join(parent, "checkout");
    workspace(root);
    build(root);
    const first = path.join(parent, "kept", "first.tar");
    pack(first, ["ws"], { root });
    fs.writeFileSync(path.join(root, "ws/numbers/src/lib.rs"), "pub fn value() -> u32 {\n    2\n}\n");
    const numbers = commitAll(root, "numbers changes");
    const moved = source(parent, root);
    const release = releases(parent, moved);

    expect(release(numbers, first)).toEqual({ Compiling: ["app", "numbers"], Fresh: ["words"] });
    const second = path.join(parent, "kept", "second.tar");
    pack(second, ["ws"], { root, programs: new Set(["app"]) });
    fs.writeFileSync(path.join(moved, "ws/words/data.txt"), "two\n");
    const words = commitAll(moved, "words changes");

    expect(release(numbers, second)).toEqual({ Compiling: ["app"], Fresh: ["numbers", "words"] });
    expect(release(words, second)).toEqual({ Compiling: ["app", "words"], Fresh: ["numbers"] });
    expect(printed(root)).toBe("2 two\n");
  });

  test("runs a build script again whose watched file the build changed and wrote back", () => {
    const parent = scratch();
    const root = path.join(parent, "checkout");
    const built = workspace(root);
    build(root);
    fs.writeFileSync(path.join(root, "ws/words/data.txt"), "temporary\n");
    expect(build(root).Compiling).toEqual(["app", "words"]);
    git(root, "checkout", "--", "ws/words/data.txt");
    const archive = path.join(parent, "kept", "dependencies.tar");
    pack(archive, ["ws"], { root });
    const release = releases(parent, source(parent, root));

    expect(release(built, archive)).toEqual({ Compiling: ["app", "words"], Fresh: ["numbers"] });
    expect(printed(root)).toBe("1 one\n");
  });
});

describe("releaseDependencies", () => {
  const repository = "hebbianai/dure";
  const workflowSha = "9".repeat(40);
  const head = "d".repeat(40);
  const name = "release-dependencies-macos";
  const run = (id, changes = {}) => ({
    id,
    repository: { full_name: repository },
    path: ".github/workflows/release.yml",
    event: "workflow_dispatch",
    head_branch: "main",
    head_sha: head,
    ...changes,
  });
  const artifact = (runId, changes = {}) => ({ id: runId * 10, name, expired: false, workflow_run: { id: runId }, ...changes });
  const runsRoute = `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&per_page=30`;
  const artifactsRoute = (id) => `repos/${repository}/actions/runs/${id}/artifacts?name=${name}`;
  const compare = (sha) => `repos/${repository}/compare/${sha}...${workflowSha}`;
  // The release-selection record a release of its own workflow commit writes.
  const selection = (runId, changes = {}) => ({
    schemaVersion: 1,
    runId: String(runId),
    sourceRef: "main",
    workflowSha: head,
    sourceSha: head,
    tag: "v0.2.160",
    verification: "full",
    ...changes,
  });
  function find(runs, artifacts, { comparisons = {}, selections = {} } = {}) {
    const logs = [];
    const routes = {
      [runsRoute]: { workflow_runs: runs },
      ...Object.fromEntries(Object.entries(artifacts).map(([id, list]) => [artifactsRoute(id), { artifacts: list }])),
      [compare(head)]: { status: "ahead" },
      ...comparisons,
    };
    const read = (route) => {
      if (!(route in routes)) throw new Error(`unexpected read ${route}`);
      return routes[route];
    };
    const readSelection = (id) => {
      const record = id in selections ? selections[id] : selection(id);
      if (record instanceof Error) throw record;
      return record;
    };
    const found = releaseDependencies({
      name,
      read,
      readSelection,
      repository,
      runId: "500",
      workflowSha,
      log: (line) => logs.push(line),
    });
    return { found, logs };
  }

  test("takes the newest earlier release run of main that keeps the artifact", () => {
    const { found } = find([run(500), run(499), run(498)], { 499: [], 498: [artifact(498)] });
    expect(found).toEqual({ runId: "498", artifactId: "4980" });
  });

  test("uses nothing that is not a release.yml dispatch on protected main", () => {
    const tagSha = "e".repeat(40);
    const { found, logs } = find(
      [
        run(499, { path: ".github/workflows/linux-desktop.yml" }),
        run(498, { event: "pull_request" }),
        run(497, { head_branch: "agent/feature" }),
        run(496, { repository: { full_name: "someone/dure" } }),
        run(495, { head_sha: tagSha }),
      ],
      Object.fromEntries([499, 498, 497, 496, 495].map((id) => [id, [artifact(id)]])),
      { comparisons: { [compare(tagSha)]: { status: "diverged" } } },
    );
    expect(found).toBeNull();
    expect(logs).toEqual([
      `Not using ${name} of run 499: its run is not a release.yml dispatch on main`,
      `Not using ${name} of run 498: its run is not a release.yml dispatch on main`,
      `Not using ${name} of run 497: its run is not a release.yml dispatch on main`,
      `Not using ${name} of run 496: its run is not a release.yml dispatch on main`,
      `Not using ${name} of run 495: its run's workflow is not in protected main's history`,
      `No release run of main keeps ${name}; Cargo compiles every crate`,
    ]);
  });

  test("uses nothing a release of another source built, or a run whose selection can't be read", () => {
    const other = "f".repeat(40);
    const { found, logs } = find(
      [run(499), run(498), run(497), run(496)],
      Object.fromEntries([499, 498, 497, 496].map((id) => [id, [artifact(id)]])),
      {
        comparisons: { [`repos/${repository}/compare/${other}...${head}`]: { status: "diverged" } },
        selections: {
          499: selection(499, { sourceRef: "release/0.2", sourceSha: other }),
          498: selection(1),
          497: new Error("no release-selection artifact"),
        },
      },
    );
    expect(found).toEqual({ runId: "496", artifactId: "4960" });
    expect(logs.slice(0, 3)).toEqual([
      `Not using ${name} of run 499: its source is not in its workflow commit's history`,
      `Not using ${name} of run 498: its release-selection record is not of a release of its own workflow commit`,
      `Not using ${name} of run 497: its release-selection record cannot be read`,
    ]);
  });

  test("takes a Beta's archive of an older commit of main, which a Beta builds when main's head isn't checked yet", () => {
    const older = "c".repeat(40);
    const behind = "b".repeat(40);
    const { found, logs } = find([run(499), run(498)], { 499: [artifact(499)], 498: [artifact(498)] }, {
      comparisons: {
        [`repos/${repository}/compare/${behind}...${head}`]: { status: "behind" },
        [`repos/${repository}/compare/${older}...${head}`]: { status: "ahead" },
      },
      selections: {
        499: selection(499, { sourceSha: behind, verification: "beta" }),
        498: selection(498, { sourceSha: older, verification: "beta" }),
      },
    });
    expect(found).toEqual({ runId: "498", artifactId: "4980" });
    expect(logs[0]).toBe(`Not using ${name} of run 499: its source is not in its workflow commit's history`);
  });

  test("skips expired artifacts, other names and artifacts another run lists", () => {
    const { found } = find([run(499), run(498), run(497), run(496)], {
      499: [artifact(499, { expired: true })],
      498: [artifact(498, { name: "release-dependencies-linux-supply" })],
      497: [artifact(497, { workflow_run: { id: 1 } })],
      496: [artifact(496)],
    });
    expect(found).toEqual({ runId: "496", artifactId: "4960" });
  });

  test("throws when GitHub's run listing is not a list, so the step fails and the build compiles everything", () => {
    expect(() => find(undefined, {})).toThrow("the release run listing is not a list");
  });

  test("falls back to an earlier combined archive when no run keeps the slim per-job artifact yet", () => {
    const primary = "release-dependencies-macos-hmux";
    const fallback = "release-dependencies-macos";
    const logs = [];
    const routes = {
      [runsRoute]: { workflow_runs: [run(499), run(498)] },
      [`repos/${repository}/actions/runs/499/artifacts?name=${primary}`]: { artifacts: [] },
      [`repos/${repository}/actions/runs/498/artifacts?name=${primary}`]: { artifacts: [] },
      [`repos/${repository}/actions/runs/499/artifacts?name=${fallback}`]: { artifacts: [] },
      [`repos/${repository}/actions/runs/498/artifacts?name=${fallback}`]: {
        artifacts: [artifact(498, { name: fallback })],
      },
      [compare(head)]: { status: "ahead" },
    };
    const found = releaseDependencies({
      name: primary,
      fallbacks: [fallback],
      read: (route) => routes[route],
      readSelection: (id) => selection(id),
      repository,
      runId: "500",
      workflowSha,
      log: (line) => logs.push(line),
    });
    expect(found).toEqual({ runId: "498", artifactId: "4980", fallback: true });
    expect(logs).toEqual([`Using ${fallback} of release run 498`]);

    // Once a run keeps the slim artifact, it wins over a newer run's fallback.
    routes[`repos/${repository}/actions/runs/499/artifacts?name=${fallback}`] = {
      artifacts: [artifact(499, { name: fallback })],
    };
    routes[`repos/${repository}/actions/runs/498/artifacts?name=${primary}`] = {
      artifacts: [artifact(498, { name: primary, id: 4981 })],
    };
    const preferred = releaseDependencies({
      name: primary,
      fallbacks: [fallback],
      read: (route) => routes[route],
      readSelection: (id) => selection(id),
      repository,
      runId: "500",
      workflowSha,
      log: () => {},
    });
    expect(preferred).toEqual({ runId: "498", artifactId: "4981" });
  });

  test("unpack with allowed sibling targets extracts only the named workspace and still refuses unlisted paths", () => {
    const root = scratch();
    write(root, ["src-tauri/src/lib.rs", "hmux/Cargo.toml"]);
    commitAll(root);
    const old = new Date("2026-12-01T09:00:00Z");
    fs.utimesSync(path.join(root, "src-tauri/src/lib.rs"), old, old);
    unit(root, "src-tauri/target/release", `dure-app-${ID("1")}`, N("1"), [N("2"), N("3")]);
    compiled(root, "src-tauri/target/release", `dure-app-${ID("1")}`, ["src/lib.rs"], new Date("2026-12-01T10:00:00Z"));
    unit(root, "src-tauri/target/release", `zip-${ID("2")}`, N("2"));
    unit(root, "hmux/target/release", `ring-${ID("3")}`, N("3"));
    write(root, [
      `src-tauri/target/release/deps/libdure_app-${ID("1")}.rlib`,
      `src-tauri/target/release/deps/libzip-${ID("2")}.rlib`,
      `hmux/target/release/build/ring-${ID("3")}/build-script-build`,
    ]);
    const archive = path.join(scratch(), "dependencies.tar");
    pack(archive, ["hmux", "src-tauri"], { root, names: () => new Set(["dure-app", "dure_app"]) });

    const fresh = scratch();
    expect(unpack(archive, ["src-tauri"], { root: fresh, settle: () => {}, allowed: ["hmux", "crates/dure-app"] })).toBe(true);
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/deps/libzip-${ID("2")}.rlib`))).toBe(true);
    expect(fs.existsSync(path.join(fresh, "hmux/target"))).toBe(false);

    // Unlisted targets are still rejected whole.
    const rejected = scratch();
    expect(() => unpack(archive, ["src-tauri"], { root: rejected, settle: () => {}, allowed: ["crates/dure-app"] })).toThrow(
      /^the archive holds hmux\/target\/release\/.+, outside the Cargo targets$/,
    );
    expect(fs.readdirSync(rejected)).toEqual([]);
  });
});
