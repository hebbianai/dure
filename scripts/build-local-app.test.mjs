import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, posix } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test, vi } from "vitest";
import { buildLocalApp } from "./build-local-app.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

test.each([true, false])("the macOS build prepares its native library before packaging (input present: %s)", (inputPresent) => {
  const root = mkdtempSync(join(tmpdir(), "dure-macos-preparation-"));
  try {
    const bin = join(root, "bin");
    const scripts = join(root, "scripts");
    const packageRoot = join(root, "node_modules", "serve-sim");
    const native = join(packageRoot, "dist", "native");
    for (const directory of [bin, scripts, native]) mkdirSync(directory, { recursive: true });
    const receipt = join(root, "stages.log");
    const library = join(root, "src-tauri", "resources", "mobile-runtime", "serve-sim-native.dylib");
    const bytes = "fixture native library";
    writeFileSync(join(packageRoot, "package.json"), JSON.stringify({
      name: "serve-sim", type: "module", exports: { "./middleware": "./dist/middleware.mjs" },
    }));
    writeFileSync(join(packageRoot, "dist", "middleware.mjs"), "");
    if (inputPresent) writeFileSync(join(native, "serve-sim-native.node"), bytes);
    copyFileSync(fileURLToPath(new URL("./stage-mobile-runtime.mjs", import.meta.url)), join(scripts, "stage-mobile-runtime.mjs"));
    const build = `const fs = require('node:fs');
if (process.argv.slice(2).join(' ') !== 'build') throw new Error('unexpected package command');
if (fs.readFileSync(${JSON.stringify(library)}, 'utf8') !== ${JSON.stringify(bytes)}) throw new Error('native library was not staged');
fs.appendFileSync(process.env.DURE_TEST_RECEIPT, 'build\\n');\n`;
    if (process.platform === "win32") {
      writeFileSync(join(bin, "pnpm-fixture.cjs"), build);
      writeFileSync(join(bin, "pnpm.cmd"), `@"${process.execPath}" "%~dp0pnpm-fixture.cjs" %*\r\n`);
    } else {
      writeFileSync(join(bin, "pnpm"), `#!/usr/bin/env node\n${build}`, { mode: 0o755 });
    }
    // macOS builds with the common command; `pnpm build` stages the CLI itself.
    const macos = JSON.parse(readFileSync(new URL("../src-tauri/tauri.macos.conf.json", import.meta.url), "utf8"));
    expect(macos.build?.beforeBuildCommand).toBeUndefined();
    const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
    const result = spawnSync(config.build.beforeBuildCommand, {
      cwd: root,
      shell: true,
      env: scriptTestEnvironment({ PATH: `${bin}${delimiter}${process.env.PATH}`, DURE_TEST_RECEIPT: receipt }),
      encoding: "utf8",
    });
    if (inputPresent) {
      expect(result.status, result.stderr).toBe(0);
      expect(readFileSync(library, "utf8")).toBe(bytes);
      expect(readFileSync(receipt, "utf8")).toBe("build\n");
    } else {
      expect(result.status).not.toBe(0);
      expect(existsSync(library)).toBe(false);
      expect(existsSync(receipt)).toBe(false);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the macOS build stages macOS remote tools after the sidecars and CLI so shared intermediates are reused, beside the Linux SSH host programs", () => {
  const { scripts } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  // macOS remote tools run after hmux:runtime:stage:release and stage-dure-cli
  // in the same lane so they reuse hmux/target intermediates and the already
  // compiled dure-git-checkout-helper instead of compiling both workspaces
  // twice in parallel. The frontend follows the CLI rather than running in a
  // lane of its own: its typecheck needs about 2 GB, which the 7 GB hosted Mac
  // then shares with one compiler, not two.
  expect(scripts["build:implementation"]).toBe([
    "node scripts/side-by-side.mjs",
    "--lane 'Hmux, CLI and frontend' 'pnpm hmux:runtime:stage:release && node scripts/stage-dure-cli.mjs && node scripts/stage-macos-remote-tools.mjs release --reuse-built-helper && node scripts/stage-dictation-helper.mjs && pnpm typecheck && pnpm build:frontend'",
    "--lane 'Linux SSH host programs' 'node scripts/linux-desktop-supply.mjs ssh-programs'",
  ].join(" "));
});

test("the macOS app is built for macOS 11, the first on Apple silicon", () => {
  // Tauri builds native code for this version, 10.13 when none is given, and
  // whisper.cpp needs 10.15. CI's own Cargo builds are for 11.0 either way.
  const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.macos.conf.json", import.meta.url), "utf8"));
  expect(config.bundle.macOS.minimumSystemVersion).toBe("11.0");
});

test("the macOS package links the Hmux programs to the one copy in its CLI payload (#4117)", () => {
  const tauriRoot = fileURLToPath(new URL("../src-tauri/", import.meta.url));
  const read = (name) => JSON.parse(readFileSync(join(tauriRoot, name), "utf8")).bundle;
  const overlay = read("tauri.macos-package.conf.json");
  // Tauri copies a sidecar over a link of its name, so the two never meet.
  expect(overlay.externalBin).toEqual([]);
  expect(Object.keys(overlay.macOS.files)).toEqual(["MacOS"]);
  const payload = Object.keys(read("tauri.macos.conf.json").macOS.files).find((path) => posix.basename(path) === "dure-cli");
  const programs = read("tauri.conf.json").externalBin.map((program) => posix.basename(program)).sort();
  // Read from Git, which has the links also where a checkout can't make them.
  const links = execFileSync("git", ["ls-files", "--stage", "--", overlay.macOS.files.MacOS], { cwd: tauriRoot, encoding: "utf8" })
    .trim().split("\n").map((line) => /^(\d+) (\S+) \d\t(.+)$/.exec(line));
  expect(links.map(([, , , path]) => posix.basename(path)).sort()).toEqual(programs);
  for (const [, mode, blob, path] of links) {
    expect(mode, path).toBe("120000");
    const target = execFileSync("git", ["cat-file", "blob", blob], { cwd: tauriRoot, encoding: "utf8" });
    expect(posix.join("MacOS", target)).toBe(`${payload}/current/bin/${posix.basename(path)}`);
  }
});

test.each([
  ["linux", "arm64"], ["win32", "x64"], ["darwin", "x64"],
])("does not start unsupported %s/%s builds", async (platform, architecture) => {
  const execute = vi.fn();
  await expect(buildLocalApp([], { platform, architecture, execute })).rejects.toThrow("Apple Silicon macOS");
  expect(execute).not.toHaveBeenCalled();
});

test("help works before platform admission and unexpected options cannot change the build", async () => {
  const execute = vi.fn();
  const log = vi.fn();
  expect(await buildLocalApp(["--help"], { platform: "linux", execute, log })).toBe(0);
  await expect(buildLocalApp(["--config", "unreviewed.json"], { execute })).rejects.toThrow("usage:");
  expect(execute).not.toHaveBeenCalled();
});

// The packaged-Node check reads the running executable; these cases stand in for it.
const packagedNode = () => null;

test("keeps storage admission outside Tauri and returns a failed build status", async () => {
  const execute = vi.fn(() => 23);
  expect(await buildLocalApp([], { platform: "darwin", architecture: "arm64", execute, nodeProblem: packagedNode })).toBe(23);
  const [kind, separator, command, entrypoint, ...args] = execute.mock.calls[0][0];
  expect([kind, separator, command]).toEqual(["full", "--", process.execPath]);
  expect(entrypoint).toBe(fileURLToPath(new URL("./lib/dev-tauri-cli.mjs", import.meta.url)));
  expect(args.slice(-2)).toEqual(["--", "--locked"]);
  const configs = args.flatMap((value, index) => (value === "--config" ? [args[index + 1]] : []));
  expect(configs).toHaveLength(2);
  expect(configs[0]).toBe("src-tauri/tauri.macos-package.conf.json");
  expect(JSON.parse(configs[1])).toEqual({ bundle: { createUpdaterArtifacts: false } });
  expect(args).toContain("--no-sign");
  expect(args[args.indexOf("--runner") + 1]).toBe(fileURLToPath(new URL("./native/cargo-build.sh", import.meta.url)));
});

test("propagates an admission refusal without starting another build path", async () => {
  const execute = vi.fn(() => { throw new Error("storage admission refused"); });
  await expect(buildLocalApp([], { platform: "darwin", architecture: "arm64", execute, nodeProblem: packagedNode })).rejects.toThrow("storage admission refused");
  expect(execute).toHaveBeenCalledOnce();
});

test("names a Node the app can't carry before the build starts", async () => {
  const execute = vi.fn();
  const nodeProblem = vi.fn(() => "Dure packages the Node that runs this build, and /opt/homebrew/bin/node can't be packaged");
  await expect(buildLocalApp([], { platform: "darwin", architecture: "arm64", execute, nodeProblem })).rejects.toThrow(
    "/opt/homebrew/bin/node can't be packaged",
  );
  expect(nodeProblem).toHaveBeenCalledWith(realpathSync(fileURLToPath(new URL("..", import.meta.url))));
  expect(execute).not.toHaveBeenCalled();
});

test.skipIf(process.platform === "win32")("the real Cargo runner preserves arguments and the leaf exit status", () => {
  const root = mkdtempSync(join(tmpdir(), "dure-local-app-test-"));
  try {
    const bin = join(root, "tools with spaces");
    mkdirSync(bin);
    const cargo = join(bin, "cargo");
    const receipt = join(root, "cargo.json");
    writeFileSync(cargo, `#!/usr/bin/env node\nrequire('node:fs').writeFileSync(process.env.DURE_TEST_RECEIPT, JSON.stringify(process.argv.slice(2))); process.exit(29);\n`);
    chmodSync(cargo, 0o755);
    const args = ["build", "--locked", "--manifest-path", "path with spaces/Cargo.toml", "literal;$value"];
    const result = spawnSync(fileURLToPath(new URL("./native/cargo-build.sh", import.meta.url)), args, {
      cwd: root,
      env: scriptTestEnvironment({
        PATH: `${bin}:${process.env.PATH}`,
        DURE_TEST_RECEIPT: receipt,
        DURE_NATIVE_BUILD_SLOT_ROOT: join(root, "slot"),
      }),
      encoding: "utf8",
    });
    expect(result.status, result.stderr).toBe(29);
    expect(JSON.parse(readFileSync(receipt, "utf8"))).toEqual(args);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
