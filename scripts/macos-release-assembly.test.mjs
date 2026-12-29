import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test, vi } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { HELPER_IDENTIFIER, HELPER_NAME, HELPER_PROGRAM } from "./lib/macos-dictation-helper.mjs";
import {
  LINUX_TARGETS,
  MACOS_BACKEND_JOB,
  MACOS_HMUX_JOB,
  MACOS_TARGET,
  readMacosArtifactReceipt,
  stageMacosHmuxSidecars,
  stageMacosRelease,
  supplyMacosBackend,
  supplyMacosHmux,
  takeMacosArtifact,
} from "./macos-release-assembly.mjs";

const IDENTITY = "Developer ID Application: Fixture (TEAM123456)";
const FINGERPRINT = `git-object-v1:${"a".repeat(40)}`;
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function git(root, ...args) {
  return execFileSync("git", args, {
    cwd: root,
    env: withoutLocalGitOverrides(),
    encoding: "utf8",
  }).trim();
}

function write(file, body, mode = 0o644) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, body, { mode });
}

function repository({ dictationHelper = true, hostTools = false } = {}) {
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "dure-macos-assembly-"));
  roots.push(parent);
  const root = path.join(parent, "repo");
  write(
    path.join(root, ".gitignore"),
    [
      "src-tauri/binaries/hmux-runtime-*",
      "src-tauri/binaries/hmux-*-*",
      "src-tauri/binaries/.hmux-*",
      "src-tauri/resources/hmux-remote/*/",
      "src-tauri/resources/remote-git-checkout-helper/*/",
      "src-tauri/resources/dure-cli/",
      "src-tauri/resources/dictation/",
      "src-tauri/resources/host-tools/",
      "crates/dure-app/target/",
      "",
    ].join("\n"),
  );
  write(
    path.join(root, "package.json"),
    JSON.stringify({
      version: "0.3.96",
      scripts: dictationHelper
        ? { "build:implementation": "node scripts/stage-dictation-helper.mjs" }
        : { "build:implementation": "pnpm build:frontend" },
    }),
  );
  write(path.join(root, "src-tauri/tauri.conf.json"), JSON.stringify({ version: "0.3.96" }));
  write(
    path.join(root, "src-tauri/tauri.macos.conf.json"),
    JSON.stringify({ bundle: { macOS: { minimumSystemVersion: "11.0" } } }),
  );
  write(path.join(root, "src-tauri/icons/icon.icns"), "icns-bytes");
  write(path.join(root, "crates/dure-app/dictation/helper/Info.plist"), "<plist/>");
  write(path.join(root, "crates/dure-app/dictation/helper/microphone.entitlements"), "<plist/>");
  write(path.join(root, "cli/dure.mjs"), "// cli\n");
  write(path.join(root, "orchestration/integration/index.mjs"), "// orch\n");
  write(path.join(root, "crates/dure-app/control-plane/provider-drivers/claude/sdk-runtime.mjs"), "// sdk\n");
  if (hostTools) {
    write(path.join(root, "src-tauri/tauri.host-tools.conf.json"), JSON.stringify({ bundle: { resources: {} } }));
  }
  git(parent, "init", "-q", root);
  git(root, "add", ".");
  git(
    root,
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.test",
    "-c",
    "commit.gpgsign=false",
    "commit",
    "-qm",
    "source",
  );
  return { parent, root, commit: git(root, "rev-parse", "HEAD") };
}

const remoteBuildId = (triple) => `0.3.96+fixture.dure.${triple}.release`;

