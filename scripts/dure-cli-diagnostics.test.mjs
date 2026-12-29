import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  createDiagnosticReport,
  currentChannelLauncher,
  evaluateDiagnosticCheck,
  formatDiagnosticReport,
  inspectAppRuntime,
  inspectCliIdentity,
  parseDiagnosticRequirements,
  supportsHmuxCapability,
  versionReport,
} from "../cli/lib/runtime-diagnostics.mjs";
import {
  createDureCliInstallerFixture,
  dureCliInstallerFixtureEnvironment,
  writeControlPlaneFixture,
} from "./lib/dure-cli-install-test-fixture.mjs";
import { dureCliVersionExpectation } from "./lib/dure-cli-version-test-fixture.mjs";
import { selectLauncherVersion, writeLauncherVersion } from "./lib/dure-cli-launcher-test-fixture.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const temporaryDirectories = [];

function temporaryDirectory(name) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), name));
  temporaryDirectories.push(directory);
  return directory;
}

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

// V8 records the CLI's own calls separately from the launcher's mandatory verification.
function runIdentityCommand(home, entry, args, environment, status = 0) {
  const coverage = fs.mkdtempSync(path.join(home, "coverage-"));
  const result = spawnSync(process.execPath, [entry, ...args], {
    env: { ...environment, NODE_V8_COVERAGE: coverage },
    encoding: "utf8",
  });
  expect(result.status, result.stderr).toBe(status);
  const diagnostics = fs.readdirSync(coverage)
    .flatMap((name) => JSON.parse(fs.readFileSync(path.join(coverage, name), "utf8")).result)
    .find(({ url }) => url.endsWith("/lib/runtime-diagnostics.mjs"));
  const calls = Object.fromEntries(
    diagnostics.functions.map(({ functionName, ranges }) => [functionName, ranges[0].count]),
  );
  const expected = args[0] === "diagnostics" ? 1 : 0;
  expect.soft(calls, args.join(" ")).toMatchObject({
    pathCommand: expected,
    pathSelectsCli: expected,
    inspectChannelLauncher: expected,
  });
  return result.stdout;
}

function identityFixture(layout) {
  const home = temporaryDirectory("dure-cli-identity-");
  const commandDirectory = path.join(home, "bin");
  const environment = scriptTestEnvironment({
    HOME: home,
    DURE_HOME: path.join(home, ".dure"),
    HMUX_DISCOVERY_ROOT: path.join(home, "discovery"),
    DURE_APP_CHANNEL: "stable",
    PATH: commandDirectory,
  });
  const script = path.resolve("cli/dure.mjs");
  if (layout === "source") {
    return { home, environment, entry: script, binary: fs.realpathSync(script), buildId: null, sourceRevision: null };
  }

  const repository = createDureCliInstallerFixture(home);
  const root = path.join(home, "installed");
  const executable = path.join(home, "dure-control-plane");
  writeControlPlaneFixture(executable);
  // Older installs bind the channel without recording a source revision.
  const sourceRevision = layout === "legacy" ? null : "a".repeat(40);
  execFileSync(process.execPath, ["scripts/install-dure-cli.mjs"], {
    cwd: repository,
    env: dureCliInstallerFixtureEnvironment(repository, {
      ...environment,
      PATH: process.env.PATH,
      DURE_CLI_INSTALL_DIR: commandDirectory,
      DURE_CLI_INSTALL_ROOT: root,
      DURE_CONTROL_PLANE_BIN: executable,
      DURE_HMUX_BIN: executable,
      DURE_HMUX_RUNTIME_BIN: executable,
      DURE_HMUX_BUILD_ID: "hmux-identity-test",
      DURE_CLI_SOURCE_REVISION: sourceRevision ?? undefined,
    }),
    stdio: "pipe",
  });
  const version = fs.realpathSync(path.join(root, "current"));
  const binary = path.join(version, "bin", "dure.mjs");
  const command = path.join(commandDirectory, "dure");
  const launcher = fs.realpathSync(command);
  if (layout === "mismatched") fs.appendFileSync(launcher, "\n// different launcher\n");
  if (layout === "missing") fs.unlinkSync(launcher);
  const entry = layout === "missing" || layout === "mismatched" ? binary : command;
  return { home, environment, entry, binary, buildId: path.basename(version), sourceRevision };
}

function response(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function serverDescriptor(overrides = {}) {
  return {
    schemaVersion: 1,
    apiVersion: 1,
    packageVersion: "0.1.4",
    buildId: "0.1.4+app",
    port: 6767,
    token: "secret-control-token",
    channel: "stable",
    generation: "generation-1",
    processId: 42,
    startedAtUnixMs: 123,
    ...overrides,
  };
}

function currentCompatibility() {
  return {
    mode: "current",
    comparisonBasis: "runtime-fingerprint",
    frontendBuildId: "0.1.4+frontend",
    frontendSourceRevision: "0123456789ab",
    frontendWorktreeOverlay: "present",
    frontendRuntimeFingerprint:
      "git-object-v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    backend: {
      name: "Dure",
      packageVersion: "0.1.4",
      protocolVersion: 1,
      buildId: "0.1.4+backend",
      runtimeFingerprint:
        "git-object-v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      features: ["app.runtime-fingerprint-v1"],
    },
    missingFeatures: [],
  };
}

