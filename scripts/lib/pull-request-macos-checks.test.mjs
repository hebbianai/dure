import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { HOSTED_MACOS_JOBS, RUST_JOB_SCOPES } from "../public-ci.mjs";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import {
  MACOS_EVERYWHERE_LABEL,
  MACOS_LABEL,
  MACOS_MODULE_FILES,
  MACOS_SIGNING_PATHS,
  howToAskForMacosChecks,
  macosRequest,
  onlyMacCanCheck,
} from "./pull-request-macos-checks.mjs";
import { classifyChangedPaths } from "./push-gate-scope.mjs";
import { declaredModules, moduleFiles } from "./rust-module-conditions.mjs";
import { particularToWindows } from "./windows-installer-paths.mjs";

const root = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const tracked = execFileSync("git", ["ls-files", "-z"], {
  cwd: root,
  env: withoutLocalGitOverrides(),
  encoding: "utf8",
  maxBuffer: 32 * 1024 * 1024,
}).split("\0").filter((path) => path && existsSync(join(root, path)));
const read = (path) => readFileSync(join(root, path), "utf8");
const checkedOnMacos = (path) => {
  const scopes = classifyChangedPaths([path]);
  return HOSTED_MACOS_JOBS.some((job) => RUST_JOB_SCOPES[job].some((scope) => scopes.includes(scope)));
};

/**
 * The Rust files that are, or contain, a module whose every declaration meets
 * `only`. A file below such a module counts as well.
 */
function filesWithModulesOnlyFor(only) {
  const containing = new Set();
  const declared = new Map();
  for (const file of tracked.filter((path) => path.endsWith(".rs"))) {
    const stem = basename(file, ".rs");
    // A crate root's and mod.rs's modules stand beside it, another file's in the
    // folder of its name. #[path] is relative to the file itself.
    const beside = ["lib", "main", "mod"].includes(stem) || /\/(?:bin|examples|tests)$/.test(dirname(file));
    const folder = beside ? dirname(file) : join(dirname(file), stem);
    for (const module of declaredModules(read(file))) {
      const { inline, conditions } = module;
      if (inline) {
        if (only.test(conditions)) containing.add(file);
        continue;
      }
      const target = moduleFiles(module, dirname(file), folder).find((candidate) => existsSync(join(root, candidate)));
      if (target) declared.set(target, [...(declared.get(target) ?? []), { file, conditions }]);
    }
  }
  const gated = new Set();
  for (let size = -1; size !== gated.size; ) {
    size = gated.size;
    for (const [target, declarations] of declared) {
      if (declarations.every(({ file, conditions }) => gated.has(file) || only.test(conditions))) gated.add(target);
    }
  }
  return [...new Set([...gated, ...containing])].sort();
}