function buildHmuxFixture(root, output, { includeLinuxSshPrograms = false, binaryId = remoteBuildId, calls = [] } = {}) {
  return supplyMacosHmux({
    root,
    output,
    platform: "darwin",
    arch: "arm64",
    includeLinuxSshPrograms,
    environment: {
      PATH: process.env.PATH,
      CARGO_BUILD_TARGET: "leaked-target",
      APPLE_SIGNING_IDENTITY: "leaked-identity",
    },
    execute(command, args, options) {
      calls.push({
        command: [command, ...args].join(" "),
        target: options.env.CARGO_BUILD_TARGET ?? null,
        identity: options.env.APPLE_SIGNING_IDENTITY ?? null,
        deploymentTarget: options.env.MACOSX_DEPLOYMENT_TARGET ?? null,
        triples: options.env.HMUX_REMOTE_TRIPLES ?? null,
      });
      if (args[0] === "scripts/stage-hmux-runtime.sh") {
        for (const name of ["hmux-runtime", "hmux"]) {
          write(path.join(options.env.HMUX_STAGE_ARTIFACT_DIR, name), `sidecar ${name}`, 0o755);
        }
      }
      if (args[0] === "scripts/stage-hmux-remote-resources.sh") {
        for (const triple of options.env.HMUX_REMOTE_TRIPLES.split(" ")) {
          const tree = path.join(root, "src-tauri/resources/hmux-remote", triple);
          for (const name of ["hmux-runtime", "hmux"]) {
            write(path.join(tree, "bin", name), `remote ${name} ${binaryId(triple)}`, 0o755);
          }
          write(
            path.join(tree, "install.json"),
            `{\n  "buildId": "${remoteBuildId(triple)}",\n  "target": "${triple}"\n}\n`,
          );
        }
      }
    },
    verifyStatic: vi.fn(),
  });
}

function buildBackendFixture(
  root,
  output,
  { includeLinuxSshPrograms = false, dictationHelper = true, calls = [] } = {},
) {
  return supplyMacosBackend({
    root,
    output,
    platform: "darwin",
    arch: "arm64",
    includeLinuxSshPrograms,
    hasDictationHelper: () => dictationHelper,
    environment: {
      PATH: process.env.PATH,
      CARGO_BUILD_TARGET: "leaked-target",
      APPLE_SIGNING_IDENTITY: "leaked-identity",
    },
    execute(command, args, options) {
      calls.push({
        command,
        args,
        target: options.env.CARGO_BUILD_TARGET ?? null,
        identity: options.env.APPLE_SIGNING_IDENTITY ?? null,
        deploymentTarget: options.env.MACOSX_DEPLOYMENT_TARGET ?? null,
      });
      const releaseDir = path.join(root, "crates/dure-app/target/release");
      if (args.includes("dure-control-plane")) {
        write(path.join(releaseDir, "dure-control-plane"), "bin control-plane", 0o755);
        write(path.join(releaseDir, "dure-claude-process-relay"), "bin claude-relay", 0o755);
      }
      if (args.includes("dure-session-runtime")) {
        write(path.join(releaseDir, "dure-git-checkout-helper"), "bin checkout-helper", 0o755);
      }
      if (args.includes(HELPER_PROGRAM)) {
        write(path.join(releaseDir, HELPER_PROGRAM), "bin dictation-helper", 0o755);
      }
    },
    supplyHelper(repositoryRoot) {
      const helper = path.join(repositoryRoot, "src-tauri/resources/remote-git-checkout-helper");
      for (const triple of LINUX_TARGETS) {
        write(path.join(helper, triple, "dure-git-checkout-helper"), `linux-helper ${triple}`, 0o755);
      }
      write(path.join(helper, "artifact/checkout-helper.json"), '{"schemaVersion":2}\n');
      return helper;
    },
  });
}

