import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import { dependencyEntries, ownCrateNames, pack, releaseDependencies, unpack } from "./release-dependencies.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
function scratch() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-dependencies-"));
  roots.push(root);
  return root;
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
function unit(root, profile, name, number, dependencies = []) {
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
}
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

describe("dependencyEntries", () => {
  const own = new Set(["dure-app", "dure_app", "dure"]);
  const host = "ws/target/release";
  const musl = "ws/target/remote-build/x86_64-unknown-linux-musl/release";

  test("keeps the third-party units the own crates were built from, through other units and across profiles", () => {
    const root = scratch();
    // dure-app (musl) uses serde (musl), which uses the serde_derive proc
    // macro (host) and its build script's run (musl); that run uses the
    // script's compiled unit (host), which uses cc (host).
    unit(root, musl, `dure-app-${ID("1")}`, N("1"), [N("2")]);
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
    write(root, [
      `${musl}/deps/libserde-${ID("2")}.rlib`,
      `${musl}/deps/serde-${ID("2")}.d`,
      `${musl}/deps/libserde-${ID("7")}.rlib`,
      `${musl}/deps/libdure_app-${ID("1")}.rlib`,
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
        `${musl}/.fingerprint/serde-${ID("2")}`,
        `${musl}/.fingerprint/serde-${ID("4")}`,
        `${musl}/build/serde-${ID("4")}`,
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

  test("keeps nothing when no own crate was built, and finds nothing where no Cargo target is", () => {
    const root = scratch();
    unit(root, host, `serde-${ID("2")}`, N("2"));
    write(root, [`${host}/deps/libserde-${ID("2")}.rlib`]);
    expect(dependencyEntries(root, ["ws/target"], own)).toEqual([]);
    expect(dependencyEntries(scratch(), ["ws/target"], own)).toEqual([]);
  });
});

describe("pack and unpack", () => {
  const names = () => new Set(["dure-app", "dure_app"]);
  function built() {
    const root = scratch();
    unit(root, "src-tauri/target/release", `dure-app-${ID("1")}`, N("1"), [N("2"), N("3")]);
    unit(root, "src-tauri/target/release", `zip-${ID("2")}`, N("2"));
    unit(root, "hmux/target/release", `ring-${ID("3")}`, N("3"));
    write(root, [
      `src-tauri/target/release/deps/libdure_app-${ID("1")}.rlib`,
      `src-tauri/target/release/deps/libzip-${ID("2")}.rlib`,
      `hmux/target/release/build/ring-${ID("3")}/build-script-build`,
    ]);
    return root;
  }

  test("bring the third-party units back with their times and modes, and nothing of the workspace's own", () => {
    const root = built();
    const script = path.join(root, `hmux/target/release/build/ring-${ID("3")}/build-script-build`);
    fs.chmodSync(script, 0o755);
    const time = new Date("2026-12-01T10:00:00Z");
    fs.utimesSync(script, time, time);
    const archive = path.join(scratch(), "dependencies.tar");
    // One workspace's own crate may be built from another's third-party units.
    expect(pack(archive, ["hmux", "src-tauri"], { root, names })).toBe(4);
    expect(fs.existsSync(`${archive}.list`)).toBe(false);

    const fresh = scratch();
    expect(unpack(archive, ["hmux", "src-tauri"], { root: fresh })).toBe(true);
    const restored = path.join(fresh, `hmux/target/release/build/ring-${ID("3")}/build-script-build`);
    expect(fs.statSync(restored).mode & 0o777).toBe(0o755);
    expect(fs.statSync(restored).mtimeMs).toBe(time.getTime());
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/deps/libzip-${ID("2")}.rlib`))).toBe(true);
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/deps/libdure_app-${ID("1")}.rlib`))).toBe(false);
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/.fingerprint/dure-app-${ID("1")}`))).toBe(false);
    // Nothing of the extraction stays beside the archive.
    expect(fs.readdirSync(path.dirname(archive))).toEqual(["dependencies.tar"]);
  });

  test("pack writes no archive when there is nothing to keep", () => {
    const archive = path.join(scratch(), "dependencies.tar");
    expect(pack(archive, ["hmux"], { root: scratch(), names })).toBe(0);
    expect(fs.existsSync(archive)).toBe(false);
  });

  test("unpack refuses an archive with anything outside the named targets and extracts none of it", () => {
    const archive = path.join(scratch(), "dependencies.tar");
    pack(archive, ["hmux", "src-tauri"], { root: built(), names });
    const fresh = scratch();
    expect(() => unpack(archive, ["src-tauri"], { root: fresh })).toThrow(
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
    const { found, logs } = find(
      [run(499), run(498), run(497), run(496)],
      Object.fromEntries([499, 498, 497, 496].map((id) => [id, [artifact(id)]])),
      {
        selections: {
          499: selection(499, { sourceRef: "release/0.2", sourceSha: "f".repeat(40) }),
          498: selection(1),
          497: new Error("no release-selection artifact"),
        },
      },
    );
    expect(found).toEqual({ runId: "496", artifactId: "4960" });
    expect(logs.slice(0, 3)).toEqual([
      `Not using ${name} of run 499: its release-selection record is not of a release of its own workflow commit`,
      `Not using ${name} of run 498: its release-selection record is not of a release of its own workflow commit`,
      `Not using ${name} of run 497: its release-selection record cannot be read`,
    ]);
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
});
