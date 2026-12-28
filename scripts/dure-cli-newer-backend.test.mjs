import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { localEndpoint, nodeProgram, program, windows } from "./lib/dure-cli-local-backend-fixture.mjs";
import {
  appendFileSync,
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { rm } from "node:fs/promises";
import { createServer } from "node:net";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { afterEach, describe, expect, it } from "vitest";
import {
  CONTROL_PLANE_BUILD_ID,
  CONTROL_PLANE_CAPABILITIES,
  CONTROL_PLANE_IDENTITY_API_VERSION,
  CONTROL_PLANE_IDENTITY_KIND,
} from "../cli/lib/control-plane-contract.mjs";
import {
  resolveHmuxToolchainIdentity,
  selectBackendProfileForRequest,
} from "../cli/lib/local-backend.mjs";
import { processExists } from "../cli/lib/process-exists.mjs";
import { localBackendErrorReport } from "../cli/lib/local-backend-error.mjs";
import { GENERATION_RUNNING_STATUS } from "../cli/lib/local-backend-service-wait.mjs";
import { selectLauncherVersion, writeLauncherVersion } from "./lib/dure-cli-launcher-test-fixture.mjs";

const cleanups = [];
const execFileAsync = promisify(execFile);
const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

/** A Dure release on `channel`, as an installed version's `install.json` names it. */
const release = (packageVersion, channel = "stable") => ({ packageVersion, channel });

/** The `bin/` of installed version `name` under `root`, which is `release`;
 * `root` itself when there is no release. */
function versionBin(root, name, installed) {
  if (installed === undefined) return root;
  const version = join(root, "versions", name);
  mkdirSync(join(version, "bin"), { recursive: true });
  writeFileSync(join(version, "install.json"), JSON.stringify({
    schemaVersion: 3,
    buildId: name,
    packageVersion: installed.packageVersion,
    command: "dure",
    bundle: { app: { schemaVersion: 1, channel: installed.channel } },
  }));
  return join(version, "bin");
}

/** Where the backend in folder `backend` serves `generation`. */
function socketPathOf(backend, generation) {
  const { name, path } = localEndpoint(join(backend, "cp." + createHash("sha256").update(generation)
    .digest("hex").slice(0, 32) + ".sock"));
  return name ?? path;
}

async function fixture({
  capabilities = [...CONTROL_PLANE_CAPABILITIES, "future.operation"],
  protocol = { major: 1, minor: 0 },
  status = "ready",
  reportedGeneration,
  onRequest,
  sameBuild = false,
  differentClientExecutable = false,
  identicalClientExecutable = false,
  published = true,
  serveMs,
  releases,
  // What it answers to whether it waits; `knowsWait: false` for a release from
  // before that question.
  waitsForPrevious = null,
  knowsWait = true,
  // Whether a process holds the generation's lock, until `endOwner()`.
  generationRuns = false,
  // Optional override exit code for `await-generation-stopped` (e.g. indeterminate failure).
  generationProbeStatus = null,
} = {}) {
  const root = realpathSync.native(mkdtempSync(join(windows ? tmpdir() : "/tmp", "dure-bc-")));
  // Windows holds a program for a moment after its process ended. Node 24's
  // `rmSync` retries without waiting.
  cleanups.push(() => rm(root, { recursive: true, force: true, maxRetries: 10 }));
  const backend = join(root, "backend");
  const discovery = join(root, "discovery");
  mkdirSync(backend, { mode: 0o700 });
  mkdirSync(discovery, { mode: 0o700 });
  const hmux = join(root, program("hmux"));
  writeFileSync(hmux, "fixture hmux", { mode: 0o700 });
  // With `releases`, each control plane is installed in a version of that
  // release, `recorded` for the running one and `client` for this CLI's.
  const controlPlane = join(versionBin(root, "recorded", releases?.recorded), program("control-plane"));
  const environment = {
    HOME: root,
    DURE_HOME: root,
    HMUX_DISCOVERY_ROOT: discovery,
    DURE_HMUX_BIN: hmux,
    DURE_HMUX_RUNTIME_BIN: hmux,
    DURE_CONTROL_PLANE_BIN: controlPlane,
    ...(windows ? { USERPROFILE: root, TEMP: root, SystemRoot: process.env.SystemRoot }
      : { PATH: "/usr/bin:/bin", SHELL: "/bin/sh" }),
  };
  const hmuxIdentity = resolveHmuxToolchainIdentity(environment);
  const log = join(root, "commands.jsonl");
  writeFileSync(log, "");
  const servePid = join(root, "serve-pid");
  const serveExit = join(root, "serve-exited");
  const generationHeld = join(root, "generation-held");
  if (generationRuns) writeFileSync(generationHeld, "");
  nodeProgram(
    controlPlane,
    `
const { appendFileSync, existsSync, writeFileSync } = require("node:fs");
const serveMs = ${JSON.stringify(serveMs ?? null)};
const serving = process.argv[2] === "serve" && serveMs;
if (serving) writeFileSync(${JSON.stringify(servePid)}, String(process.pid));
appendFileSync(${JSON.stringify(log)}, JSON.stringify(process.argv.slice(2)) + '\\n');
const receipts = ${JSON.stringify({
      identity: {
        schemaVersion: 1,
        apiVersion: CONTROL_PLANE_IDENTITY_API_VERSION,
        kind: CONTROL_PLANE_IDENTITY_KIND,
        buildId: CONTROL_PLANE_BUILD_ID,
        capabilities: CONTROL_PLANE_CAPABILITIES,
      },
      preflight: {
        schemaVersion: 1,
        kind: "dure.control_plane.preflight",
        buildId: CONTROL_PLANE_BUILD_ID,
        descriptorSchemaVersion: 5,
        hmuxIdentity,
      },
    })};
if (serving) {
  // A service that runs without answering, as one opening a slow store does.
  const until = Date.now() + serveMs;
  while (Date.now() < until && !existsSync(${JSON.stringify(join(root, "finish"))})) {
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 40);
  }
  writeFileSync(${JSON.stringify(serveExit)}, '');
  process.exit(0);
} else if (process.argv[2] === 'await-generation-stopped') {
  const probeOverride = ${JSON.stringify(generationProbeStatus)};
  if (probeOverride !== null) process.exit(probeOverride);
  process.exit(existsSync(${JSON.stringify(generationHeld)}) ? ${GENERATION_RUNNING_STATUS} : 0);
} else {
  const receipt = receipts[process.argv[2]];
  if (!receipt) process.exit(9);
  // The Windows preload exits before Node looks for a main script. Flush
  // the whole identity or preflight receipt before that exit.
  writeFileSync(1, JSON.stringify(receipt));
  process.exit(0);
}
`,
    environment,
  );
  if (serveMs) cleanups.push(async () => {
    writeFileSync(join(root, "finish"), "");
    if (!existsSync(servePid)) return;
    const pid = Number(readFileSync(servePid, "utf8"));
    await waitUntil(() => !processExists(pid));
    expect(existsSync(serveExit)).toBe(true);
  });
  const controlPlaneIdentity = Object.fromEntries(
    Object.entries(
      resolveHmuxToolchainIdentity({
        ...environment,
        DURE_HMUX_BIN: controlPlane,
      }),
    ).filter(([key]) => key.startsWith("executable")),
  );
  const generation = "local-v1-11111111111111111111111111111111";
  const socketPath = socketPathOf(backend, generation);
  const descriptor = {
    schemaVersion: windows ? 5 : 4,
    backendId: "dure-local",
    buildId: sameBuild ? CONTROL_PLANE_BUILD_ID : CONTROL_PLANE_BUILD_ID.replace(
      /\/v(\d+)-/,
      (_, sequence) => `/v${Number(sequence) + 1}-`,
    ),
    generation,
    socketPath,
    databasePath: join(backend, "application-state.sqlite3"),
    controlPlaneIdentity,
    ...Object.fromEntries(
      Object.entries(hmuxIdentity).map(([key, value]) => [
        `hmux${key[0].toUpperCase()}${key.slice(1)}`,
        value,
      ]),
    ),
    processId: process.pid,
    observedAtMs: Date.now(),
  };
  const descriptorPath = join(backend, "control-plane.json");
  const writeDescriptor = () =>
    writeFileSync(descriptorPath, JSON.stringify(descriptor), { mode: 0o600 });
  if (published) writeDescriptor();
  const requests = [];
  const server = createServer((socket) => {
    let source = "";
    socket.on("data", async (chunk) => {
      source += chunk.toString();
      if (!source.includes("\n")) return;
      const request = JSON.parse(source.trim());
      requests.push(request);
      // onRequest answers false to answer nothing, or { error } to refuse; a
      // promise answers late.
      let answer = await onRequest?.({ descriptor, writeDescriptor, socket });
      if (answer === false) return;
      const asksForItsWait = request.operation === "backend.release" && request.body.waitsForPrevious === true;
      if (asksForItsWait && !knowsWait) {
        answer ??= { error: { code: "backend_release_invalid", message: "backend operation failed" } };
      }
      socket.end(
        `${JSON.stringify({
          schemaVersion: 1,
          apiVersion: "dure.backend-transport/v1",
          kind: answer?.error ? "dure.backend.error" : "dure.backend.response",
          requestId: request.requestId,
          backend: {
            id: "dure-local",
            generation: reportedGeneration ?? generation,
            protocol,
            capabilities,
            observedAtMs: Date.now(),
          },
          ...(answer?.error ? { error: answer.error } : {
            result: asksForItsWait
              ? { schemaVersion: 1, version: "0.2.150", waitsForPrevious }
              : { schemaVersion: 1, status },
          }),
        })}\n`,
      );
    });
  });
  const listen = async () => {
    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(socketPath, () => {
        server.off("error", reject);
        resolve();
      });
    });
    if (!windows) chmodSync(socketPath, 0o600);
  };
  await listen();
  cleanups.push(() => new Promise((resolve) => server.close(resolve)));
  if (differentClientExecutable) {
    const client = join(versionBin(root, "client", releases?.client), program("client-control-plane"));
    environment.DURE_CONTROL_PLANE_BIN = client;
    copyFileSync(controlPlane, client);
    if (!identicalClientExecutable) appendFileSync(client, "\n// Another verified bundle's payload.\n");
  }
  return {
    root,
    descriptor,
    descriptorPath,
    writeDescriptor,
    environment,
    requests,
    log,
    closeBackend: () => new Promise((resolve) => server.close(resolve)),
    reopenBackend: listen,
    endOwner: () => rmSync(generationHeld),
    serveLaunches: () => readFileSync(log, "utf8").split("\n").filter(Boolean)
      .map((line) => JSON.parse(line)).filter((args) => args[0] === "serve"),
    serveExited: () => existsSync(serveExit),
    runCli: (...args) => execFileAsync(process.execPath, [cliPath, ...args], {
      env: environment,
      timeout: 10_000,
    }),
    select: (activation = null) =>
      selectBackendProfileForRequest({
        cliScriptPath: join(root, "dure.mjs"),
        environment,
        activation,
      }),
  };
}