describe("supplyMacosHmux", () => {
  test("builds unsigned macOS sidecars and SSH host runtime with deployment target 11.0 and SHA-256 receipt", () => {
    const { parent, root, commit } = repository();
    const output = path.join(parent, "macos-hmux");
    const calls = [];
    buildHmuxFixture(root, output, { calls });

    expect(calls).toEqual([
      {
        command: "sh scripts/stage-hmux-runtime.sh release",
        target: null,
        identity: null,
        deploymentTarget: "11.0",
        triples: null,
      },
      {
        command: "sh scripts/stage-hmux-remote-resources.sh release",
        target: null,
        identity: null,
        deploymentTarget: "11.0",
        triples: MACOS_TARGET,
      },
    ]);
    const receipt = readMacosArtifactReceipt(root, output, "macos-hmux");
    expect(receipt.sourceCommit).toBe(commit);
    expect(receipt.includeLinuxSshPrograms).toBe(false);
    expect(Object.keys(receipt.files).sort()).toEqual([
      `hmux-remote/${MACOS_TARGET}/bin/hmux`,
      `hmux-remote/${MACOS_TARGET}/bin/hmux-runtime`,
      `hmux-remote/${MACOS_TARGET}/install.json`,
      `sidecars/${MACOS_TARGET}/hmux`,
      `sidecars/${MACOS_TARGET}/hmux-runtime`,
    ]);
  });

  test("includes Linux SSH host Hmux trees when Linux packages are switched off", () => {
    const { parent, root } = repository();
    const output = path.join(parent, "macos-hmux-with-linux");
    const calls = [];
    buildHmuxFixture(root, output, { includeLinuxSshPrograms: true, calls });

    expect(calls[1].triples).toBe([MACOS_TARGET, ...LINUX_TARGETS].join(" "));
    const receipt = readMacosArtifactReceipt(root, output, "macos-hmux");
    expect(receipt.includeLinuxSshPrograms).toBe(true);
    for (const triple of LINUX_TARGETS) {
      expect(receipt.files).toHaveProperty(`hmux-remote/${triple}/bin/hmux`);
      expect(receipt.files).toHaveProperty(`hmux-remote/${triple}/bin/hmux-runtime`);
      expect(receipt.files).toHaveProperty(`hmux-remote/${triple}/install.json`);
    }
  });

  test("refuses non-Apple-Silicon hosts and SSH trees missing their own build id", () => {
    const { parent, root } = repository();
    expect(() =>
      supplyMacosHmux({ root, output: path.join(parent, "bad-host"), platform: "linux", arch: "x64" }),
    ).toThrow("requires Apple Silicon macOS");
    expect(() =>
      buildHmuxFixture(root, path.join(parent, "bad-id"), { binaryId: () => "wrong-id" }),
    ).toThrow("was not built with its build id");
  });
});

describe("supplyMacosBackend", () => {
  test("builds dure-control-plane and dure-session-runtime in one Cargo invocation plus dictation helper", () => {
    const { parent, root, commit } = repository({ dictationHelper: true });
    const output = path.join(parent, "macos-backend");
    const calls = [];
    buildBackendFixture(root, output, { calls });

    expect(calls).toHaveLength(2);
    for (const call of calls) {
      expect(call.command).toBe("cargo");
      expect(call.args).toContain("--release");
      expect(call.args).toContain("--locked");
      expect(call.target).toBeNull();
      expect(call.identity).toBeNull();
      expect(call.deploymentTarget).toBe("11.0");
    }
    expect(calls[0].args).toEqual([
      "build",
      "--release",
      "--locked",
      "--manifest-path",
      "crates/dure-app/Cargo.toml",
      "--package",
      "dure-control-plane",
      "--package",
      "dure-session-runtime",
    ]);
    const dictationCall = calls[1];
    expect(dictationCall.args).toEqual(
      expect.arrayContaining(["--package", "dure-dictation", "--bin", HELPER_PROGRAM, "--features", "helper-program"]),
    );
    expect(dictationCall.args).not.toContain("development-caller");

    const receipt = readMacosArtifactReceipt(root, output, "macos-backend");
    expect(receipt.sourceCommit).toBe(commit);
    expect(receipt.dictationHelper).toBe(true);
    expect(receipt.includeLinuxSshPrograms).toBe(false);
    expect(Object.keys(receipt.files).sort()).toEqual([
      "backend/dure-claude-process-relay",
      "backend/dure-control-plane",
      "backend/dure-git-checkout-helper",
      `dictation/${HELPER_PROGRAM}`,
    ]);
  });

  test("omits dictation helper for older sources and includes Linux checkout helpers when requested", () => {
    const { parent, root } = repository({ dictationHelper: false });
    const output = path.join(parent, "macos-backend-older");
    const calls = [];
    buildBackendFixture(root, output, { dictationHelper: false, includeLinuxSshPrograms: true, calls });

    expect(calls).toHaveLength(1);
    expect(calls[0].args).toEqual(
      expect.arrayContaining(["--package", "dure-control-plane", "--package", "dure-session-runtime"]),
    );
    const receipt = readMacosArtifactReceipt(root, output, "macos-backend");
    expect(receipt.dictationHelper).toBe(false);
    expect(receipt.includeLinuxSshPrograms).toBe(true);
    expect(receipt.files).toHaveProperty("remote-git-checkout-helper/artifact/checkout-helper.json");
    for (const triple of LINUX_TARGETS) {
      expect(receipt.files).toHaveProperty(`remote-git-checkout-helper/${triple}/dure-git-checkout-helper`);
    }
  });
});

