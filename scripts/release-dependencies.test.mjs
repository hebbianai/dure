import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import {
  KEEP_DAYS,
  dependencyEntries,
  ownCrateNames,
  pack,
  releaseDependencies,
  unpack,
} from "./release-dependencies.mjs";

const HASH = "0123456789abcdef";
const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.parse("2026-12-20T12:00:00Z");

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
function scratch() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-dependencies-"));
  roots.push(root);
  return root;
}
// Writes `files` (relative path → age in days) under `root`, each with that
// modification time, and the folders of the deepest ones with it too.
function tree(root, files) {
  for (const [file, days] of Object.entries(files)) {
    const full = path.join(root, file);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, file);
    const time = new Date(NOW - days * DAY);
    fs.utimesSync(full, time, time);
    fs.utimesSync(path.dirname(full), time, time);
  }
}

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

  test("keeps the third-party units of every profile, also nested ones, and nothing else", () => {
    const root = scratch();
    tree(root, {
      [`ws/target/release/.fingerprint/serde-${HASH}/lib-serde.json`]: 1,
      [`ws/target/release/.fingerprint/dure-app-${HASH}/lib-dure_app.json`]: 1,
      [`ws/target/release/build/ring-${HASH}/out/ring.o`]: 1,
      [`ws/target/release/build/dure-app-${HASH}/build-script-build`]: 1,
      [`ws/target/release/deps/libserde-${HASH}.rlib`]: 1,
      [`ws/target/release/deps/serde-${HASH}.d`]: 1,
      [`ws/target/release/deps/libdure_app-${HASH}.rlib`]: 1,
      [`ws/target/release/deps/dure-${HASH}`]: 1,
      "ws/target/release/dure": 1,
      "ws/target/release/bundle/macos/Dure.app/Contents/Info.plist": 1,
      [`ws/target/release/incremental/serde-${HASH}/s-1/dep-graph.bin`]: 1,
      [`ws/target/remote-build/x86_64-unknown-linux-musl/release/.fingerprint/ring-${HASH}/lib-ring`]: 1,
      [`ws/target/remote-build/x86_64-unknown-linux-musl/release/deps/libring-${HASH}.rlib`]: 1,
      // A folder that only looks like a profile: it has no .fingerprint.
      "ws/target/ghostty/build/deps/vt.o": 1,
      "ws/target/CACHEDIR.TAG": 1,
    });
    expect(dependencyEntries(root, "ws/target", own, NOW)).toEqual([
      `ws/target/release/.fingerprint/serde-${HASH}`,
      `ws/target/release/build/ring-${HASH}`,
      `ws/target/release/deps/libserde-${HASH}.rlib`,
      `ws/target/release/deps/serde-${HASH}.d`,
      `ws/target/remote-build/x86_64-unknown-linux-musl/release/.fingerprint/ring-${HASH}`,
      `ws/target/remote-build/x86_64-unknown-linux-musl/release/deps/libring-${HASH}.rlib`,
    ]);
  });

  test(`leaves out what no build compiled again for ${KEEP_DAYS} days, judging a unit's folder by its files too`, () => {
    const root = scratch();
    tree(root, {
      [`ws/target/release/deps/libserde-${HASH}.rlib`]: KEEP_DAYS + 1,
      [`ws/target/release/deps/libsyn-${HASH}.rlib`]: KEEP_DAYS - 1,
      [`ws/target/release/.fingerprint/syn-${HASH}/lib-syn.json`]: KEEP_DAYS + 1,
      [`ws/target/release/.fingerprint/syn-${HASH}/invoked.timestamp`]: 0,
      [`ws/target/release/.fingerprint/serde-${HASH}/lib-serde.json`]: KEEP_DAYS + 1,
    });
    fs.utimesSync(
      path.join(root, `ws/target/release/.fingerprint/syn-${HASH}`),
      new Date(NOW - (KEEP_DAYS + 1) * DAY),
      new Date(NOW - (KEEP_DAYS + 1) * DAY),
    );
    expect(dependencyEntries(root, "ws/target", own, NOW)).toEqual([
      `ws/target/release/.fingerprint/syn-${HASH}`,
      `ws/target/release/deps/libsyn-${HASH}.rlib`,
    ]);
  });

  test("finds nothing where no Cargo target is", () => {
    expect(dependencyEntries(scratch(), "ws/target", own, NOW)).toEqual([]);
  });
});