// A reboot can mount the installation's filesystems with other device numbers.
function recordOtherDeviceNumbers(state) {
  const { descriptor } = state;
  for (const [record, key] of [
    [descriptor.controlPlaneIdentity, "executableDevice"],
    [descriptor, "hmuxExecutableDevice"],
    [descriptor, "hmuxRuntimeExecutableDevice"],
    [descriptor, "hmuxDiscoveryDevice"],
  ]) {
    record[key] = String(BigInt(record[key]) + 1n);
  }
  state.writeDescriptor();
}

function optionValue(argv, option) {
  const index = argv.indexOf(option);
  return index === -1 ? undefined : argv[index + 1];
}

async function waitUntil(condition, timeoutMs = 5_000) {
  const deadline = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() > deadline) throw new Error("condition not reached");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

describe("older CLI joining a newer local backend", () => {
  it("uses a ready compatible generation without running the older binary or rewriting its descriptor", async () => {
    const state = await fixture();
    const before = readFileSync(state.descriptorPath);
    const selection = await state.select();
    expect(selection.managedLocal).toBe(true);
    expect(selection.profile.expected.generation).toBe(state.descriptor.generation);
    expect(new Set(state.requests.map((request) => request.operation))).toEqual(
      new Set(["backend.ping"]),
    );
    expect(readFileSync(state.log, "utf8")).toBe("");
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  });

  it("preserves a newer owner's catalog capability superset", async () => {
    const state = await fixture();
    await state.select();
    const catalogPath = join(state.root, "backend-profiles.json");
    const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
    catalog.profiles[0].expected.capabilities.push("future.operation");
    writeFileSync(catalogPath, JSON.stringify(catalog), { mode: 0o600 });
    const before = readFileSync(catalogPath);
    expect((await state.select()).managedLocal).toBe(true);
    expect(readFileSync(catalogPath)).toEqual(before);
  });

  it.each([
    [{ capabilities: CONTROL_PLANE_CAPABILITIES.slice(1) }, "backend_transport_capability_missing"],
    [{ protocol: { major: 2, minor: 0 } }, "backend_transport_protocol_incompatible"],
  ])("says this CLI is older than a service that no longer serves it (%j)", async (options, cause) => {
    const state = await fixture(options);
    const before = readFileSync(state.descriptorPath);
    const refusal = await state.select().catch((error) => error);
    expect(refusal).toMatchObject({ code: "cli_older_than_backend", cause: { code: cause } });
    expect(refusal.message).toContain("update Dure App, then run `dure install --global`");
    expect(localBackendErrorReport(refusal)).toMatchObject({
      status: "cli_update_required", action: { command: "dure install --global" },
    });
    expect(readFileSync(state.log, "utf8")).toBe("");
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  });

  it("names the channel's current CLI to a Session that kept an older one", async () => {
    const state = await fixture({ capabilities: CONTROL_PLANE_CAPABILITIES.slice(1) });
    const installRoot = join(state.root, "cli");
    const pinned = writeLauncherVersion({ buildId: "0.1.4+old", executable: state.environment.DURE_HMUX_BIN, installRoot });
    const current = writeLauncherVersion({ buildId: "0.1.4+new", executable: state.environment.DURE_HMUX_BIN, installRoot });
    const { launcher } = selectLauncherVersion({ commandDirectory: join(state.root, "bin"), installRoot, versionRoot: current.versionRoot });
    const refusal = await selectBackendProfileForRequest({
      cliScriptPath: pinned.scriptPath, environment: state.environment,
    }).catch((error) => error);
    const currentCli = realpathSync.native(launcher);
    expect(refusal).toMatchObject({ code: "cli_older_than_backend", currentCli });
    expect(refusal.message).toBe("this dure CLI is older than the running Dure backend, which no longer " +
      `serves it; run the current Dure CLI instead: ${currentCli}`);
    expect(localBackendErrorReport(refusal)).toMatchObject({
      status: "cli_update_required", retryable: false,
      action: { label: "Use the current Dure CLI", command: currentCli },
    });
  });

  it.each([
    [
      { reportedGeneration: "local-v1-22222222222222222222222222222222" },
      "backend_transport_generation_mismatch",
    ],
    [{ status: "recovering" }, "local_backend_unavailable"],
  ])(
    "refuses an incompatible or unready service without invoking the older binary (%j)",
    async (options, code) => {
      const state = await fixture(options);
      const before = readFileSync(state.descriptorPath);
      await expect(state.select()).rejects.toMatchObject({ code });
      expect(readFileSync(state.log, "utf8")).toBe("");
      expect(readFileSync(state.descriptorPath)).toEqual(before);
    },
  );

  it("refuses a generation descriptor changed during the handshake", async () => {
    const state = await fixture({
      onRequest: ({ descriptor, writeDescriptor }) => {
        descriptor.processId += 1;
        writeDescriptor();
      },
    });
    await expect(state.select()).rejects.toMatchObject({
      code: "local_backend_descriptor_changed",
    });
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  it("refuses a changed executable before connecting", async () => {
    const state = await fixture();
    state.descriptor.controlPlaneIdentity.executableSha256 = "0".repeat(64);
    state.writeDescriptor();
    await expect(state.select()).rejects.toMatchObject({
      code: "local_backend_executable_changed",
    });
    expect(state.requests).toEqual([]);
  });

  it("checks a remounted installation exactly once the service answers", async () => {
    const state = await fixture();
    recordOtherDeviceNumbers(state);
    await expect(state.select()).rejects.toMatchObject({
      code: "local_backend_executable_changed",
    });
    expect(state.requests).toHaveLength(1);
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  it("finds a stopped remounted installation unavailable, not changed", async () => {
    const state = await fixture();
    await state.closeBackend();
    recordOtherDeviceNumbers(state);
    await expect(state.select()).rejects.toMatchObject({
      code: "backend_transport_unavailable",
    });
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  it("refuses a legacy descriptor without executable identity", async () => {
    const state = await fixture();
    state.descriptor.schemaVersion = 3;
    delete state.descriptor.controlPlaneIdentity;
    state.writeDescriptor();
    await expect(state.select()).rejects.toMatchObject({ code: windows ? "local_backend_descriptor_invalid" : "cli_update_required" });
    expect(state.requests).toEqual([]);
  });

  it.skipIf(windows)("refuses a descriptor that is not owner-only (Unix mode bits)", async () => {
    const state = await fixture();
    chmodSync(state.descriptorPath, 0o644);
    await expect(state.select()).rejects.toMatchObject({
      code: "local_backend_descriptor_unsafe",
    });
    expect(state.requests).toEqual([]);
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  it("refuses malformed local state at the lifecycle boundary", async () => {
    const state = await fixture();
    writeFileSync(state.descriptorPath, "{}");
    await expect(state.select()).rejects.toMatchObject({
      code: "local_backend_descriptor_invalid",
    });
    expect(state.requests).toEqual([]);
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  it("does not launch the older binary when the newer endpoint is absent", async () => {
    const state = await fixture();
    await state.closeBackend();
    const before = readFileSync(state.descriptorPath);
    await expect(state.select()).rejects.toMatchObject({
      code: "backend_transport_unavailable",
    });
    expect(readFileSync(state.log, "utf8")).toBe("");
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  });

  it("refuses a different discovery root before connecting", async () => {
    const state = await fixture();
    const otherRoot = join(state.root, "other-discovery");
    mkdirSync(otherRoot, { mode: 0o700 });
    state.environment.HMUX_DISCOVERY_ROOT = otherRoot;
    await expect(state.select()).rejects.toMatchObject({
      code: "local_backend_executable_changed",
    });
    expect(state.requests).toEqual([]);
  });

  it("joins a newer owner that finishes its replacement, and leaves that to it", async () => {
    const state = await fixture({ waitsForPrevious: { waitedMs: 5, long: false } });
    state.descriptor.activationSourceGeneration =
      "local-v1-22222222222222222222222222222222";
    state.writeDescriptor();
    const intentRoot = join(state.root, "backend", "replacement-intents");
    mkdirSync(intentRoot, { mode: 0o700 });
    writeFileSync(
      join(intentRoot, `${state.descriptor.activationSourceGeneration}.json`),
      "{}",
      { mode: 0o600 },
    );
    expect((await state.select()).profile.expected.generation).toBe(state.descriptor.generation);
    expect(readFileSync(state.log, "utf8")).toBe("");
    expect(readdirSync(intentRoot)).toEqual([`${state.descriptor.activationSourceGeneration}.json`]);
  });
});

describe("compatible same-build backend reuse", () => {
  it.each([false, true])(
    "keeps the healthy generation without running bundle executables (different payload: %s)",
    async (differentClientExecutable) => {
      const state = await fixture({
        sameBuild: true,
        differentClientExecutable,
        capabilities: CONTROL_PLANE_CAPABILITIES,
      });
      const before = readFileSync(state.descriptorPath);
      const selected = await state.select();
      expect(selected.profile.expected.generation).toBe(state.descriptor.generation);
      expect(state.requests.map((request) => request.operation)).toEqual(["backend.ping"]);
      expect(readFileSync(state.descriptorPath)).toEqual(before);
      expect(readFileSync(state.log, "utf8")).toBe("");
      expect(existsSync(join(state.root, "backend", "replacement-intents"))).toBe(false);
    },
    10_000,
  );

  it.each([false, true])("stages the requested immutable bundle even when its binary matches (identical binary: %s)", async (identicalClientExecutable) => {
    const state = await fixture({
      sameBuild: true,
      differentClientExecutable: true,
      identicalClientExecutable,
      capabilities: CONTROL_PLANE_CAPABILITIES,
    });
    const before = readFileSync(state.descriptorPath);
    // The bounded executable records serve and exits; it never runs a real service.
    await expect(state.runCli("backend", "activate", "--json")).rejects.toMatchObject({
      code: 2,
      stderr: expect.stringContaining('"code":"recovering"'),
    });
    const commands = readFileSync(state.log, "utf8").trim().split("\n").map(JSON.parse);
    const launches = commands.filter((args) => args[0] === "serve");
    expect(launches).toHaveLength(1);
    expect(launches[0]).toContain("--staged");
    expect(launches[0]).toContain(state.descriptor.generation);
    const intent = JSON.parse(readFileSync(join(
      state.root, "backend", "replacement-intents", `${state.descriptor.generation}.json`,
    ), "utf8"));
    expect(intent.source.buildId).toBe(CONTROL_PLANE_BUILD_ID);
    expect(intent.target.buildId).toBe(CONTROL_PLANE_BUILD_ID);
    expect(intent.target.controlPlaneIdentity.executablePath).toBe(state.environment.DURE_CONTROL_PLANE_BIN);
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  }, 10_000);

  it("reuses an explicit activation of the same exact installation", async () => {
    const state = await fixture({ sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES });
    const before = readFileSync(state.descriptorPath);
    const result = await state.runCli("backend", "activate", "--json");
    expect(JSON.parse(result.stdout)).toMatchObject({
      status: "ready", authority: { generation: state.descriptor.generation },
    });
    expect(readFileSync(state.descriptorPath)).toEqual(before);
    const commands = readFileSync(state.log, "utf8").trim().split("\n").map(JSON.parse);
    expect(commands.filter((args) => args[0] === "serve")).toEqual([]);
    expect(existsSync(join(state.root, "backend", "replacement-intents"))).toBe(false);
  });

  it.skipIf(windows)("does not accept a shared socket just because the build is compatible (Unix mode bits)", async () => {
    const state = await fixture({ sameBuild: true, differentClientExecutable: true });
    chmodSync(state.descriptor.socketPath, 0o660);
    await expect(state.select()).rejects.toMatchObject({ code: "backend_transport_peer_untrusted" });
    expect(readFileSync(state.log, "utf8")).toBe("");
  }, 10_000);

  it("refuses activation of a default external profile before touching a local owner", async () => {
    const state = await fixture({ sameBuild: true, differentClientExecutable: true });
    await state.select();
    const catalogPath = join(state.root, "backend-profiles.json");
    const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
    const managed = catalog.profiles[0];
    managed.default = false;
    catalog.profiles.push({
      ...structuredClone(managed), id: "external", default: true,
      expected: { ...managed.expected, backendId: "external" },
    });
    writeFileSync(catalogPath, JSON.stringify(catalog), { mode: 0o600 });
    const requestsBefore = state.requests.length;
    await expect(state.select({ allowDowngrade: false })).rejects.toMatchObject({ code: "local_backend_activation_not_managed" });
    expect(state.requests).toHaveLength(requestsBefore);
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  it("reconciles from the real CLI without activating another same-build payload", async () => {
    const state = await fixture({ sameBuild: true, differentClientExecutable: true });
    const before = readFileSync(state.descriptorPath);
    const result = await state.runCli("backend", "reconcile", "--json");
    expect(JSON.parse(result.stdout)).toMatchObject({
      status: "ready", authority: { generation: state.descriptor.generation },
    });
    expect(readFileSync(state.descriptorPath)).toEqual(before);
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  // The app takes a reconcile that succeeds for a backend that is ready.
  it("doesn't call an owner ready that has long been waiting for the older one", async () => {
    const state = await fixture({ sameBuild: true, waitsForPrevious: { waitedMs: 180_000, long: true, release: "0.2.146" } });
    await expect(state.runCli("backend", "reconcile", "--json")).rejects.toMatchObject({
      code: 2,
      stderr: expect.stringMatching(/"code":"recovering".*`dure backend previous` shows it/),
    });
    // Any other command gets its answer from the backend.
    await state.select();
  });

  it("takes the place of an owner that waits for a CLI to finish its update, as older releases do", async () => {
    const state = await fixture({
      sameBuild: true, differentClientExecutable: true, knowsWait: false, capabilities: CONTROL_PLANE_CAPABILITIES,
    });
    expect((await state.select()).profile.expected.generation).toBe(state.descriptor.generation);
    state.descriptor.activationSourceGeneration = "local-v1-22222222222222222222222222222222";
    state.writeDescriptor();
    // Without an intent it waits for nothing.
    await state.runCli("backend", "reconcile", "--json");
    expect(state.serveLaunches()).toEqual([]);

    const intents = join(state.root, "backend", "replacement-intents");
    mkdirSync(intents, { mode: 0o700 });
    writeFileSync(join(intents, `${state.descriptor.activationSourceGeneration}.json`), "{}", { mode: 0o600 });
    await expect(state.select()).rejects.toMatchObject({ code: "recovering" });
    expect(state.serveLaunches()).toHaveLength(1);
    expect(state.serveLaunches()[0]).toEqual(expect.arrayContaining(["--staged", state.descriptor.generation]));
  }, 15_000);

  it("does not replace or replay on an incomplete response, and a later request can reconnect", async () => {
    let interrupted = false;
    const state = await fixture({
      sameBuild: true,
      differentClientExecutable: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
      onRequest: ({ socket }) => {
        if (interrupted) return;
        interrupted = true;
        socket.destroy();
        return false;
      },
    });
    const before = readFileSync(state.descriptorPath);
    await expect(state.select()).rejects.toMatchObject({ code: "backend_transport_malformed_response" });
    expect(state.requests).toHaveLength(1);
    expect(readFileSync(state.log, "utf8")).toBe("");
    expect((await state.select()).profile.expected.generation).toBe(state.descriptor.generation);
    expect(readFileSync(state.descriptorPath)).toEqual(before);
    const commands = readFileSync(state.log, "utf8").trim().split("\n").filter(Boolean).map(JSON.parse);
    expect(commands.filter((args) => args[0] === "serve")).toEqual([]);
  });

  it.each([
    ["the same device numbers", () => {}],
    ["remounted device numbers", recordOtherDeviceNumbers],
  ])("keeps exact-generation restart when the matching endpoint is unavailable (%s)", async (_, remount) => {
    const state = await fixture({ sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES });
    await state.closeBackend();
    remount(state);
    await expect(state.select()).rejects.toMatchObject({ code: "recovering" });
    const commands = readFileSync(state.log, "utf8").trim().split("\n").map(JSON.parse);
    const launches = commands.filter((args) => args[0] === "serve");
    expect(launches).toHaveLength(1);
    expect(launches[0]).toContain(state.descriptor.generation);
    expect(launches[0]).not.toContain("--staged");
  }, 10_000);

  // Many releases share one build id, so another installation of it may be an
  // older release than the one recorded (#1724).
  it.each([false, true])(
    "restarts the recorded installation, never its own, when the owner does not answer (identical binary: %s)",
    async (identicalClientExecutable) => {
      const state = await fixture({
        sameBuild: true,
        differentClientExecutable: true,
        identicalClientExecutable,
        capabilities: CONTROL_PLANE_CAPABILITIES,
      });
      await state.closeBackend();
      const before = readFileSync(state.descriptorPath);
      // The bounded executable records serve and exits, as a control plane
      // exits when the generation's process still holds its lock.
      await expect(state.select()).rejects.toMatchObject({ code: "recovering" });
      const launches = state.serveLaunches();
      expect(launches).toHaveLength(1);
      expect(optionValue(launches[0], "--launch-executable"))
        .toBe(state.descriptor.controlPlaneIdentity.executablePath);
      expect(optionValue(launches[0], "--expected-generation")).toBe(state.descriptor.generation);
      expect(launches[0]).not.toContain("--staged");
      expect(existsSync(join(state.root, "backend", "replacement-intents"))).toBe(false);
      expect(readFileSync(state.descriptorPath)).toEqual(before);
    },
    10_000,
  );

  // Each release pins its Node, and its Claude driver runs on no other.
  it.skipIf(windows)("restarts an older release on the Node that release carries", async () => {
    const state = await fixture({
      sameBuild: true,
      differentClientExecutable: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
    });
    const bin = dirname(state.descriptor.controlPlaneIdentity.executablePath);
    const driver = join(bin, "provider-drivers", "claude");
    const sdk = join(driver, "node_modules", "@anthropic-ai", "claude-agent-sdk");
    mkdirSync(sdk, { recursive: true });
    for (const name of ["dure.mjs", "node", "dure-claude-process-relay"]) {
      writeFileSync(join(bin, name), "#!/bin/sh\n", { mode: 0o755 });
    }
    writeFileSync(join(driver, "shared-sdk-host-entrypoint.mjs"), "export {};\n", { mode: 0o600 });
    writeFileSync(join(driver, "package.json"), JSON.stringify({
      engines: { node: "24.1.2" },
      dependencies: { "@anthropic-ai/claude-agent-sdk": "0.3.234" },
    }));
    writeFileSync(join(sdk, "package.json"), JSON.stringify({ version: "0.3.234", claudeCodeVersion: "2.1.234" }));
    await state.closeBackend();
    await expect(state.select()).rejects.toMatchObject({ code: "recovering" });
    const launches = state.serveLaunches();
    expect(launches).toHaveLength(1);
    expect(optionValue(launches[0], "--claude-node-bin")).toBe(realpathSync(join(bin, "node")));
  }, 10_000);

  it("joins a restarted owner that answered before this CLI read its new descriptor", async () => {
    let published;
    const state = await fixture({
      sameBuild: true,
      serveMs: windows ? 14_000 : undefined,
      capabilities: CONTROL_PLANE_CAPABILITIES,
      // A restarted service publishes its descriptor before its first answer.
      onRequest: ({ descriptor, writeDescriptor }) => {
        if (!published || descriptor.processId === published.processId) return;
        Object.assign(descriptor, published);
        writeDescriptor();
      },
    });
    const observed = structuredClone(state.descriptor);
    await state.closeBackend();
    recordOtherDeviceNumbers(state);
    const selection = state.select();
    await waitUntil(() => state.serveLaunches().length > 0);
    published = { ...observed, processId: observed.processId + 1 };
    await state.reopenBackend();
    const selected = await selection;
    expect(selected.profile.expected.generation).toBe(observed.generation);
    expect(JSON.parse(readFileSync(state.descriptorPath, "utf8"))).toEqual(published);
  }, 10_000);

  it("joins a slow owner once it answers instead of replacing it", async () => {
    const state = await fixture({
      sameBuild: true,
      serveMs: windows ? 14_000 : undefined,
      differentClientExecutable: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
    });
    await state.closeBackend();
    const before = readFileSync(state.descriptorPath);
    const selection = state.select();
    await waitUntil(() => state.serveLaunches().length > 0);
    await state.reopenBackend();
    const selected = await selection;
    expect(selected.profile.expected.generation).toBe(state.descriptor.generation);
    expect(state.serveLaunches()).toHaveLength(1);
    expect(existsSync(join(state.root, "backend", "replacement-intents"))).toBe(false);
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  }, 10_000);

  it.each([
    [{ protocol: { major: 2, minor: 0 } }, "backend_transport_protocol_incompatible"],
    [{ status: "recovering" }, "local_backend_unavailable"],
  ])("refuses a same-build owner whose handshake is not compatible (%j)", async (options, code) => {
    const state = await fixture({ ...options, sameBuild: true, differentClientExecutable: true });
    await expect(state.select()).rejects.toMatchObject({ code });
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  // An app update installs its CLI before it activates its backend, so until
  // then the new CLI meets the release before it (#2671).
  it("joins an older release of its build for what that release serves", async () => {
    const served = CONTROL_PLANE_CAPABILITIES.filter((capability) => capability !== "agent_mute.v1");
    const state = await fixture({ sameBuild: true, differentClientExecutable: true, capabilities: served });
    const before = readFileSync(state.descriptorPath);
    const selected = await state.select();
    expect(selected.managedLocal).toBe(true);
    expect(selected.profile.expected.generation).toBe(state.descriptor.generation);
    expect(new Set(selected.profile.expected.capabilities)).toEqual(new Set(served));
    const catalogPath = join(state.root, "backend-profiles.json");
    const catalog = readFileSync(catalogPath);
    expect((await state.select()).profile).toEqual(selected.profile);
    expect(readFileSync(catalogPath)).toEqual(catalog);
    expect(readFileSync(state.descriptorPath)).toEqual(before);
    expect(readFileSync(state.log, "utf8")).toBe("");
  });

  // An update to such a release can still be waiting for the backend it
  // replaced when the command asks (#1995).
  it("joins one that still waits for the backend it replaced, and records only what it serves", async () => {
    const served = CONTROL_PLANE_CAPABILITIES.filter((capability) => capability !== "agent_mute.v1");
    const state = await fixture({
      sameBuild: true, differentClientExecutable: true, capabilities: served,
      waitsForPrevious: { waitedMs: 5, long: false },
    });
    state.descriptor.activationSourceGeneration = "local-v1-22222222222222222222222222222222";
    state.writeDescriptor();
    const intents = join(state.root, "backend", "replacement-intents");
    mkdirSync(intents, { mode: 0o700 });
    writeFileSync(join(intents, `${state.descriptor.activationSourceGeneration}.json`), "{}", { mode: 0o600 });
    const selected = await state.select();
    expect(selected.profile.expected.generation).toBe(state.descriptor.generation);
    expect(new Set(selected.profile.expected.capabilities)).toEqual(new Set(served));
    const catalog = JSON.parse(readFileSync(join(state.root, "backend-profiles.json"), "utf8"));
    expect(new Set(catalog.profiles[0].expected.capabilities)).toEqual(new Set(served));
    // It asked that backend whether it waits, and left the waiting to it.
    expect(state.requests.map((request) => request.operation)).toEqual(["backend.release", "backend.ping"]);
    expect(state.serveLaunches()).toEqual([]);
  });

  it("records what a generation serves once a newer CLI knows more of it", async () => {
    const state = await fixture({ sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES });
    await state.select();
    const catalogPath = join(state.root, "backend-profiles.json");
    const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
    const recorded = catalog.profiles[0].expected;
    recorded.capabilities = recorded.capabilities.filter((capability) => capability !== "agent_mute.v1");
    writeFileSync(catalogPath, JSON.stringify(catalog), { mode: 0o600 });
    expect((await state.select()).profile.expected.capabilities).toContain("agent_mute.v1");
  });

  // Both change when another command switches the backend and records it, as an
  // app update does while agents keep sending (#2671).
  it("reads the descriptor again when it changed during the handshake", async () => {
    let switched = false;
    const state = await fixture({
      sameBuild: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
      onRequest: ({ descriptor, writeDescriptor }) => {
        if (switched) return;
        switched = true;
        descriptor.processId += 1;
        writeDescriptor();
      },
    });
    expect((await state.select()).profile.expected.generation).toBe(state.descriptor.generation);
    expect(state.requests).toHaveLength(2);
    expect(state.serveLaunches()).toEqual([]);
  });

  it("joins the backend that took the place of one that stopped before it was asked", async () => {
    const state = await fixture({ sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES });
    const replaced = "local-v1-22222222222222222222222222222222";
    writeFileSync(state.descriptorPath, JSON.stringify({
      ...state.descriptor, generation: replaced, socketPath: socketPathOf(join(state.root, "backend"), replaced),
    }), { mode: 0o600 });
    // The selection reads that descriptor at once and asks its socket, which is
    // gone; it hears so only after the switch is published here.
    const selection = state.select();
    state.writeDescriptor();
    expect((await selection).profile.expected.generation).toBe(state.descriptor.generation);
    expect(state.serveLaunches()).toEqual([]);
  });

  it("reads the catalog again when another command recorded the backend first", async () => {
    let recordedElsewhere;
    const state = await fixture({
      sameBuild: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
      onRequest: () => {
        if (!recordedElsewhere) return;
        writeFileSync(join(state.root, "backend-profiles.json"), recordedElsewhere, { mode: 0o600 });
      },
    });
    await state.select();
    const catalogPath = join(state.root, "backend-profiles.json");
    const complete = readFileSync(catalogPath);
    const older = JSON.parse(complete);
    older.profiles[0].expected.capabilities = older.profiles[0].expected.capabilities
      .filter((capability) => capability !== "agent_mute.v1");
    writeFileSync(catalogPath, JSON.stringify(older), { mode: 0o600 });
    recordedElsewhere = complete;
    expect((await state.select()).profile.expected.capabilities).toContain("agent_mute.v1");
    expect(readFileSync(catalogPath)).toEqual(complete);
  });

  it("does not repeat an activation whose descriptor changed", async () => {
    const state = await fixture({
      sameBuild: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
      differentClientExecutable: true,
      onRequest: ({ descriptor, writeDescriptor }) => {
        descriptor.processId += 1;
        writeDescriptor();
      },
    });
    await expect(state.select({ allowDowngrade: false })).rejects.toMatchObject({
      code: "local_backend_descriptor_changed",
    });
    expect(state.requests).toHaveLength(1);
    expect(state.serveLaunches()).toEqual([]);
  });

  it("asks an older release of its build to take the real CLI's send", async () => {
    const state = await fixture({
      sameBuild: true,
      differentClientExecutable: true,
      capabilities: CONTROL_PLANE_CAPABILITIES.filter((capability) => capability !== "agent_mute.v1"),
    });
    await state.runCli("backend", "reconcile", "--json");
    // The fixture knows no Session, so the send ends there, past the join.
    const refusal = await state.runCli("send", "session-2671", "hello").catch((error) => error);
    expect(refusal.stderr).not.toContain("The backend cannot be used");
    expect(state.requests.map((request) => request.operation)).toContain("agent_spawn.list");
    expect(readFileSync(state.log, "utf8")).toBe("");
  }, 10_000);

  it("names the capability an older release of its build lacks to the command that needs it", async () => {
    const state = await fixture({
      sameBuild: true,
      differentClientExecutable: true,
      capabilities: CONTROL_PLANE_CAPABILITIES.filter((capability) => capability !== "phone_hub.v1"),
    });
    await expect(state.runCli("backend", "team-trial")).rejects.toMatchObject({
      stderr: expect.stringContaining("(phone_hub.v1)"),
    });
    expect(new Set(state.requests.map((request) => request.operation))).toEqual(new Set(["backend.ping"]));
    expect(readFileSync(state.log, "utf8")).toBe("");
  }, 10_000);
});

// While every request slot is in use, the control plane refuses even
// backend.ping at admission (admit_request), and frees a slot within seconds.
describe("activating another release of the same build", () => {
  async function releasesFixture(recorded, client) {
    return fixture({
      sameBuild: true,
      differentClientExecutable: true,
      capabilities: CONTROL_PLANE_CAPABILITIES,
      releases: { recorded, client },
    });
  }

  function staged(state) {
    const launches = state.serveLaunches();
    return launches.length === 1 &&
      launches[0].includes("--staged") &&
      existsSync(join(state.root, "backend", "replacement-intents", `${state.descriptor.generation}.json`));
  }

  it.each([
    ["answers", () => {}],
    ["has stopped", (state) => state.closeBackend()],
  ])("refuses to put an older release in place of a newer one that %s, naming both", async (_, stop) => {
    const state = await releasesFixture(release("0.2.200"), release("0.2.100"));
    await stop(state);
    const before = readFileSync(state.descriptorPath);

    const refused = state.runCli("backend", "activate", "--json");

    await expect(refused).rejects.toMatchObject({ code: 2 });
    const receipt = JSON.parse((await refused.catch((error) => error)).stderr);
    expect(receipt.error).toEqual({
      code: "local_backend_release_downgrade",
      message: "the local backend runs Dure 0.2.200, newer than this CLI's 0.2.100; " +
        "pass --allow-downgrade to activate 0.2.100 in its place anyway",
    });
    expect(state.serveLaunches()).toEqual([]);
    expect(existsSync(join(state.root, "backend", "replacement-intents", `${state.descriptor.generation}.json`)))
      .toBe(false);
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  }, 10_000);

  it("puts the older release in place when the downgrade is allowed", async () => {
    const state = await releasesFixture(release("0.2.200"), release("0.2.100"));

    // The bounded executable records serve and exits; it never runs a real service.
    await expect(state.runCli("backend", "activate", "--allow-downgrade", "--json")).rejects.toMatchObject({
      code: 2,
      stderr: expect.stringContaining('"code":"recovering"'),
    });

    expect(staged(state)).toBe(true);
  }, 10_000);

  it.each([
    ["a newer release", release("0.2.100"), release("0.2.200")],
    ["the same release", release("0.2.200"), release("0.2.200")],
    ["a development build, whose version is main's", release("0.2.200"), release("0.2.100", "dev-qa")],
    ["over a development build", release("0.2.200", "dev-qa"), release("0.2.100")],
    ["over an installation that names no release", undefined, release("0.2.100")],
  ])("activates %s", async (_, recorded, client) => {
    const state = await releasesFixture(recorded, client);

    await expect(state.runCli("backend", "activate", "--json")).rejects.toMatchObject({
      stderr: expect.stringContaining('"code":"recovering"'),
    });

    expect(staged(state)).toBe(true);
  }, 10_000);

  // A stable install built from main can be a newer build whose package
  // version still lags the last release: the build order decides.
  it.each([["reconcile"], ["activate"]])("lets %s upgrade an older build whatever its release says", async (command) => {
    const state = await releasesFixture(release("0.2.200"), release("0.2.100"));
    state.descriptor.buildId = CONTROL_PLANE_BUILD_ID.replace(
      /\/v(\d+)-/,
      (_, sequence) => `/v${Number(sequence) - 1}-`,
    );
    state.writeDescriptor();

    await expect(state.runCli("backend", command, "--json")).rejects.toMatchObject({
      stderr: expect.stringContaining('"code":"recovering"'),
    });

    expect(staged(state)).toBe(true);
  }, 10_000);

  it("takes --allow-downgrade only for an activation", async () => {
    const state = await releasesFixture(release("0.2.200"), release("0.2.100"));

    await expect(state.runCli("backend", "reconcile", "--allow-downgrade")).rejects.toMatchObject({
      stderr: expect.stringContaining("Usage: dure backend reconcile [--backend ID] [--json]"),
    });
    expect(state.serveLaunches()).toEqual([]);
  });
});

describe("joining a backend whose request slots are all in use", () => {
  /** onRequest for an owner that refuses `busy.pings` more requests as busy. */
  function busyOwner() {
    const busy = { pings: 0 };
    const onRequest = () => {
      if (busy.pings <= 0) return undefined;
      busy.pings -= 1;
      return { error: { code: "backend_busy", message: "backend request capacity is exhausted",
        details: { disposition: "retry_same" } } };
    };
    return { busy, onRequest };
  }

  it("asks again and joins the owner once it answers, without restarting it", async () => {
    const { busy, onRequest } = busyOwner();
    busy.pings = 2;
    const state = await fixture({ sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES, onRequest });
    const before = readFileSync(state.descriptorPath);
    const selected = await state.select();
    expect(selected.profile.expected.generation).toBe(state.descriptor.generation);
    expect(state.requests.map((request) => request.operation)).toEqual(Array(3).fill("backend.ping"));
    expect(readFileSync(state.log, "utf8")).toBe("");
    expect(readFileSync(state.descriptorPath)).toEqual(before);
  }, 10_000);

  it("says how long it stayed busy and to run the send again when the real CLI's send is refused", async () => {
    const { busy, onRequest } = busyOwner();
    const state = await fixture({ sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES, onRequest });
    await state.runCli("backend", "reconcile", "--json");
    const pings = state.requests.length;
    busy.pings = Infinity;
    await expect(state.runCli("send", "session-2125", "hello")).rejects.toMatchObject({
      stderr: expect.stringContaining("The backend cannot be used (backend_busy): the backend rejected the request. " +
        "All its request slots stayed in use for about 4 s; run the same command again shortly. Nothing was sent."),
    });
    expect(state.requests.slice(pings).map((request) => request.operation)).toEqual(Array(4).fill("backend.ping"));
    expect(readFileSync(state.log, "utf8")).toBe("");
  }, 15_000);
});

// A busy computer's backend accepts no connection for a while once its queue is
// full, and the endpoint then refuses as one without a process does (#3957).
describe("an owner that runs and refuses connections", () => {
  const refusing = async (options) => {
    const state = await fixture({
      sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES, generationRuns: true, ...options,
    });
    await state.closeBackend();
    return state;
  };
  const probes = (state) => readFileSync(state.log, "utf8").includes("await-generation-stopped");

  it("is joined once it accepts again, and nothing is started beside it", async () => {
    const state = await refusing();
    const selection = state.select();
    await waitUntil(() => probes(state));
    await state.reopenBackend();
    expect((await selection).profile.expected.generation).toBe(state.descriptor.generation);
    const commands = readFileSync(state.log, "utf8").trim().split("\n").filter(Boolean)
      .map((line) => JSON.parse(line)[0]);
    expect(commands).toEqual(["await-generation-stopped"]);
    expect(state.serveLaunches()).toEqual([]);
  }, 20_000);

  it("refuses as recovering without spawning identity, preflight, or serve when generation state is indeterminate", async () => {
    const state = await refusing({ generationRuns: false, generationProbeStatus: 9 });
    await expect(state.select()).rejects.toMatchObject({ code: "recovering" });
    const commands = readFileSync(state.log, "utf8").trim().split("\n").filter(Boolean)
      .map((line) => JSON.parse(line)[0]);
    expect(commands).toEqual(["await-generation-stopped"]);
    expect(state.serveLaunches()).toEqual([]);
  }, 10_000);

  it("rejects a missing control-plane executable instead of masking it as recovering", async () => {
    const state = await refusing();
    state.environment.DURE_CONTROL_PLANE_BIN = join(state.root, "missing-control-plane");
    await expect(state.select()).rejects.toMatchObject({ code: "local_backend_executable_missing" });
    expect(readFileSync(state.log, "utf8")).toBe("");
  }, 10_000);

  it("gets longer than 3 s to answer a request it accepted", async () => {
    let answersAfterMs = 4_000;
    const state = await refusing({
      onRequest: async () => {
        await new Promise((resolve) => setTimeout(resolve, answersAfterMs));
        answersAfterMs = 0;
      },
    });
    const selection = state.select();
    await waitUntil(() => probes(state));
    await state.reopenBackend();
    expect((await selection).profile.expected.generation).toBe(state.descriptor.generation);
    // The slow request, which was not given up, then the join's own.
    expect(state.requests.map((request) => request.operation)).toEqual(["backend.ping", "backend.ping"]);
    expect(state.serveLaunches()).toEqual([]);
  }, 20_000);

  it("is joined although it refuses again between two requests", async () => {
    let refusesAgain = true;
    const state = await refusing({
      onRequest: () => {
        if (!refusesAgain) return;
        refusesAgain = false;
        void state.closeBackend().then(() => setTimeout(state.reopenBackend, 300));
      },
    });
    const selection = state.select();
    await waitUntil(() => probes(state));
    await state.reopenBackend();
    expect((await selection).profile.expected.generation).toBe(state.descriptor.generation);
    expect(state.serveLaunches()).toEqual([]);
  }, 20_000);

  it("is not said to run when it ended during the wait", async () => {
    const state = await refusing();
    const selection = state.select().catch((error) => error);
    await waitUntil(() => probes(state));
    state.endOwner();
    const refusal = await selection;
    expect(refusal.code).toBe("recovering");
    expect(refusal.message).not.toContain("is running");
    // The next command starts it.
    await expect(state.select()).rejects.toMatchObject({ code: "recovering" });
    expect(state.serveLaunches()).toHaveLength(1);
  }, 40_000);

  it("is said to run without answering, not to be switching, when it stays silent", async () => {
    const state = await refusing();
    const refusal = await state.select().catch((error) => error);
    expect(localBackendErrorReport(refusal)).toMatchObject({
      status: "recovering",
      retryable: true,
      error: {
        code: "recovering",
        message: "the local backend is running but doesn't answer, as when this computer is overloaded; " +
          "run the same command again in a minute, or see `dure backend status`",
      },
    });
    expect(state.serveLaunches()).toEqual([]);
  }, 25_000);
});

// A slower machine's new control plane can take longer than 4 s to open or
// migrate its store (#1976). Each fixture service runs without answering
// until the test publishes it. The bounds themselves are in
// dure-cli-local-backend-service-wait.test.mjs.
describe("a service this CLI started", () => {
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const settled = (promise) => promise.then((value) => ({ value }), (error) => ({ error }));

  it("waits past 4 s for the first service of a new home while its process runs", async () => {
    const state = await fixture({
      sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES, published: false, serveMs: 14_000,
    });
    const selection = settled(state.select());
    await waitUntil(() => state.serveLaunches().length === 1);
    await sleep(4_500);
    state.writeDescriptor();
    expect(await selection).toMatchObject({
      value: { profile: { expected: { generation: state.descriptor.generation } } },
    });
    expect(state.serveLaunches()[0]).not.toContain("--expected-generation");
    expect(state.serveExited()).toBe(false);
  });

  it("waits past 4 s for a restarted owner while its process runs", async () => {
    const state = await fixture({
      sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES, serveMs: 14_000,
    });
    await state.closeBackend();
    const selection = settled(state.select());
    await waitUntil(() => state.serveLaunches().length === 1);
    await sleep(4_500);
    await state.reopenBackend();
    expect(await selection).toMatchObject({
      value: { profile: { expected: { generation: state.descriptor.generation } } },
    });
    expect(state.serveExited()).toBe(false);
  });

  it("stops waiting 4 s after the process it started exits", async () => {
    const state = await fixture({
      sameBuild: true, capabilities: CONTROL_PLANE_CAPABILITIES, published: false, serveMs: 4_500,
    });
    const selection = state.select().then(
      (value) => ({ value }),
      (error) => ({ error, afterExit: state.serveExited() }),
    );
    await waitUntil(state.serveExited, 20_000);
    // Later than those 4 s, and earlier than the 15 s a running one gets: a CLI
    // that kept waiting would join this descriptor.
    await sleep(6_000);
    state.writeDescriptor();
    expect(await selection).toMatchObject({ error: { code: "recovering" }, afterExit: true });
  });
});