describe("receipt validation", () => {
  test.each([
    ["tampered digest", (dir) => fs.appendFileSync(path.join(dir, `sidecars/${MACOS_TARGET}/hmux`), "x"), "digest changed"],
    ["extra file", (dir) => write(path.join(dir, "sidecars/extra"), "x"), "differ from its receipt"],
    ["missing file", (dir) => fs.rmSync(path.join(dir, `hmux-remote/${MACOS_TARGET}/install.json`)), "differ from its receipt"],
    ["wrong kind", (dir) => {
      const file = path.join(dir, "receipt.json");
      fs.writeFileSync(file, JSON.stringify({ ...JSON.parse(fs.readFileSync(file, "utf8")), kind: "macos-backend" }));
    }, "receipt is invalid"],
  ])("refuses %s", (_label, mutate, message) => {
    const { parent, root } = repository();
    const output = path.join(parent, "macos-hmux");
    buildHmuxFixture(root, output);
    mutate(output);
    expect(() => readMacosArtifactReceipt(root, output, "macos-hmux")).toThrow(message);
  });

  test("refuses an artifact built from another commit or against a dirty checkout", () => {
    const { parent, root } = repository();
    const output = path.join(parent, "macos-hmux");
    buildHmuxFixture(root, output);
    write(path.join(root, "untracked.txt"), "dirty");
    expect(() => readMacosArtifactReceipt(root, output, "macos-hmux")).toThrow("clean source checkout");
    git(root, "add", "untracked.txt");
    git(
      root,
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.test",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-qm",
      "next",
    );
    expect(() => readMacosArtifactReceipt(root, output, "macos-hmux")).toThrow("built from another commit");
  });
});

describe("takeMacosArtifact failure propagation", () => {
  test.each([
    ["macos-hmux", MACOS_HMUX_JOB, "macos-hmux-v0.3.96", "macos-hmux.tar.gz"],
    ["macos-backend", MACOS_BACKEND_JOB, "macos-backend-v0.3.96", "macos-backend.tar.gz"],
  ])("fails promptly when %s fails or is cancelled", async (job, jobName, name, archiveFile) => {
    const parent = fs.mkdtempSync(path.join(os.tmpdir(), "dure-macos-take-"));
    roots.push(parent);
    for (const conclusion of ["failure", "cancelled"]) {
      await expect(
        takeMacosArtifact({
          name,
          archiveFile,
          jobName,
          directory: path.join(parent, `${job}-${conclusion}`),
          environment: { GITHUB_REPOSITORY: "hebbianai/dure", GITHUB_RUN_ID: "42" },
          api: () => ({ jobs: [{ name: job, status: "completed", conclusion }] }),
          wait: async () => {},
          log: () => {},
        }),
      ).rejects.toThrow(`${job} ended ${conclusion} without keeping ${name}`);
    }
  });
});

