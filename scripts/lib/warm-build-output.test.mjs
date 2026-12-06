import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GIB } from "./disk-space.mjs";
import {
  describeWarmBuildOutput,
  isWarmCargoTarget,
  observeWarmBuildOutput,
} from "./warm-build-output.mjs";

const CARGO_TAG =
  "Signature: 8a477f597d28d172789f06886806bc55\n" +
  "# This file is a cache directory tag created by cargo.\n" +
  "# For information about cache directory tags see https://bford.info/cachedir/\n";

let checkout;
beforeEach(() => {
  checkout = mkdtempSync(join(tmpdir(), "dure-warm-output-"));
});
afterEach(() => {
  rmSync(checkout, { recursive: true, force: true });
});

function write(path, text = "") {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, text);
}

/** The layout cargo leaves: its tag, then each unit's dep-info under `deps/`
 * and, once a final artifact is linked, that artifact's dep-info beside it. */
function cargoTarget(workspace, { tag = CARGO_TAG, linked = ["debug/dure.d"] } = {}) {
  const target = join(checkout, workspace, "target");
  if (tag !== null) write(join(target, "CACHEDIR.TAG"), tag);
  write(join(target, "debug", ".fingerprint", "serde-1", "lib-serde"), "fingerprint");
  write(join(target, "debug", "deps", "libserde-1.rlib"), "rlib");
  write(join(target, "debug", "deps", "serde-1.d"), "dep-info");
  for (const artifact of linked) write(join(target, artifact), "dep-info");
  return target;
}

const measureEach = (bytes) => vi.fn((paths) => paths.map((path) => ({ path, bytes })));

describe("isWarmCargoTarget", () => {
  it("credits a target a cargo build completed in, in either profile layout", () => {
    expect(isWarmCargoTarget(cargoTarget("src-tauri"))).toBe(true);
    expect(isWarmCargoTarget(cargoTarget("hmux", {
      linked: ["aarch64-apple-darwin/release/hmux-runtime.d"],
    }))).toBe(true);
  });

  it("counts a missing target as fresh", () => {
    expect(isWarmCargoTarget(join(checkout, "src-tauri", "target"))).toBe(false);
  });

  it("counts a partial target an interrupted build left as fresh", () => {
    // Dependencies compiled, every unit's dep-info under deps/, no artifact.
    expect(isWarmCargoTarget(cargoTarget("src-tauri", { linked: [] }))).toBe(false);
  });

  it("counts a corrupt or foreign target as fresh", () => {
    expect(isWarmCargoTarget(cargoTarget("untagged", { tag: null }))).toBe(false);
    expect(isWarmCargoTarget(cargoTarget("other-tool", {
      tag: "Signature: 8a477f597d28d172789f06886806bc55\n# created by another tool\n",
    }))).toBe(false);
    expect(isWarmCargoTarget(cargoTarget("garbled", { tag: "not a tag" }))).toBe(false);
    expect(isWarmCargoTarget(cargoTarget("oversized", {
      tag: CARGO_TAG + "#".repeat(2048),
    }))).toBe(false);
    const file = join(checkout, "file", "target");
    write(file, "not a directory");
    expect(isWarmCargoTarget(file)).toBe(false);
  });

  it("does not credit a link to another build's target", () => {
    const shared = cargoTarget("shared");
    mkdirSync(join(checkout, "src-tauri"));
    symlinkSync(shared, join(checkout, "src-tauri", "target"), "dir");
    expect(isWarmCargoTarget(join(checkout, "src-tauri", "target"))).toBe(false);
  });
});

describe("observeWarmBuildOutput", () => {
  it("counts only the listed workspaces' warm targets, at their measured size", () => {
    cargoTarget("src-tauri");
    cargoTarget("crates/dure-app");
    cargoTarget("hmux", { linked: [] });
    cargoTarget("mobile/src-tauri");
    const measure = measureEach(4 * GIB);
    const warm = observeWarmBuildOutput({
      checkout,
      workspaces: ["hmux", "src-tauri", "crates/dure-app"],
      environment: {},
      measure,
    });
    expect(measure).toHaveBeenCalledWith([
      join(checkout, "src-tauri", "target"),
      join(checkout, "crates", "dure-app", "target"),
    ]);
    expect(warm).toEqual({
      bytes: 8 * GIB,
      targets: [
        { path: "src-tauri/target", bytes: 4 * GIB },
        { path: "crates/dure-app/target", bytes: 4 * GIB },
      ],
      redirect: null,
    });
    expect(describeWarmBuildOutput(warm)).toBe(
      "8.0 GiB warm output in src-tauri/target, crates/dure-app/target",
    );
  });

  it("counts a fresh checkout and a class without cargo workspaces as nothing", () => {
    for (const workspaces of [["src-tauri"], []]) {
      const warm = observeWarmBuildOutput({
        checkout, workspaces, environment: {}, measure: measureEach(GIB),
      });
      expect(warm).toEqual({ bytes: 0, targets: [], redirect: null });
      expect(describeWarmBuildOutput(warm)).toBe("no warm cargo output");
    }
  });

  it("counts a target it could not measure as fresh", () => {
    cargoTarget("src-tauri");
    expect(observeWarmBuildOutput({
      checkout, workspaces: ["src-tauri"], environment: {}, measure: () => [],
    })).toEqual({ bytes: 0, targets: [], redirect: null });
  });

  it("counts nothing when cargo output is redirected out of the checkout", () => {
    cargoTarget("src-tauri");
    for (const name of ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"]) {
      const measure = measureEach(GIB);
      const warm = observeWarmBuildOutput({
        checkout, workspaces: ["src-tauri"], environment: { [name]: "/shared/target" }, measure,
      });
      expect(warm).toEqual({ bytes: 0, targets: [], redirect: name });
      expect(measure).not.toHaveBeenCalled();
      expect(describeWarmBuildOutput(warm)).toBe(
        `no warm output counted, ${name} moves cargo output elsewhere`,
      );
    }
  });

  it.skipIf(process.platform === "win32")("measures a real warm target on disk", () => {
    const target = cargoTarget("src-tauri");
    write(join(target, "debug", "deps", "libdure.rlib"), "x".repeat(256 * 1024));
    const warm = observeWarmBuildOutput({ checkout, workspaces: ["src-tauri"], environment: {} });
    expect(warm.targets.map(({ path }) => path)).toEqual(["src-tauri/target"]);
    expect(warm.bytes).toBeGreaterThanOrEqual(256 * 1024);
  });
});