describe("pack and unpack", () => {
  const names = () => new Set(["dure-app", "dure_app"]);

  test("bring the third-party units back with their times and modes, and nothing of the workspace's own", () => {
    const built = scratch();
    tree(built, {
      [`hmux/target/release/.fingerprint/serde-${HASH}/lib-serde.json`]: 2,
      [`hmux/target/release/build/ring-${HASH}/build-script-build`]: 2,
      [`src-tauri/target/release/deps/libdure_app-${HASH}.rlib`]: 0,
      [`src-tauri/target/release/.fingerprint/dure-app-${HASH}/lib-dure_app.json`]: 0,
      [`src-tauri/target/release/.fingerprint/zip-${HASH}/lib-zip.json`]: 3,
    });
    const script = path.join(built, `hmux/target/release/build/ring-${HASH}/build-script-build`);
    fs.chmodSync(script, 0o755);
    const archive = path.join(scratch(), "dependencies.tar");
    expect(pack(archive, ["hmux", "src-tauri"], { root: built, now: NOW, names })).toBe(3);
    expect(fs.existsSync(`${archive}.list`)).toBe(false);

    const fresh = scratch();
    expect(unpack(archive, ["hmux", "src-tauri"], { root: fresh })).toBe(true);
    const restored = path.join(fresh, `hmux/target/release/build/ring-${HASH}/build-script-build`);
    expect(fs.statSync(restored).mode & 0o777).toBe(0o755);
    expect(fs.statSync(restored).mtimeMs).toBe(fs.statSync(script).mtimeMs);
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/.fingerprint/zip-${HASH}/lib-zip.json`))).toBe(true);
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/deps/libdure_app-${HASH}.rlib`))).toBe(false);
    expect(fs.existsSync(path.join(fresh, `src-tauri/target/release/.fingerprint/dure-app-${HASH}`))).toBe(false);
  });

  test("pack writes no archive when there is nothing to keep", () => {
    const archive = path.join(scratch(), "dependencies.tar");
    expect(pack(archive, ["hmux"], { root: scratch(), now: NOW, names })).toBe(0);
    expect(fs.existsSync(archive)).toBe(false);
  });

  test("unpack refuses an archive with anything outside the named targets and extracts none of it", () => {
    const built = scratch();
    tree(built, {
      [`hmux/target/release/.fingerprint/serde-${HASH}/lib-serde.json`]: 1,
      [`hmux/target/release/deps/libserde-${HASH}.rlib`]: 1,
    });
    const archive = path.join(scratch(), "dependencies.tar");
    expect(pack(archive, ["hmux"], { root: built, now: NOW, names })).toBe(2);
    const fresh = scratch();
    expect(() => unpack(archive, ["src-tauri"], { root: fresh })).toThrow(
      /^the archive holds hmux\/target\/release\/.+, outside the Cargo targets$/,
    );
    expect(fs.readdirSync(fresh)).toEqual([]);

    const run = (command, args) => (args[0] === "-tf" ? "hmux/target/../../escape\n" : "");
    expect(() => unpack(archive, ["hmux"], { root: fresh, run })).toThrow("outside the Cargo targets");
  });

  test("unpack removes what it extracted when extracting fails, so Cargo compiles everything", () => {
    const fresh = scratch();
    const run = (command, args) => {
      if (args[0] === "-tf") return `hmux/target/release/deps/libserde-${HASH}.rlib\n`;
      tree(fresh, { [`hmux/target/release/deps/libserde-${HASH}.rlib`]: 0 });
      throw new Error("tar: truncated input");
    };
    expect(() => unpack("dependencies.tar", ["hmux"], { root: fresh, run })).toThrow("truncated input");
    expect(fs.existsSync(path.join(fresh, "hmux/target"))).toBe(false);
  });

  test("unpack leaves Cargo targets that exist already alone", () => {
    const fresh = scratch();
    tree(fresh, { "hmux/target/release/dure": 0 });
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
  const name = "release-dependencies-macos";
  const run = (id, changes = {}) => ({
    id,
    repository: { full_name: repository },
    path: ".github/workflows/release.yml",
    event: "workflow_dispatch",
    head_branch: "main",
    head_sha: "d".repeat(40),
    ...changes,
  });
  const artifact = (runId, changes = {}) => ({ id: runId * 10, name, expired: false, workflow_run: { id: runId }, ...changes });
  const runsRoute = `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&per_page=30`;
  const artifactsRoute = (id) => `repos/${repository}/actions/runs/${id}/artifacts?name=${name}`;
  const compare = (sha) => `repos/${repository}/compare/${sha}...${workflowSha}`;
  function find(runs, artifacts, comparisons = {}) {
    const logs = [];
    const routes = {
      [runsRoute]: { workflow_runs: runs },
      ...Object.fromEntries(Object.entries(artifacts).map(([id, list]) => [artifactsRoute(id), { artifacts: list }])),
      [compare("d".repeat(40))]: { status: "ahead" },
      ...comparisons,
    };
    const read = (route) => {
      if (!(route in routes)) throw new Error(`unexpected read ${route}`);
      return routes[route];
    };
    const found = releaseDependencies({ name, read, repository, runId: "500", workflowSha, log: (line) => logs.push(line) });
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
      { [compare(tagSha)]: { status: "diverged" } },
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