describe("what only a Mac can check", () => {
  it("lists every Rust file with a module that exists only in a macOS build", () => {
    const files = filesWithModulesOnlyFor(/^(?!.*"linux").*(?<!not\()target_os = "macos"/).filter(checkedOnMacos);
    // A new one belongs in MACOS_MODULE_FILES, or its pull requests never see a Mac.
    expect(files).toEqual([...MACOS_MODULE_FILES]);
    expect(files.length).toBeGreaterThan(5);
  });

  it("lists every script that signs, notarizes or verifies the macOS app", () => {
    const tools = /\b(?:codesign|notarytool|stapler|spctl|security (?:import|create-keychain|find-identity))\b/;
    const scripts = tracked.filter(
      (path) => /^scripts\/(?!qa\/)[^ ]+\.(?:mjs|sh)$/.test(path) && !/\.test\.mjs$|\/ios-/.test(path) && tools.test(read(path)),
    );
    expect(scripts.filter((path) => !onlyMacCanCheck(path))).toEqual([]);
    for (const path of MACOS_SIGNING_PATHS) expect(existsSync(join(root, path)), path).toBe(true);
  });

  it("covers native sources, entitlements, the release and the Ghostty pin", () => {
    const pin = read("scripts/ensure-ghostty-vt-proof.mjs").match(/GHOSTTY_SOURCE_SHA256 =\s*"([0-9a-f]{64})"/)[1];
    const pinned = tracked.filter((path) => /\.(?:mjs|rs|zig|toml|sh|yml)$/.test(path) && read(path).includes(pin));
    expect(pinned.length).toBeGreaterThan(1);
    const native = tracked.filter((path) => /\.(?:c|entitlements|h|m|mm|swift)$/.test(path) && checkedOnMacos(path) && !path.startsWith("mobile/"));
    expect(native.length).toBeGreaterThan(0);
    for (const path of [
      ...pinned,
      ...native,
      "src-tauri/dure.entitlements",
      ".github/workflows/release.yml",
      ".github/workflows/release-build-rehearsal.yml",
      "scripts/release-public.mjs",
      "scripts/lib/release-gate.mjs",
    ]) {
      expect(onlyMacCanCheck(path), path).toBe(true);
    }
  });

  it("leaves everything else to the merge queue", () => {
    for (const path of [
      "src-tauri/src/lib.rs",
      "src-tauri/src/durable_window_exit.rs",
      "hmux/crates/hmux-host/src/lib.rs",
      "hmux/Cargo.lock",
      "crates/dure-app/src/lib.rs",
      ".github/workflows/public-repository.yml",
      "scripts/release-gate.test.mjs",
      // The iOS app, which no check here builds.
      "mobile/src-tauri/gen/apple/Sources/dure-mobile/main.mm",
      "mobile/src-tauri/gen/apple/dure-mobile_iOS/dure-mobile_iOS.entitlements",
    ]) {
      expect(onlyMacCanCheck(path), path).toBe(false);
    }
  });
});

describe("what is particular to Windows", () => {
  it("covers every Rust file with a module that exists only in a Windows build", () => {
    const files = filesWithModulesOnlyFor(/^(?!.*\bunix\b).*(?<!not\()\bwindows\b/).filter((path) => !/_tests?\.rs$/.test(path));
    expect(files.length).toBeGreaterThan(5);
    expect(files.filter((path) => !particularToWindows(path))).toEqual([]);
    // The app's other crate root, lib.rs, leaves Windows out.
    expect(read("src-tauri/src/lib.rs")).toMatch(/^#!\[cfg\(not\(windows\)\)\]/m);
    expect(files).toContain("src-tauri/src/main.rs");
  });

  it("covers the scripts its workflow runs, and not the app in general", () => {
    const workflow = read(".github/workflows/windows-desktop.yml");
    const scripts = [...workflow.matchAll(/scripts[\\/][\w\\/.-]+\.(?:mjs|ps1|sh)/g)].map(([path]) => path.replaceAll("\\", "/"));
    // These decide whether to build; they are no part of a build.
    const decide = ["scripts/lib/windows-installer-paths.mjs", "scripts/windows-installer-plan.mjs"];
    expect(scripts).toEqual(expect.arrayContaining(decide));
    for (const path of scripts.filter((path) => !decide.includes(path))) expect(particularToWindows(path), path).toBe(true);
    for (const path of ["src-tauri/src/lib.rs", "src/app.ts", "hmux/crates/hmux-host/src/lib.rs", "src-tauri/src/window.rs"]) {
      expect(particularToWindows(path), path).toBe(false);
    }
  });
});

describe("asking for the macOS checks on a pull request", () => {
  const notFound = () => Object.assign(new Error("gh failed"), { stderr: "gh: Not Found (HTTP 404)" });
  const request = ({ labels = [], state = "open", everywhere = false, fail = null }) =>
    macosRequest({
      repository: "hebbianai/dure",
      pullRequest: 7,
      api: (route) => {
        if (fail && route.includes(fail)) throw Object.assign(new Error("gh failed"), { stderr: "gh: Server Error (HTTP 502)\n" });
        if (route === "repos/hebbianai/dure/issues/7") return { state, labels: labels.map((name) => ({ name })) };
        if (route === `repos/hebbianai/dure/labels/${encodeURIComponent(MACOS_EVERYWHERE_LABEL)}` && everywhere) return {};
        throw notFound();
      },
    });

  it("takes the label on the pull request, or the switch on the repository", () => {
    expect(request({})).toBeNull();
    expect(request({ labels: ["bug", "ci: urgent"] })).toBeNull();
    expect(request({ labels: ["bug", "CI: macOS"] })).toContain(`"${MACOS_LABEL}"`);
    expect(request({ everywhere: true })).toContain(`"${MACOS_EVERYWHERE_LABEL}"`);
  });

  it("tells a fork's author to ask, and anyone else how to ask themselves", () => {
    // Only write access can set a label or start a run on a branch here, and a
    // label set after a run started counts only for a new run or a rerun of all jobs.
    const fork = howToAskForMacosChecks({ fromFork: true, workflow: "public-repository.yml" });
    expect(fork).toBe(`ask a maintainer in a comment: they set the label \`${MACOS_LABEL}\`, then re-run all jobs of this run`);
    const branch = howToAskForMacosChecks({ fromFork: false, workflow: "public-repository.yml" });
    expect(branch).toContain(`set the label \`${MACOS_LABEL}\`, then push again or re-run all jobs of this run`);
    expect(branch).toContain("`gh workflow run public-repository.yml --ref <branch>`");
  });

  it("runs them when the labels can't be read", () => {
    expect(request({ fail: "/issues/" })).toBe("its labels could not be read (gh: Server Error (HTTP 502))");
    expect(request({ fail: "/labels/" })).toContain("could not be read");
  });
});