describe("stageMacosRelease", () => {
  function stageHarness({ includeLinuxSupply = true, hostTools = false, dictationHelper = true } = {}) {
    const { parent, root, commit } = repository({ dictationHelper, hostTools });
    const hmuxSource = path.join(parent, "supplied-hmux");
    const backendSource = path.join(parent, "supplied-backend");
    buildHmuxFixture(root, hmuxSource, { includeLinuxSshPrograms: !includeLinuxSupply });
    buildBackendFixture(root, backendSource, {
      dictationHelper,
      includeLinuxSshPrograms: !includeLinuxSupply,
    });
    // Clean any resources written into root while building the fixtures so
    // stageMacosRelease proves it places every file itself.
    fs.rmSync(path.join(root, "src-tauri/resources/hmux-remote"), { recursive: true, force: true });
    fs.rmSync(path.join(root, "src-tauri/resources/remote-git-checkout-helper"), { recursive: true, force: true });

    const assemblyDir = path.join(parent, "assembly");
    const linuxSupplyDir = path.join(parent, "linux-supply");
    const hostToolsArchives = path.join(parent, "host-tools");
    const signed = [];
    const executed = [];
    const linuxStages = [];
    const helperStages = [];
    const packedTools = [];

    const environment = {
      PATH: process.env.PATH,
      APPLE_SIGNING_IDENTITY: IDENTITY,
      DURE_MACOS_HMUX_ARTIFACT: "macos-hmux-v0.3.96",
      DURE_MACOS_BACKEND_ARTIFACT: "macos-backend-v0.3.96",
      DURE_MACOS_ASSEMBLY_DIR: assemblyDir,
      GH_TOKEN: "read-only-token",
      ...(includeLinuxSupply
        ? {
            DURE_LINUX_SUPPLY_ARTIFACT: "linux-packages-v0.3.96-supply",
            DURE_LINUX_SUPPLY_DIR: linuxSupplyDir,
          }
        : {}),
      ...(hostTools ? { DURE_HOST_TOOLS_ARCHIVES: hostToolsArchives } : {}),
    };

    const fetched = [];
    const takeArtifact = async ({ name, directory }) => {
      fetched.push(name);
      const source = name.startsWith("macos-hmux-") ? hmuxSource : backendSource;
      fs.cpSync(source, directory, { recursive: true });
      // Strip execute bits to mimic artifact download losing file modes.
      for (const entry of fs.readdirSync(directory, { recursive: true })) {
        const full = path.join(directory, String(entry));
        if (fs.statSync(full).isFile()) fs.chmodSync(full, 0o644);
      }
      return directory;
    };

    const runSidecars = (overrides = {}) =>
      stageMacosHmuxSidecars({
        root,
        environment: {
          PATH: process.env.PATH,
          DURE_MACOS_HMUX_ARTIFACT: environment.DURE_MACOS_HMUX_ARTIFACT,
          DURE_MACOS_ASSEMBLY_DIR: assemblyDir,
          GH_TOKEN: environment.GH_TOKEN,
        },
        platform: "darwin",
        arch: "arm64",
        execute: (command, args, options) => executed.push({ command, args, env: options?.env }),
        takeArtifact,
        verifyRuntime: vi.fn(),
        verifyFingerprint: () => FINGERPRINT,
        ...overrides,
      });

    const runStage = (overrides = {}) =>
      stageMacosRelease({
        root,
        environment,
        platform: "darwin",
        arch: "arm64",
        nodeProblem: () => null,
        hasDictationHelper: () => dictationHelper,
        verifyRuntime: vi.fn(),
        verifyStatic: vi.fn(),
        verifyFingerprint: () => FINGERPRINT,
        sign: (files, identity) => signed.push({ files: files.map((file) => path.relative(root, file)), identity }),
        takeArtifact,
        takeLinuxSupply: async ({ directory }) => {
          fs.mkdirSync(directory, { recursive: true });
          return directory;
        },
        stageLinuxSupply: (options) => linuxStages.push(options),
        stageCheckoutHelper: (repoRoot, dir) => helperStages.push([repoRoot, dir]),
        packTools: async (options) => {
          packedTools.push(options);
          return [MACOS_TARGET, ...LINUX_TARGETS];
        },
        execute: (command, args, options) => {
          executed.push({ command, args, env: options?.env });
          if (args[0]?.endsWith("install-dure-cli.mjs")) {
            const bundleDir = args[args.indexOf("--bundle") + 1];
            write(path.join(bundleDir, "current/install.json"), '{"buildId":"0.3.96+fixture"}\n');
          }
        },
        ...overrides,
      });

    return {
      parent,
      root,
      commit,
      assemblyDir,
      linuxSupplyDir,
      hostToolsArchives,
      environment,
      fetched,
      signed,
      executed,
      linuxStages,
      helperStages,
      packedTools,
      runSidecars,
      runStage,
    };
  }

  test("stages prebuilt binaries, signs every macOS executable inside build, and packs host tools when configured", async () => {
    const harness = stageHarness({ includeLinuxSupply: true, hostTools: true, dictationHelper: true });
    const result = await harness.runStage();

    expect(result).toEqual({
      sourceCommit: harness.commit,
      fingerprint: FINGERPRINT,
      dictationHelper: true,
      linuxSource: "supply",
    });

    // Sidecars staged with executable mode.
    for (const name of ["hmux-runtime", "hmux"]) {
      const file = path.join(harness.root, "src-tauri/binaries", `${name}-${MACOS_TARGET}`);
      expect(fs.readFileSync(file, "utf8")).toBe(`sidecar ${name}`);
      expect(fs.statSync(file).mode & 0o777).toBe(0o755);
    }

    // macOS SSH host Hmux + checkout helper signed with Developer ID.
    expect(harness.signed).toEqual([
      {
        files: [
          `src-tauri/resources/hmux-remote/${MACOS_TARGET}/bin/hmux-runtime`,
          `src-tauri/resources/hmux-remote/${MACOS_TARGET}/bin/hmux`,
        ],
        identity: IDENTITY,
      },
      {
        files: [expect.stringMatching(/^src-tauri\/resources\/remote-git-checkout-helper\/\.stage-aarch64-apple-darwin\.[^/]+\/dure-git-checkout-helper$/)],
        identity: IDENTITY,
      },
    ]);

    // install-dure-cli invoked with prebuilt control-plane & relay binaries and without GH_TOKEN.
    const cliCall = harness.executed.find((call) => call.args[0]?.endsWith("install-dure-cli.mjs"));
    expect(cliCall).toBeDefined();
    expect(cliCall.env.DURE_CONTROL_PLANE_BIN).toBe(
      path.join(harness.assemblyDir, "macos-backend/backend/dure-control-plane"),
    );
    expect(cliCall.env.DURE_CLAUDE_PROCESS_RELAY_BIN).toBe(
      path.join(harness.assemblyDir, "macos-backend/backend/dure-claude-process-relay"),
    );
    expect(fs.statSync(cliCall.env.DURE_CONTROL_PLANE_BIN).mode & 0o777).toBe(0o755);
    expect(fs.statSync(cliCall.env.DURE_CLAUDE_PROCESS_RELAY_BIN).mode & 0o777).toBe(0o755);
    expect(cliCall.env.APPLE_SIGNING_IDENTITY).toBe(IDENTITY);
    expect(cliCall.env.GH_TOKEN).toBeUndefined();
    expect(fs.existsSync(path.join(harness.root, "src-tauri/resources/dure-cli/current/install.json"))).toBe(true);

    // Dure Dictation.app packaged with release bundle identifier and microphone entitlements.
    const plutilCalls = harness.executed.filter((call) => call.command === "plutil");
    expect(plutilCalls.map((call) => [call.args[1], call.args[3]])).toEqual([
      ["CFBundleIdentifier", HELPER_IDENTIFIER],
      ["CFBundleShortVersionString", "0.3.96"],
      ["CFBundleVersion", "0.3.96"],
    ]);
    const codesignCall = harness.executed.find((call) => call.command === "codesign");
    expect(codesignCall.args).toEqual(
      expect.arrayContaining([
        "--force",
        "--sign",
        IDENTITY,
        "--options",
        "runtime",
        "--timestamp",
        "--entitlements",
        path.join(harness.root, "crates/dure-app/dictation/helper/microphone.entitlements"),
      ]),
    );
    expect(
      fs.existsSync(
        path.join(harness.root, "src-tauri/resources/dictation", HELPER_NAME, "Contents/MacOS", HELPER_PROGRAM),
      ),
    ).toBe(true);

    // Linux supply staged and host-tools packed.
    expect(harness.linuxStages).toEqual([{ root: harness.root, supply: harness.linuxSupplyDir }]);
    expect(harness.helperStages).toEqual([]);
    expect(harness.packedTools).toEqual([{ root: harness.root, archives: harness.hostToolsArchives }]);
  });

  test("stages Linux SSH host programs from macos-hmux and macos-backend when Linux packages are off", async () => {
    const harness = stageHarness({ includeLinuxSupply: false, hostTools: false, dictationHelper: false });
    const result = await harness.runStage();

    expect(result).toEqual({
      sourceCommit: harness.commit,
      fingerprint: FINGERPRINT,
      dictationHelper: false,
      linuxSource: "macos-jobs",
    });
    expect(harness.linuxStages).toEqual([]);
    for (const triple of LINUX_TARGETS) {
      const bin = path.join(harness.root, "src-tauri/resources/hmux-remote", triple, "bin/hmux-runtime");
      expect(fs.existsSync(bin)).toBe(true);
      expect(fs.statSync(bin).mode & 0o777).toBe(0o755);
    }
    expect(harness.helperStages).toEqual([
      [harness.root, path.join(harness.assemblyDir, "macos-backend/remote-git-checkout-helper")],
    ]);
    expect(harness.packedTools).toEqual([]);
    expect(fs.existsSync(path.join(harness.root, "src-tauri/resources/dictation"))).toBe(false);
  });

  test("fetches upstream artifacts concurrently so a failed macos-backend rejects immediately", async () => {
    const harness = stageHarness();
    let releaseHmux;
    const hmuxPending = new Promise((resolve) => {
      releaseHmux = resolve;
    });
    const started = [];
    const pending = harness.runStage({
      takeArtifact: async ({ name }) => {
        started.push(name);
        if (name.startsWith("macos-backend-")) {
          throw new Error("macos-backend ended failure without keeping macos-backend-v0.3.96");
        }
        await hmuxPending;
        return name;
      },
    });
    await expect(pending).rejects.toThrow("macos-backend ended failure");
    expect(started.sort()).toEqual(["macos-backend-v0.3.96", "macos-hmux-v0.3.96"]);
    releaseHmux();
  });

  test("refuses staging without a Developer ID signing identity before fetching anything", async () => {
    const harness = stageHarness();
    const takeArtifact = vi.fn();
    await expect(
      harness.runStage({
        environment: { ...harness.environment, APPLE_SIGNING_IDENTITY: "-" },
        takeArtifact,
      }),
    ).rejects.toThrow("macos_distribution_developer_id_required");
    expect(takeArtifact).not.toHaveBeenCalled();
  });

  test("two-phase stageMacosHmuxSidecars -> stageMacosRelease reuses unpacked macos-hmux, re-verifies receipts, and keeps one fingerprint", async () => {
    const harness = stageHarness({ includeLinuxSupply: true, hostTools: true, dictationHelper: true });
    const verifyRuntimePhase1 = vi.fn();
    const verifyRuntimePhase2 = vi.fn();

    const phase1 = await harness.runSidecars({ verifyRuntime: verifyRuntimePhase1 });
    expect(phase1).toEqual({ sourceCommit: harness.commit, fingerprint: FINGERPRINT });
    expect(harness.fetched).toEqual(["macos-hmux-v0.3.96"]);
    expect(verifyRuntimePhase1).toHaveBeenCalledWith(
      harness.root,
      path.join(harness.root, "src-tauri/binaries", `hmux-runtime-${MACOS_TARGET}`),
    );
    for (const name of ["hmux-runtime", "hmux"]) {
      const staged = path.join(harness.root, "src-tauri/binaries", `${name}-${MACOS_TARGET}`);
      expect(fs.readFileSync(staged, "utf8")).toBe(`sidecar ${name}`);
      expect(fs.statSync(staged).mode & 0o777).toBe(0o755);
    }
    expect(
      JSON.parse(fs.readFileSync(path.join(harness.assemblyDir, "sidecar-stage.json"), "utf8")),
    ).toEqual({ schemaVersion: 1, sourceCommit: harness.commit, fingerprint: FINGERPRINT });

    // Phase 2 fetches only macos-backend (reusing unpacked macos-hmux) and
    // verifies the already-staged sidecars without rewriting them.
    const phase2 = await harness.runStage({ verifyRuntime: verifyRuntimePhase2 });
    expect(harness.fetched).toEqual(["macos-hmux-v0.3.96", "macos-backend-v0.3.96"]);
    expect(verifyRuntimePhase2).not.toHaveBeenCalled();
    expect(phase2).toEqual({
      sourceCommit: harness.commit,
      fingerprint: FINGERPRINT,
      dictationHelper: true,
      linuxSource: "supply",
    });
    expect(harness.signed).toHaveLength(2);
    expect(harness.packedTools).toEqual([{ root: harness.root, archives: harness.hostToolsArchives }]);
  });

  test("two-phase stageMacosRelease fails closed on unpacked macos-hmux tampering, staged sidecar mutation, or fingerprint/commit drift", async () => {
    // 1. Tampering with unpacked macos-hmux between phases fails receipt re-verification.
    {
      const harness = stageHarness();
      await harness.runSidecars();
      fs.appendFileSync(
        path.join(harness.assemblyDir, "macos-hmux/hmux-remote", MACOS_TARGET, "bin/hmux"),
        "tampered",
      );
      await expect(harness.runStage()).rejects.toThrow("macos-hmux artifact digest changed");
    }

    // 2. Modifying a staged sidecar in src-tauri/binaries between phases fails closed.
    {
      const harness = stageHarness();
      await harness.runSidecars();
      fs.writeFileSync(
        path.join(harness.root, "src-tauri/binaries", `hmux-runtime-${MACOS_TARGET}`),
        "mutated",
      );
      await expect(harness.runStage()).rejects.toThrow(
        `staged sidecar hmux-runtime-${MACOS_TARGET} differs from verified macos-hmux receipt`,
      );
    }

    // 3. Fingerprint drift between phase 1 and phase 2 fails closed.
    {
      const harness = stageHarness();
      await harness.runSidecars();
      await expect(
        harness.runStage({ verifyFingerprint: () => `git-object-v1:${"b".repeat(40)}` }),
      ).rejects.toThrow("backend runtime fingerprint drifted after sidecar staging");
    }

    // 4. Commit mismatch in sidecar-stage.json fails closed before fetching anything.
    {
      const harness = stageHarness();
      await harness.runSidecars();
      fs.writeFileSync(
        path.join(harness.assemblyDir, "sidecar-stage.json"),
        JSON.stringify({ schemaVersion: 1, sourceCommit: "0".repeat(40), fingerprint: FINGERPRINT }),
      );
      const takeArtifact = vi.fn();
      await expect(harness.runStage({ takeArtifact })).rejects.toThrow("sidecar-stage.json was staged for");
      expect(takeArtifact).not.toHaveBeenCalled();
    }

    // 5. sidecar-stage.json without unpacked macos-hmux fails closed.
    {
      const harness = stageHarness();
      fs.mkdirSync(harness.assemblyDir, { recursive: true });
      fs.writeFileSync(
        path.join(harness.assemblyDir, "sidecar-stage.json"),
        JSON.stringify({ schemaVersion: 1, sourceCommit: harness.commit, fingerprint: FINGERPRINT }),
      );
      const takeArtifact = vi.fn();
      await expect(harness.runStage({ takeArtifact })).rejects.toThrow(
        "sidecar-stage.json exists without unpacked macos-hmux",
      );
      expect(takeArtifact).not.toHaveBeenCalled();
    }
  });

  test("refuses invalid CLI invocations", () => {
    const script = path.resolve("scripts/macos-release-assembly.mjs");
    for (const args of [
      [],
      ["supply-hmux"],
      ["supply-backend"],
      ["stage-hmux-sidecars", "extra"],
      ["stage", "extra"],
      ["unknown"],
    ]) {
      const result = spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
      expect(result.status, args.join(" ")).toBe(1);
      expect(result.stderr).toMatch(/^usage: macos-release-assembly\.mjs /);
    }
  });
});