describe("Dure runtime diagnostics", () => {
  it("accepts additive Hmux capability manifests", () => {
    const capability = "managed_screen_read_v1";

    expect(
      supportsHmuxCapability(
        { schemaVersion: 1, capabilities: [capability] },
        capability,
      ),
    ).toBe(true);
    expect(
      supportsHmuxCapability(
        {
          schemaVersion: 2,
          capabilities: [capability],
          buildInfo: { source: "hmux_cli" },
        },
        capability,
      ),
    ).toBe(true);
    expect(
      supportsHmuxCapability(
        { schemaVersion: 2, capabilities: [] },
        capability,
      ),
    ).toBe(false);
    expect(
      supportsHmuxCapability(
        { schemaVersion: 0, capabilities: [capability] },
        capability,
      ),
    ).toBe(false);
  });

  it("reads immutable identity and detects the exact PATH binary", () => {
    const root = temporaryDirectory("dure-cli-identity-");
    const versionRoot = path.join(root, "versions", "0.1.4+fixture");
    const binary = path.join(versionRoot, "bin", "dure");
    const commandDirectory = path.join(root, "commands");
    fs.mkdirSync(path.dirname(binary), { recursive: true });
    fs.mkdirSync(commandDirectory);
    fs.writeFileSync(binary, "#!/usr/bin/env node\n", { mode: 0o755 });
    fs.writeFileSync(
      path.join(versionRoot, "install.json"),
      JSON.stringify({
        schemaVersion: 3,
        command: "dure",
        packageVersion: "0.1.4",
        buildId: "0.1.4+fixture",
      }),
    );
    const command = path.join(commandDirectory, "dure");
    fs.symlinkSync(binary, command);
    const resolvedBinary = fs.realpathSync(binary);

    expect(
      inspectCliIdentity({
        scriptPath: binary,
        invocationPath: command,
        invokedAs: "dure",
        environment: { PATH: commandDirectory },
      }),
    ).toMatchObject({
      packageVersion: "0.1.4",
      buildId: "0.1.4+fixture",
      installation: "immutable",
      resolvedPath: resolvedBinary,
      pathResolvedPath: resolvedBinary,
      pathMatchesCurrent: true,
    });
  });

  it("names the source revision an installed build was made from", () => {
    const revision = "efb019b368ba145fc98d718c022a49a944756da7";
    const identityOf = (app) => {
      const versionRoot = path.join(
        temporaryDirectory("dure-cli-source-revision-"),
        "versions",
        "0.1.4+fixture",
      );
      const binary = path.join(versionRoot, "bin", "dure.mjs");
      fs.mkdirSync(path.dirname(binary), { recursive: true });
      fs.writeFileSync(binary, "#!/usr/bin/env node\n", { mode: 0o755 });
      fs.writeFileSync(
        path.join(versionRoot, "install.json"),
        JSON.stringify({
          schemaVersion: 3,
          command: "dure",
          packageVersion: "0.1.4",
          buildId: "0.1.4+fixture",
          ...(app === undefined ? {} : { bundle: { app } }),
        }),
      );
      return inspectCliIdentity({ scriptPath: binary, environment: { PATH: "" } });
    };

    const bound = identityOf({ schemaVersion: 2, channel: "stable", sourceRevision: revision });
    expect(bound.sourceRevision).toBe(revision);
    expect(versionReport(bound)).toMatchObject({
      packageVersion: "0.1.4",
      buildId: "0.1.4+fixture",
      sourceRevision: revision,
    });
    // A tag is not an exact source, and a build installed without a revision has none.
    for (const app of [
      { schemaVersion: 2, channel: "stable", sourceRevision: "v0.1.4" },
      { schemaVersion: 1, channel: "stable" },
      undefined,
    ]) {
      expect(versionReport(identityOf(app)).sourceRevision).toBeNull();
    }
  });

  it("has no source revision when running from a checkout", () => {
    const identity = inspectCliIdentity({
      scriptPath: path.join(process.cwd(), "cli", "dure.mjs"),
      environment: { PATH: "" },
    });

    expect(identity.installation).toBe("source");
    expect(versionReport(identity).sourceRevision).toBeNull();
  });

  it("recognizes the verified PATH launcher selecting the current payload", () => {
    const root = temporaryDirectory("dure-cli-launcher-diagnostics-");
    const installRoot = path.join(root, "share", "dure-cli");
    const commandDirectory = path.join(root, "bin");
    const executable = path.join(root, "hmux");
    for (const pathname of [installRoot, commandDirectory, executable]) {
      expect(path.relative(root, pathname)).not.toMatch(/^\.\.(?:\/|$)/);
    }
    fs.writeFileSync(executable, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    const initial = writeLauncherVersion({
      buildId: "0.1.4+fixture",
      executable,
      installRoot,
    });
    const selected = selectLauncherVersion({
      commandDirectory,
      installRoot,
      versionRoot: initial.versionRoot,
    });
    const command = selected.command;
    const launcher = fs.realpathSync(selected.launcher);
    const scriptPath = initial.scriptPath;

    expect(fs.realpathSync(command)).toBe(
      path.join(fs.realpathSync(installRoot), "launcher", "dure.mjs"),
    );
    expect(
      inspectCliIdentity({
        scriptPath,
        invocationPath: scriptPath,
        invokedAs: "dure",
        environment: {
          HOME: root,
          PATH: commandDirectory,
          DURE_APP_CHANNEL: "stable",
        },
      }),
    ).toMatchObject({
      pathResolvedPath: launcher,
      pathMatchesCurrent: true,
      channelLauncher: { path: launcher, channel: "stable", packageVersion: "0.1.4" },
    });

    fs.appendFileSync(launcher, "\n// tampered launcher\n");
    expect(
      inspectCliIdentity({
        scriptPath,
        environment: {
          HOME: root,
          PATH: commandDirectory,
          DURE_APP_CHANNEL: "stable",
        },
      }).pathMatchesCurrent,
    ).toBe(false);

    const replacement = writeLauncherVersion({
      buildId: "0.1.4+replacement",
      executable,
      installRoot,
    });
    selectLauncherVersion({
      commandDirectory,
      installRoot,
      versionRoot: replacement.versionRoot,
    });
    expect(
      inspectCliIdentity({
        scriptPath,
        environment: {
          HOME: root,
          PATH: commandDirectory,
          DURE_APP_CHANNEL: "stable",
        },
      }).pathMatchesCurrent,
    ).toBe(false);

    fs.unlinkSync(command);
    fs.writeFileSync(command, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    expect(
      inspectCliIdentity({
        scriptPath,
        environment: { HOME: root, PATH: commandDirectory },
      }).pathMatchesCurrent,
    ).toBe(false);
  });

  it("finds the verified same-channel launcher even when an old payload leads PATH", () => {
    const root = temporaryDirectory("dure-cli-stale-path-");
    const installRoot = path.join(root, "cli");
    const executable = path.join(root, "hmux");
    fs.writeFileSync(executable, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    const old = writeLauncherVersion({ buildId: "0.1.4+old", executable, installRoot });
    const current = writeLauncherVersion({ buildId: "0.1.4+new", executable, installRoot });
    const selected = selectLauncherVersion({ commandDirectory: path.join(root, "bin"), installRoot, versionRoot: current.versionRoot });
    const environment = { HOME: root, DURE_APP_CHANNEL: "stable", PATH: path.dirname(old.scriptPath) };
    const identity = inspectCliIdentity({ scriptPath: old.scriptPath, environment });
    expect(identity.pathMatchesCurrent).toBe(true);
    expect(identity.channelLauncher).toMatchObject({ path: fs.realpathSync(selected.launcher), buildId: "0.1.4+new", channel: "stable" });
    expect(inspectCliIdentity({ scriptPath: old.scriptPath, environment: { ...environment, DURE_APP_CHANNEL: "dev-other" } }).channelLauncher).toBeNull();
    fs.appendFileSync(selected.launcher, "// tampered\n");
    expect(inspectCliIdentity({ scriptPath: old.scriptPath, environment }).channelLauncher).toBeNull();
  });

  it("names the channel's current CLI only to a script that is no longer it", () => {
    const root = temporaryDirectory("dure-cli-current-launcher-");
    const installRoot = path.join(root, "cli");
    const executable = path.join(root, "hmux");
    fs.writeFileSync(executable, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    const old = writeLauncherVersion({ buildId: "0.1.4+old", executable, installRoot });
    const current = writeLauncherVersion({ buildId: "0.1.4+new", executable, installRoot });
    const selected = selectLauncherVersion({ commandDirectory: path.join(root, "bin"), installRoot, versionRoot: current.versionRoot });
    const environment = { HOME: root, DURE_APP_CHANNEL: "stable" };
    expect(currentChannelLauncher(old.scriptPath, environment))
      .toMatchObject({ path: fs.realpathSync(selected.launcher), buildId: "0.1.4+new" });
    expect(currentChannelLauncher(current.scriptPath, environment)).toBeNull();
    expect(currentChannelLauncher(path.resolve("cli/dure.mjs"), environment)).toBeNull();
    expect(currentChannelLauncher(undefined, environment)).toBeNull();
  });

  it("fences the app descriptor and never emits its bearer token", async () => {
    const root = temporaryDirectory("dure-app-diagnostics-");
    const descriptorPath = path.join(root, "server.json");
    fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
    const fetchImpl = vi.fn(async (url) => {
      if (String(url).endsWith("/ping")) {
        return response({
          ok: true,
          channel: "stable",
          generation: "generation-1",
          processId: 42,
        });
      }
      return response({
        ok: true,
        schemaVersion: 1,
        compatibility: currentCompatibility(),
        webviewDiagnostics: { schemaVersion: 1, state: "available", events: [{
          windowLabel: "win-195-1", level: "error", source: "console",
          code: "client_space_window_changed", firstSeenMs: 1, lastSeenMs: 2, count: 3,
          message: "private console content",
        }] },
        paneRecoveryDiagnostics: { schemaVersion: 1, state: "available", events: [{
          stage: "lineage_wake", code: "agent_runtime_transition_conflict", agentId: "agent-1",
          firstSeenMs: 1, lastSeenMs: 2, count: 2, message: "/Users/private/worktree",
        }] },
        dictationDiagnostics: { schemaVersion: 1, state: "available", events: [{
          fault: "xrun", firstSeenMs: 1, lastSeenMs: 2, count: 4,
          transcript: "private spoken sentence",
        }] },
      });
    });

    const app = await inspectAppRuntime({ descriptorPath, fetchImpl });

    expect(app).toMatchObject({
      state: "running",
      channel: "stable",
      packageVersion: "0.1.4",
      buildId: "0.1.4+app",
      compatibility: {
        state: "available",
        mode: "current",
        detail: {
          frontendSourceRevision: "0123456789ab",
          frontendWorktreeOverlay: "present",
        },
      },
    });
    expect(JSON.stringify(app)).not.toContain("secret-control-token");
    expect(JSON.stringify(app)).not.toContain("private console content");
    expect(app.webviewDiagnostics).toMatchObject({ state: "available", events: [{ code: "client_space_window_changed", count: 3 }] });
    expect(app.paneRecoveryDiagnostics).toEqual({ schemaVersion: 1, state: "available", events: [{
      stage: "lineage_wake", code: "agent_runtime_transition_conflict", agentId: "agent-1",
      firstSeenMs: 1, lastSeenMs: 2, count: 2,
    }] });
    expect(app.dictationDiagnostics).toEqual({ schemaVersion: 1, state: "available", events: [{
      fault: "xrun", firstSeenMs: 1, lastSeenMs: 2, count: 4,
    }] });
    expect(JSON.stringify(app)).not.toContain("/Users/private/worktree");
    expect(JSON.stringify(app)).not.toContain("private spoken sentence");
    expect(fetchImpl).toHaveBeenCalledTimes(2);
  });

  it("reports a listener that gave up from its descriptor when the app cannot be reached", async () => {
    const root = temporaryDirectory("dure-listener-failed-diagnostics-");
    const descriptorPath = path.join(root, "server.json");
    const localApi = { state: "failed", restarts: 3, consecutiveFailures: 12, skippedProbes: 2,
      lastFailure: {
        atUnixMs: 1_790_000_000_000, reason: "accept thread stopped; its own probe did not arrive within 10s",
        openDescriptors: 256, threads: 41 } };
    fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor({ localApi })));
    const fetchImpl = vi.fn(async () => { throw new TypeError("fetch failed"); });
    const isAlive = vi.fn(() => true);

    const app = await inspectAppRuntime({ descriptorPath, fetchImpl, isAlive });
    expect(isAlive).toHaveBeenCalledWith(42);
    expect(app).toMatchObject({ state: "listener_failed", processId: 42, localApi,
      compatibility: { state: "unavailable" } });
    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: true }, app, hmux: { compatible: true },
    });
    expect(report.issues).toEqual(["app_listener_failed"]);
    expect(report.recovery.steps.join(" ")).toContain("quit and reopen the app");
    const text = formatDiagnosticReport(report);
    expect(text).toContain("local_api: failed (restarts 3, skipped probes 2)");
    expect(text).toContain("local_api_last_failure: accept thread stopped; its own probe did not arrive within 10s (open descriptors 256, threads 41, at 2026-09-21T");
  });

  it("does not call an app whose listener gave up running once its process is gone", async () => {
    const root = temporaryDirectory("dure-listener-failed-exited-diagnostics-");
    const descriptorPath = path.join(root, "server.json");
    const localApi = { state: "failed", restarts: 0, consecutiveFailures: 12, skippedProbes: 0,
      lastFailure: null };
    fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor({ localApi })));

    const app = await inspectAppRuntime({
      descriptorPath, fetchImpl: async () => { throw new TypeError("fetch failed"); },
      isAlive: () => false,
    });
    expect(app).toMatchObject({ state: "stale_descriptor", localApi });
  });

  it("shows the listener's restarts that a running app reports in /ping", async () => {
    const root = temporaryDirectory("dure-listener-restarts-diagnostics-");
    const descriptorPath = path.join(root, "server.json");
    fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
    const localApi = { state: "serving", restarts: 1, consecutiveFailures: 0, skippedProbes: 0, lastFailure: {
      atUnixMs: 1_790_000_000_000, reason: "Too many open files (os error 24)",
      openDescriptors: null, threads: null } };
    const fetchImpl = async (url) => response(String(url).endsWith("/ping")
      ? { ok: true, channel: "stable", generation: "generation-1", processId: 42, localApi }
      : { ok: true, schemaVersion: 1, compatibility: currentCompatibility() });

    const app = await inspectAppRuntime({ descriptorPath, fetchImpl });
    expect(app).toMatchObject({ state: "running", localApi });
    const text = formatDiagnosticReport(createDiagnosticReport({
      cli: { pathMatchesCurrent: true }, app, hmux: { compatible: true },
    }));
    expect(text).toContain("local_api: serving (restarts 1, skipped probes 0)");
    expect(text).toContain("(open descriptors unknown, threads unknown, at ");
  });

  it("refuses a stale generation before requesting compatibility", async () => {
    const root = temporaryDirectory("dure-stale-diagnostics-");
    const descriptorPath = path.join(root, "server.json");
    fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
    const fetchImpl = vi.fn(async () =>
      response({
        ok: true,
        channel: "stable",
        generation: "replacement-generation",
        processId: 42,
      }),
    );

    await expect(
      inspectAppRuntime({ descriptorPath, fetchImpl }),
    ).resolves.toMatchObject({
      state: "stale_descriptor",
      compatibility: { state: "unavailable" },
    });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });

  it.each([undefined, null, { schemaVersion: 2 }, { schemaVersion: 1, state: "available", events: [{ message: "private" }] }])(
    "keeps compatibility available when optional WebView diagnostics are missing or invalid: %j", async (webviewDiagnostics) => {
      const root = temporaryDirectory("dure-webview-compat-");
      const descriptorPath = path.join(root, "server.json");
      fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
      const fetchImpl = async (url) => response(String(url).endsWith("/ping")
        ? { ok: true, channel: "stable", generation: "generation-1", processId: 42 }
        : { ok: true, schemaVersion: 1, compatibility: currentCompatibility(), webviewDiagnostics });
      const app = await inspectAppRuntime({ descriptorPath, fetchImpl });
      expect(app.compatibility.mode).toBe("current");
      expect(app.webviewDiagnostics).toEqual({ schemaVersion: 1, state: "unavailable", events: [] });
    },
  );

  it.each([undefined, null, { schemaVersion: 2 }, { schemaVersion: 1, state: "available", events: [{ message: "private" }] }])(
    "keeps compatibility available when optional pane recovery diagnostics are missing or invalid: %j", async (paneRecoveryDiagnostics) => {
      const root = temporaryDirectory("dure-pane-recovery-compat-");
      const descriptorPath = path.join(root, "server.json");
      fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
      const fetchImpl = async (url) => response(String(url).endsWith("/ping")
        ? { ok: true, channel: "stable", generation: "generation-1", processId: 42 }
        : { ok: true, schemaVersion: 1, compatibility: currentCompatibility(), paneRecoveryDiagnostics });
      const app = await inspectAppRuntime({ descriptorPath, fetchImpl });
      expect(app.compatibility.mode).toBe("current");
      expect(app.paneRecoveryDiagnostics).toEqual({ schemaVersion: 1, state: "unavailable", events: [] });
    },
  );

  it("prints the latest failed pane recoveries with their stage, code and recurrence", () => {
    const events = Array.from({ length: 10 }, (_, index) => ({
      stage: index % 2 ? "lineage_wake" : "exact_resume", code: `failure_${index}`,
      agentId: `agent-${index}`, firstSeenMs: 1_000, lastSeenMs: 2_000, count: index + 1,
    }));
    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: {
        state: "running",
        compatibility: { state: "available", mode: "current" },
        paneRecoveryDiagnostics: { schemaVersion: 1, state: "available", events },
      },
      hmux: { compatible: true },
    });
    const text = formatDiagnosticReport(report);
    expect(text).toContain("pane_recovery:\n  state: available\n  retained_events: 10");
    expect(text).toContain("  - agent-9: lineage_wake failure_9 (count 10, last 1970-01-01T00:00:02.000Z)");
    expect(text).not.toContain("failure_1 ");
    expect(formatDiagnosticReport(createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: { state: "not_running", compatibility: { state: "unavailable", mode: null } },
      hmux: { compatible: true },
    }))).toContain("pane_recovery:\n  state: unavailable\n  retained_events: 0");
  });

  it.each([undefined, null, { schemaVersion: 2 }, { schemaVersion: 1, state: "available", events: [{ fault: "spoken words", firstSeenMs: 1, lastSeenMs: 2, count: 1 }] }])(
    "keeps compatibility available when optional dictation diagnostics are missing or invalid: %j", async (dictationDiagnostics) => {
      const root = temporaryDirectory("dure-dictation-compat-");
      const descriptorPath = path.join(root, "server.json");
      fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
      const fetchImpl = async (url) => response(String(url).endsWith("/ping")
        ? { ok: true, channel: "stable", generation: "generation-1", processId: 42 }
        : { ok: true, schemaVersion: 1, compatibility: currentCompatibility(), dictationDiagnostics });
      const app = await inspectAppRuntime({ descriptorPath, fetchImpl });
      expect(app.compatibility.mode).toBe("current");
      expect(app.dictationDiagnostics).toEqual({ schemaVersion: 1, state: "unavailable", events: [] });
    },
  );

  it("prints the latest dictation fault kinds with their recurrence", () => {
    const events = [
      { fault: "xrun", firstSeenMs: 1_000, lastSeenMs: 2_000, count: 3 },
      { fault: "sound_timeout", firstSeenMs: 3_000, lastSeenMs: 4_000, count: 1 },
    ];
    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: {
        state: "running",
        compatibility: { state: "available", mode: "current" },
        dictationDiagnostics: { schemaVersion: 1, state: "available", events },
      },
      hmux: { compatible: true },
    });
    const text = formatDiagnosticReport(report);
    expect(text).toContain("dictation:\n  state: available\n  retained_events: 2");
    expect(text).toContain("  - xrun (count 3, last 1970-01-01T00:00:02.000Z)");
    expect(text).toContain("  - sound_timeout (count 1, last 1970-01-01T00:00:04.000Z)");
    expect(formatDiagnosticReport(createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: { state: "not_running", compatibility: { state: "unavailable", mode: null } },
      hmux: { compatible: true },
    }))).toContain("dictation:\n  state: unavailable\n  retained_events: 0");
  });

  it("degrades safely when an old app has no diagnostics endpoint", async () => {
    const root = temporaryDirectory("dure-old-app-diagnostics-");
    const descriptorPath = path.join(root, "server.json");
    fs.writeFileSync(descriptorPath, JSON.stringify(serverDescriptor()));
    const fetchImpl = vi.fn(async (url) =>
      String(url).endsWith("/ping")
        ? response({
            ok: true,
            channel: "stable",
            generation: "generation-1",
            processId: 42,
          })
        : response({ ok: false }, 404),
    );

    await expect(
      inspectAppRuntime({ descriptorPath, fetchImpl }),
    ).resolves.toMatchObject({
      state: "running",
      compatibility: { state: "unsupported", mode: null },
    });
  });

  it("classifies any skew or unavailable dependency as degraded", () => {
    expect(
      createDiagnosticReport({
        now: 123,
        cli: { pathMatchesCurrent: true },
        app: {
          state: "running",
          compatibility: { state: "available", mode: "version-skew" },
        },
        hmux: { compatible: true },
      }),
    ).toMatchObject({ schemaVersion: 1, generatedAtMs: 123, status: "degraded" });
    expect(
      createDiagnosticReport({
        cli: { pathMatchesCurrent: true },
        app: {
          state: "running",
          compatibility: { state: "available", mode: "version-skew" },
        },
        hmux: { compatible: true },
      }).issues,
    ).toEqual(["app_version_skew"]);
  });

  it.each(["stale_descriptor", "not_running", "invalid_descriptor"])("explains %s without inferring session exit", (state) => {
    const report = createDiagnosticReport({
      selectedChannel: "dev-fixture",
      cli: { pathMatchesCurrent: true },
      app: { state, compatibility: { state: "unavailable", mode: null } },
      hmux: { compatible: true },
    });
    expect(report.selectedChannel).toBe("dev-fixture");
    expect(report.recovery).toMatchObject({
      backendHealth: "not_inspected", sessionState: "not_inspected",
      checks: ["dure backend health --json", "dure runs ls --json"],
    });
    expect(report.recovery.steps.join(" ")).toContain("Reopen the selected app channel");
    expect(report.recovery.steps.join(" ")).toContain("Do not resend");
    expect(formatDiagnosticReport(report)).toContain("channel: dev-fixture");
    expect(formatDiagnosticReport(report)).toContain("not proof that sessions exited");
  });

  it("does not advise reopening a healthy app or mistake an installed Hmux for session health", () => {
    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: { state: "running", compatibility: { state: "available", mode: "current" } },
      hmux: { compatible: true },
    });
    expect(report.recovery.backendHealth).toBe("not_inspected");
    expect(report.recovery.sessionState).toBe("not_inspected");
    expect(report.recovery.steps.join(" ")).not.toContain("Reopen");
  });

  it("parses bounded requirements and evaluates only the selected domains", () => {
    expect(parseDiagnosticRequirements()).toEqual(["app", "hmux", "path"]);
    expect(parseDiagnosticRequirements("path, app,path")).toEqual([
      "path",
      "app",
    ]);
    expect(() => parseDiagnosticRequirements("app,unknown")).toThrow();
    expect(() => parseDiagnosticRequirements("")).toThrow();

    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: false },
      app: {
        state: "running",
        compatibility: { state: "available", mode: "current" },
      },
      hmux: { compatible: true },
    });
    expect(evaluateDiagnosticCheck(report, ["app", "hmux"])).toEqual({
      required: ["app", "hmux"],
      failed: [],
      passed: true,
    });
    expect(evaluateDiagnosticCheck(report, ["path", "app"])).toEqual({
      required: ["path", "app"],
      failed: ["path"],
      passed: false,
    });
    expect(
      formatDiagnosticReport({
        ...report,
        check: evaluateDiagnosticCheck(report, ["path", "app"]),
      }),
    ).toContain("required: path,app\n  passed: no\n  failed: path");
  });

  it("reports a stale session CLI separately from a compatible running app", () => {
    const report = createDiagnosticReport({
      cli: { packageVersion: "0.2.39", pathMatchesCurrent: true },
      app: { state: "running", packageVersion: "0.2.43", compatibility: { state: "available", mode: "current" } },
      hmux: { compatible: true }, selectedChannel: "stable",
    });
    expect(report.status).toBe("degraded");
    expect(report.issues).toContain("cli_older_than_app");
    expect(report.cli.freshness).toEqual({ state: "older", comparedTo: "0.2.43" });
    expect(report.app.compatibility.mode).toBe("current");
    expect(report.recovery.steps.join(" ")).toContain("channel launcher");
    expect(report.recovery.steps.join(" ")).toContain("without restarting");
    expect(formatDiagnosticReport(report)).toContain("freshness: older");
    expect(evaluateDiagnosticCheck(report, ["cli"])).toEqual({ required: ["cli"], failed: ["cli"], passed: false });
    expect(evaluateDiagnosticCheck(report, ["app"])).toMatchObject({ passed: true });
  });

  it.each([
    ["0.2.9", "0.2.10", "older"],
    ["0.2.43+cli", "0.2.43+app", "current"],
    ["0.2.44", "0.2.43", "newer"],
    ["0.2.43-beta.2", "0.2.43-beta.10", "older"],
    ["0.2.43-beta.10", "0.2.43", "older"],
    ["0.2.43", "0.2.43-beta.10", "newer"],
    ["unknown", "0.2.43", "unknown"],
  ])("compares CLI %s with app %s as %s", (cliVersion, appVersion, state) => {
    const report = createDiagnosticReport({
      cli: { packageVersion: cliVersion, pathMatchesCurrent: true },
      app: { state: "running", packageVersion: appVersion, compatibility: { state: "available", mode: "current" } },
      hmux: { compatible: true },
    });
    expect(report.cli.freshness.state).toBe(state);
    expect(report.issues.includes("cli_older_than_app")).toBe(state === "older");
  });

  it("does not use a stale app descriptor to infer CLI freshness", () => {
    const report = createDiagnosticReport({
      cli: { packageVersion: "0.2.39", pathMatchesCurrent: true },
      app: { state: "stale_descriptor", packageVersion: "0.2.43", compatibility: { state: "unavailable", mode: null } },
      hmux: { compatible: true },
    });
    expect(report.cli.freshness.state).toBe("unknown");
    expect(report.issues).not.toContain("cli_older_than_app");
  });

  it.each(["source", "installed", "legacy", "mismatched", "missing"])(
    "reserves PATH and launcher checks for diagnostics (%s)",
    (layout) => {
      const { home, environment, entry, binary, buildId, sourceRevision } = identityFixture(layout);
      const run = (args, status) => runIdentityCommand(home, entry, args, environment, status);
      const { packageVersion } = dureCliVersionExpectation(process.cwd());
      const installation = layout === "source" ? "source" : "immutable";
      expect(run(["--version"])).toBe(`dure ${packageVersion} (${buildId ?? "source"})\n`);
      expect(run(["version", "--json"])).toBe(`${JSON.stringify({
        schemaVersion: 1, command: "dure", packageVersion, buildId, sourceRevision, installation, binary,
      })}\n`);

      const matches = layout === "installed" || layout === "legacy";
      const report = JSON.parse(run(["diagnostics", "--check", "--require", "path", "--json"], matches ? 0 : 1));
      expect(report.cli.pathMatchesCurrent).toBe(matches);
      expect(report.check.failed).toEqual(matches ? [] : ["path"]);
      if (!matches) {
        expect(report.issues).toContain("cli_path_mismatch");
        expect(report.cli.channelLauncher).toBeNull();
        expect(report.cli.pathCommand).toBe(layout === "mismatched" ? path.join(home, "bin", "dure") : null);
      } else {
        expect(report.cli.channelLauncher.buildId).toBe(buildId);
      }

      if (layout !== "source" && layout !== "installed") return;
      const markdown = fs.readFileSync("cli/skills/dure/GUIDE.md", "utf8");
      expect(run(["skills", "get", "dure"])).toBe(markdown);
      expect(run(["skills", "get", "dure", "--json"])).toBe(`${JSON.stringify({
        schemaVersion: 1, name: "dure", cli: { packageVersion, buildId }, markdown,
      })}\n`);
      expect(run(["skills", "list"])).toContain("Bundled skills:");
      expect(run(["--help"])).toContain("dure client pane");
      expect(JSON.parse(run(["providers", "capabilities", "--json"])).source)
        .toMatchObject({ packageVersion, buildId, installation });
    },
  );

  it("supports version and offline JSON diagnostics without a registry", () => {
    const cliVersion = dureCliVersionExpectation(process.cwd());
    const home = temporaryDirectory("dure-cli-offline-");
    const hmux = path.join(home, "hmux");
    fs.writeFileSync(
      hmux,
      `#!/bin/sh
if [ "$1" = "capabilities" ]; then
  printf '%s\\n' '{"schemaVersion":2,"capabilities":["bounded_screen_read_v1"],"buildInfo":{"source":"hmux_cli"}}'
elif [ "$1" = "--version" ]; then
  printf '%s\\n' 'hmux 0.1.4'
fi
`,
      { mode: 0o755 },
    );
    const environment = scriptTestEnvironment({
      HOME: home,
      DURE_HMUX_BIN: hmux,
    });

    const version = spawnSync(process.execPath, ["cli/dure.mjs", "--version"], {
      cwd: process.cwd(),
      env: environment,
      encoding: "utf8",
    });
    const diagnostics = spawnSync(
      process.execPath,
      ["cli/dure.mjs", "diagnostics", "--json"],
      {
        cwd: process.cwd(),
        env: { ...environment, DURE_INVOKED_AS: "hebbian-ade", DURE_APP_CHANNEL: "dev-fixture" },
        encoding: "utf8",
      },
    );

    expect(version.status).toBe(0);
    expect(version.stdout).toMatch(cliVersion.sourceOutput);
    expect(diagnostics.status).toBe(0);
    const diagnosticsReceipt = JSON.parse(diagnostics.stdout);
    expect(diagnosticsReceipt).toMatchObject({
      schemaVersion: 1,
      status: "degraded",
      issues: expect.arrayContaining(["cli_path_mismatch", "app_not_running"]),
      cli: {
        command: "dure",
        invokedAs: "hebbian-ade",
        deprecatedInvocation: true,
        packageVersion: cliVersion.packageVersion,
      },
      app: { state: "not_running" },
      hmux: { version: "0.1.4", compatible: true },
      hub: {
        state: "not_running",
        recordsDirectory: path.join(home, ".dure", "backend", "hub-runs"),
        current: null,
        lastExit: null,
      },
      selectedChannel: "dev-fixture",
      recovery: { backendHealth: "not_inspected", sessionState: "not_inspected" },
    });
    expect(diagnosticsReceipt).not.toHaveProperty("check");
    expect(diagnostics.stderr).toBe(
      "[deprecated] hebbian-ade is deprecated; use dure instead.\n",
    );
  });

  it.skipIf(process.platform !== "darwin")("reports which Dure copy started this session", () => {
    const home = temporaryDirectory("dure-cli-identity-");
    const backup = path.join(
      home, "Library", "Application Support", "Dure", "App Backups", "Dure-0.2.39-test.app",
    );
    fs.mkdirSync(path.join(backup, "Contents"), { recursive: true });
    fs.writeFileSync(
      path.join(backup, "Contents", "Info.plist"),
      "<plist><dict><key>CFBundleIdentifier</key><string>io.hebbian.ade</string>" +
        "<key>CFBundleShortVersionString</key><string>0.2.39</string></dict></plist>\n",
    );
    // This CLI runs under a Hmux host reparented to launchd; macOS holds the
    // backup app (pid 7000) that started the host responsible for it.
    const preload = path.join(home, "process-table.cjs");
    fs.writeFileSync(preload, `
const cp = require("node:child_process");
const original = cp.spawnSync;
const backup = ${JSON.stringify(backup)};
cp.spawnSync = (command, args, options) => {
  if (command === "/bin/ps") return { status: 0, stderr: "", stdout: process.pid +
    " 4242 node dure.mjs\\n4242 1 /fixture/hmux/bin/hmux-runtime internal-hmux-host\\n7000 1 " + backup + "/Contents/MacOS/dure\\n" };
  if (command === "/usr/bin/osascript") return { status: 0, stderr: "", stdout: "7000\\n" };
  return original(command, args, options);
};
require("node:module").syncBuiltinESMExports();
`);
    // The backup's startup left the shared Claude hook pointing into it.
    fs.mkdirSync(path.join(home, ".dure"), { recursive: true });
    fs.writeFileSync(
      path.join(home, ".dure", "managed-claude-hook-v2.sh"),
      `#!/bin/sh\nexec '${backup}/Contents/Resources/resources/dure-cli/versions/0.2.39+x/bin/dure-control-plane' managed-claude-hook\n`,
    );
    const hmux = path.join(home, "hmux");
    fs.writeFileSync(
      hmux,
      `#!/bin/sh
if [ "$1" = "capabilities" ]; then
  printf '%s\\n' '{"schemaVersion":1,"capabilities":["bounded_screen_read_v1"]}'
elif [ "$1" = "--version" ]; then
  printf '%s\\n' 'hmux 0.1.4'
fi
`,
      { mode: 0o755 },
    );
    const environment = scriptTestEnvironment({ HOME: home, DURE_HMUX_BIN: hmux });
    const diagnostics = (...args) => spawnSync(
      process.execPath,
      ["--require", preload, "cli/dure.mjs", "diagnostics", ...args],
      { cwd: process.cwd(), env: environment, encoding: "utf8" },
    );

    const json = diagnostics("--json");
    expect(json.status, json.stderr).toBe(0);
    const report = JSON.parse(json.stdout);
    expect(report.issues).toEqual(expect.arrayContaining([
      "session_runtime_not_current",
      "runtime_processes_not_current",
      "integration_files_not_current",
      "retained_app_backup_launchable",
    ]));
    expect(report.runtimeIdentity.integrationFiles).toEqual([expect.objectContaining({
      name: "managed-claude-hook-v2.sh",
      bundlePath: backup,
      location: "retained_backup",
      exists: true,
    })]);
    expect(report.runtimeIdentity).toMatchObject({
      state: "available",
      app: null,
      session: {
        processId: 7000,
        role: "app",
        attribution: "responsible_process",
        bundlePath: backup,
        version: "0.2.39",
        location: "retained_backup",
      },
      retainedBackups: { entries: [{ name: "Dure-0.2.39-test.app", state: "in_use", processIds: [7000] }] },
    });
    expect(report.recovery.steps.join("\n")).toContain(
      "granting them to the installed app or restarting the app does not change it",
    );
    const text = diagnostics();
    expect(text.status, text.stderr).toBe(0);
    expect(text.stdout).toContain(
      `  session_bundle: ${backup} (0.2.39) [retained_backup] via app pid 7000 (responsible_process)`,
    );
  });

  it.skipIf(process.platform !== "darwin")("reports macOS session starter launches without mistaking the starter for another app copy", () => {
    const home = temporaryDirectory("dure-cli-starter-");
    const starter = path.join(
      home,
      ".local",
      "share",
      "hebbian-ide-cli",
      "session-starter",
      "f".repeat(64),
      "Dure.app",
    );
    fs.mkdirSync(path.join(starter, "Contents"), { recursive: true });
    fs.writeFileSync(
      path.join(starter, "Contents", "Info.plist"),
      "<plist><dict><key>CFBundleIdentifier</key><string>io.hebbian.ade</string>" +
        "<key>CFBundleShortVersionString</key><string>0.0.1</string>" +
        "<key>CFBundleVersion</key><string>0</string>" +
        "<key>CFBundleExecutable</key><string>Dure</string>" +
        "<key>LSUIElement</key><true/></dict></plist>\n",
    );
    const dureHome = path.join(home, ".dure");
    fs.mkdirSync(path.join(dureHome, "backend"), { recursive: true, mode: 0o700 });
    fs.writeFileSync(
      path.join(dureHome, "backend", "control-plane.json"),
      JSON.stringify({
        schemaVersion: 4,
        backendId: "local",
        generation: "local-v1-0123456789abcdef0123456789abcdef",
        processId: 8051,
      }),
      { mode: 0o600 },
    );
    const preload = path.join(home, "starter-process-table.cjs");
    fs.writeFileSync(preload, `
const cp = require("node:child_process");
const original = cp.spawnSync;
const originalKill = process.kill.bind(process);
const starter = ${JSON.stringify(starter)};
process.kill = (pid, signal) => {
  if (signal === 0 && [8049, 8050, 8051, 8100, 8101, 8200].includes(pid)) return true;
  return originalKill(pid, signal);
};
cp.spawnSync = (command, args, options) => {
  if (command === "/bin/ps") return { status: 0, stderr: "", stdout:
    process.pid + " 8101 node dure.mjs\\n" +
    "8049 1 /fixture/cli/bin/dure-control-plane serve --home /fixture/.dure\\n" +
    "8050 1 " + starter + "/Contents/MacOS/Dure io.hebbian.ade.session-starter.abcd\\n" +
    "8051 8050 /fixture/cli/bin/dure-control-plane serve --home /fixture/.dure\\n" +
    "8100 1 " + starter + "/Contents/MacOS/Dure io.hebbian.ade.session-starter.0123\\n" +
    "8101 8100 /fixture/hmux/bin/hmux-runtime internal-hmux-host\\n" +
    "8200 1 /fixture/hmux/bin/hmux-runtime internal-hmux-host\\n"
  };
  if (command === "/usr/bin/osascript") return { status: 0, stderr: "", stdout: "8100\\n" };
  return original(command, args, options);
};
require("node:module").syncBuiltinESMExports();
`);
    const hmux = path.join(home, "hmux");
    fs.writeFileSync(
      hmux,
      `#!/bin/sh
if [ "$1" = "capabilities" ]; then
  printf '%s\\n' '{"schemaVersion":1,"capabilities":["bounded_screen_read_v1"]}'
elif [ "$1" = "--version" ]; then
  printf '%s\\n' 'hmux 0.1.4'
fi
`,
      { mode: 0o755 },
    );
    const environment = scriptTestEnvironment({ HOME: home, DURE_HOME: dureHome, DURE_HMUX_BIN: hmux });
    const diagnostics = (...args) => spawnSync(
      process.execPath,
      ["--require", preload, "cli/dure.mjs", "diagnostics", ...args],
      { cwd: process.cwd(), env: environment, encoding: "utf8" },
    );

    const json = diagnostics("--json");
    expect(json.status, json.stderr).toBe(0);
    const report = JSON.parse(json.stdout);
    expect(report.issues).not.toContain("session_runtime_not_current");
    expect(report.issues).not.toContain("runtime_processes_not_current");
    expect(report.runtimeIdentity).toMatchObject({
      state: "available",
      otherBundles: [],
      backend: {
        processId: 8051,
        launchMode: "launchd_starter",
        starterProcessId: 8050,
        starterBundlePath: starter,
      },
      session: {
        processId: 8100,
        role: "session_starter",
        attribution: "responsible_process",
        launchMode: "launchd_starter",
        bundlePath: starter,
        version: "0.0.1",
        location: "session_starter",
      },
      sessions: [
        {
          processId: 8101,
          launchMode: "launchd_starter",
          starterProcessId: 8100,
          starterBundlePath: starter,
        },
        {
          processId: 8200,
          launchMode: "direct",
          starterProcessId: null,
          starterBundlePath: null,
        },
      ],
    });
    const text = diagnostics();
    expect(text.status, text.stderr).toBe(0);
    expect(text.stdout).toContain(
      `  session_bundle: ${starter} (0.0.1) [session_starter] via session_starter pid 8100 (responsible_process)`,
    );
    expect(text.stdout).toContain("  backend_launch: launchd_starter (pid 8051, starter pid 8050)");
    expect(text.stdout).toContain("  session_launch: launchd_starter");
    expect(text.stdout).toContain("    - host pid 8101: launchd_starter (starter pid 8100)");
    expect(text.stdout).toContain("    - host pid 8200: direct");

    // When this DURE_HOME has no running backend, another DURE_HOME's backend
    // in the process table is not misattributed here.
    fs.rmSync(path.join(dureHome, "backend", "control-plane.json"));
    const stoppedJson = diagnostics("--json");
    expect(stoppedJson.status, stoppedJson.stderr).toBe(0);
    expect(JSON.parse(stoppedJson.stdout).runtimeIdentity.backend).toBeNull();
  });

  it("uses explicit requirements for a machine-readable strict exit status", () => {
    const home = temporaryDirectory("dure-cli-check-");
    const hmux = path.join(home, "hmux");
    fs.writeFileSync(
      hmux,
      `#!/bin/sh
if [ "$1" = "capabilities" ]; then
  printf '%s\\n' '{"schemaVersion":1,"capabilities":["bounded_screen_read_v1"]}'
elif [ "$1" = "--version" ]; then
  printf '%s\\n' 'hmux 0.1.4'
fi
`,
      { mode: 0o755 },
    );
    const environment = scriptTestEnvironment({
      HOME: home,
      DURE_HMUX_BIN: hmux,
    });

    const passed = spawnSync(
      process.execPath,
      [
        "cli/dure.mjs",
        "diagnostics",
        "--check",
        "--require",
        "hmux",
        "--json",
      ],
      { cwd: process.cwd(), env: environment, encoding: "utf8" },
    );
    const failed = spawnSync(
      process.execPath,
      [
        "cli/dure.mjs",
        "diagnostics",
        "--check",
        "--require",
        "app,hmux,path",
        "--json",
      ],
      { cwd: process.cwd(), env: environment, encoding: "utf8" },
    );

    expect(passed.status).toBe(0);
    expect(JSON.parse(passed.stdout).check).toEqual({
      required: ["hmux"],
      failed: [],
      passed: true,
    });
    expect(failed.status).toBe(1);
    expect(JSON.parse(failed.stdout).check).toEqual({
      required: ["app", "hmux", "path"],
      failed: ["app", "path"],
      passed: false,
    });
  });

  it("rejects invalid check options before probing Hmux", () => {
    const home = temporaryDirectory("dure-cli-invalid-check-");
    const marker = path.join(home, "probe-ran");
    const hmux = path.join(home, "hmux");
    fs.writeFileSync(
      hmux,
      "#!/bin/sh\nprintf touched > \"$DURE_HMUX_PROBE_MARKER\"\n",
      { mode: 0o755 },
    );
    const environment = scriptTestEnvironment({
      HOME: home,
      DURE_HMUX_BIN: hmux,
      DURE_HMUX_PROBE_MARKER: marker,
    });

    for (const args of [["diagnostics", "--help"], ["diagnostics", "-h"], ["help", "diagnostics"]]) {
      const help = spawnSync(process.execPath, ["cli/dure.mjs", ...args], {
        cwd: process.cwd(), env: environment, encoding: "utf8",
      });
      expect(help.status, help.stderr).toBe(0);
      expect(help.stdout).toContain("app,hmux,path,cli");
      expect(fs.existsSync(marker)).toBe(false);
    }

    const withoutCheck = spawnSync(
      process.execPath,
      ["cli/dure.mjs", "diagnostics", "--require", "app"],
      { cwd: process.cwd(), env: environment, encoding: "utf8" },
    );
    const unknown = spawnSync(
      process.execPath,
      ["cli/dure.mjs", "diagnostics", "--check", "--require", "unknown"],
      { cwd: process.cwd(), env: environment, encoding: "utf8" },
    );

    expect(withoutCheck.status).toBe(1);
    expect(unknown.status).toBe(1);
    expect(fs.existsSync(marker)).toBe(false);
  });
});
