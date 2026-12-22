import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  createDiagnosticReport,
  currentChannelLauncher,
  evaluateDiagnosticCheck,
  formatDiagnosticReport,
  inspectAppRuntime,
  inspectCliIdentity,
  inspectLocalRefusals,
  parseDiagnosticRequirements,
  supportsHmuxCapability,
  versionReport,
} from "../cli/lib/runtime-diagnostics.mjs";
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
    expect(JSON.stringify(app)).not.toContain("/Users/private/worktree");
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

  it("counts local blocked starts, linked transition retries, and automatic sleep without leaking private data", async () => {
    const dir = temporaryDirectory("dure-cli-refusals-");
    const storePath = path.join(dir, "application-state.sqlite3");
    const now = Date.UTC(2026, 11, 22, 12, 0, 0);
    const db = new DatabaseSync(storePath);
    try {
      db.exec(`
        CREATE TABLE agent_spawn_receipts (
          operation_id TEXT PRIMARY KEY,
          idempotency_key TEXT NOT NULL UNIQUE,
          plan_token TEXT NOT NULL,
          state TEXT NOT NULL,
          last_sequence INTEGER NOT NULL,
          receipt_json TEXT NOT NULL,
          created_at_ms INTEGER NOT NULL,
          updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE agent_spawn_events (
          event_id TEXT PRIMARY KEY,
          operation_id TEXT NOT NULL,
          sequence INTEGER NOT NULL,
          plan_token TEXT NOT NULL,
          body_json TEXT NOT NULL,
          recorded_at_ms INTEGER NOT NULL
        );
        CREATE TABLE agent_runtime_transitions (
          operation_id TEXT PRIMARY KEY,
          idempotency_key TEXT NOT NULL UNIQUE,
          agent_id TEXT NOT NULL,
          state TEXT NOT NULL,
          journal_revision INTEGER NOT NULL,
          record_json TEXT NOT NULL,
          created_at_ms INTEGER NOT NULL,
          updated_at_ms INTEGER NOT NULL
        );
      `);

      // 1. Preview-only receipt (only `planned` event) -> adds zero.
      db.prepare(
        `INSERT INTO agent_spawn_receipts VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      ).run("op-preview", "k-preview", "tok-1", "applying", 1, "{}", now - 10_000, now - 10_000);
      db.prepare(
        `INSERT INTO agent_spawn_events VALUES (?, ?, ?, ?, ?, ?)`,
      ).run("ev-preview-1", "op-preview", 1, "tok-1", JSON.stringify({ kind: "planned", plan: {} }), now - 10_000);

      // 2. Blocked start followed by linked successful retry -> 1 eligible, 1 blockedAction, 1 rawRefusal, nextTry.succeeded = 1.
      db.prepare(
        `INSERT INTO agent_spawn_receipts VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      ).run("op-start-1", "k-start-1", "tok-2", "succeeded", 4, "{}", now - 9_000, now - 5_000);
      db.prepare(
        `INSERT INTO agent_spawn_events VALUES (?, ?, ?, ?, ?, ?)`,
      ).run("ev-s1-1", "op-start-1", 1, "tok-2", JSON.stringify({ kind: "planned", plan: {} }), now - 9_000);
      db.prepare(
        `INSERT INTO agent_spawn_events VALUES (?, ?, ?, ?, ?, ?)`,
      ).run(
        "ev-s1-2",
        "op-start-1",
        2,
        "tok-2",
        JSON.stringify({
          kind: "stage_failed",
          stage: "worktree",
          attempt: 1,
          error_code: "workspace_busy",
          error_detail: "/Users/secret-person/private-repo message text",
        }),
        now - 8_000,
      );
      db.prepare(
        `INSERT INTO agent_spawn_events VALUES (?, ?, ?, ?, ?, ?)`,
      ).run("ev-s1-3", "op-start-1", 3, "tok-2", JSON.stringify({ kind: "retry_authorized", stage: "worktree", failed_attempt: 1 }), now - 7_000);
      db.prepare(
        `INSERT INTO agent_spawn_events VALUES (?, ?, ?, ?, ?, ?)`,
      ).run("ev-s1-4", "op-start-1", 4, "tok-2", JSON.stringify({ kind: "succeeded" }), now - 5_000);

      // 3. Three explicitly linked move refusals ending in a commit -> 1 blockedAction, 3 rawRefusals, nextTry.refused = 1.
      const moveIntent = {
        source: {
          providerId: "claude",
          interactionProfile: "native_cli",
          executionProfile: { kind: "credential_reference", reference_id: "acct-secret-a" },
        },
        targetInteractionProfile: "native_cli",
        targetExecutionProfile: { kind: "credential_reference", reference_id: "acct-secret-b" },
      };
      const insertTransition = db.prepare(
        `INSERT INTO agent_runtime_transitions VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      );
      insertTransition.run(
        "op-move-1",
        "k-move-1",
        "agent-secret-id",
        "source_retained",
        1,
        JSON.stringify({ intent: moveIntent, supersededByOperationId: "op-move-2" }),
        now - 6_000,
        now - 6_000,
      );
      insertTransition.run(
        "op-move-2",
        "k-move-2",
        "agent-secret-id",
        "superseded",
        2,
        JSON.stringify({
          intent: moveIntent,
          predecessorOperationId: "op-move-1",
          supersededByOperationId: "op-move-3",
          targetFailure: { kind: "credential_stale", providerCode: "expired" },
        }),
        now - 5_000,
        now - 5_000,
      );
      insertTransition.run(
        "op-move-3",
        "k-move-3",
        "agent-secret-id",
        "superseded",
        3,
        JSON.stringify({
          intent: moveIntent,
          predecessorOperationId: "op-move-2",
          supersededByOperationId: "op-move-4",
          targetFailure: { kind: "credential_stale", providerCode: "expired" },
        }),
        now - 4_000,
        now - 4_000,
      );
      insertTransition.run(
        "op-move-4",
        "k-move-4",
        "agent-secret-id",
        "committed",
        4,
        JSON.stringify({ intent: moveIntent, predecessorOperationId: "op-move-3" }),
        now - 3_000,
        now - 3_000,
      );

      // 4. Separate deliberate committed switch -> adds another eligible move, 0 refusals.
      insertTransition.run(
        "op-move-clean",
        "k-move-clean",
        "agent-secret-id",
        "committed",
        1,
        JSON.stringify({ intent: moveIntent }),
        now - 2_000,
        now - 2_000,
      );

      // 5. Automatic sleep refusal -> counted separately, excluded from eligible.
      insertTransition.run(
        "op-sleep-1",
        "k-sleep-1",
        "agent-secret-id",
        "source_retained",
        1,
        JSON.stringify({
          intent: {
            ...moveIntent,
            targetExecutionProfile: moveIntent.source.executionProfile,
            sourceStopPolicy: {
              preserve_observed: { runtimeRevision: 4, observedThroughOutputSeq: 9 },
            },
          },
        }),
        now - 1_000,
        now - 1_000,
      );

      // 6. Older than 30-day window -> excluded.
      insertTransition.run(
        "op-old",
        "k-old",
        "agent-secret-id",
        "source_retained",
        1,
        JSON.stringify({ intent: moveIntent }),
        now - 35 * 86_400_000,
        now - 35 * 86_400_000,
      );
    } finally {
      db.close();
    }

    const summary = await inspectLocalRefusals({ storePath, now });
    expect(summary.coverage).toBe("partial");
    expect(summary.blockedActions).toBe(2);
    expect(summary.rawRefusals).toBe(4);
    expect(summary.nextTry).toEqual({
      succeeded: 1,
      refused: 1,
      unknown: 0,
      notObserved: 0,
    });
    expect(
      summary.nextTry.succeeded +
        summary.nextTry.refused +
        summary.nextTry.unknown +
        summary.nextTry.notObserved,
    ).toBe(summary.blockedActions);
    expect(summary.automaticSleep).toEqual({
      blockedActions: 1,
      rawRefusals: 1,
      nextTry: { succeeded: 0, refused: 0, unknown: 0, notObserved: 1 },
    });
    expect(summary.reliability).toEqual({
      eligible: 3,
      confirmedMistakes: 0,
      needsReview: 2,
      rate: null,
    });
    expect(summary.rows).toEqual([
      {
        operation: "move",
        firstReason: "unknown",
        release: "unknown",
        blockedActions: 1,
        rawRefusals: 3,
        nextTry: { succeeded: 0, refused: 1, unknown: 0, notObserved: 0 },
      },
      {
        operation: "start",
        firstReason: "workspace_busy",
        release: "unknown",
        blockedActions: 1,
        rawRefusals: 1,
        nextTry: { succeeded: 1, refused: 0, unknown: 0, notObserved: 0 },
      },
    ]);

    const report = createDiagnosticReport({
      cli: {
        packageVersion: "0.3.12",
        buildId: "0.3.12+cli",
        invokedAs: "dure",
        deprecatedInvocation: false,
        resolvedPath: "/usr/local/bin/dure",
        pathResolvedPath: "/usr/local/bin/dure",
        pathMatchesCurrent: true,
      },
      app: {
        state: "running",
        channel: "stable",
        packageVersion: "0.3.12",
        buildId: "0.3.12+app",
        compatibility: { state: "available", mode: "current", detail: currentCompatibility() },
      },
      hmux: { command: "hmux", version: "0.3.12", compatible: true },
      refusals: summary,
      now,
    });
    expect(report.status).toBe("ok");
    expect(report.issues).toEqual([]);
    expect(evaluateDiagnosticCheck(report, ["app", "hmux", "path", "cli"]).passed).toBe(true);

    const rendered = formatDiagnosticReport(report);
    const serialized = JSON.stringify(report);
    expect(rendered).toContain("refusals:");
    expect(rendered).toContain("blocked_actions: 2");
    expect(rendered).toContain("raw_refusals: 4");
    expect(rendered).toContain("automatic_sleep: blocked_actions=1 raw_refusals=1");
    for (const secret of [
      "op-start-1",
      "op-move-1",
      "agent-secret-id",
      "acct-secret-a",
      "acct-secret-b",
      "secret-person",
      "private-repo",
    ]) {
      expect(rendered).not.toContain(secret);
      expect(serialized).not.toContain(secret);
    }
  });

  it("degrades cleanly on old stores, locked stores, and unavailable sqlite", async () => {
    const dir = temporaryDirectory("dure-cli-refusals-edge-");

    // Old store with unrelated tables only.
    const oldStore = path.join(dir, "old.sqlite3");
    const oldDb = new DatabaseSync(oldStore);
    oldDb.exec("CREATE TABLE legacy_meta (k TEXT PRIMARY KEY, v TEXT)");
    oldDb.close();
    const oldResult = await inspectLocalRefusals({ storePath: oldStore });
    expect(oldResult.coverage).toBe("unavailable");
    expect(oldResult.gaps).toContain("store_unsupported_schema");

    // Locked store under an exclusive write lock.
    const lockedStore = path.join(dir, "locked.sqlite3");
    const locker = new DatabaseSync(lockedStore);
    locker.exec("CREATE TABLE agent_spawn_receipts (operation_id TEXT PRIMARY KEY, state TEXT, receipt_json TEXT, created_at_ms INTEGER, updated_at_ms INTEGER)");
    locker.exec("BEGIN EXCLUSIVE");
    try {
      const lockedResult = await inspectLocalRefusals({ storePath: lockedStore, timeoutMs: 10 });
      expect(lockedResult.coverage).toBe("unavailable");
      expect(lockedResult.gaps).toContain("store_locked");
    } finally {
      locker.exec("ROLLBACK");
      locker.close();
    }

    // Node runtime without node:sqlite (e.g. Node 18).
    const noSqlite = await inspectLocalRefusals({
      storePath: oldStore,
      loadSqliteImpl: async () => null,
    });
    expect(noSqlite.coverage).toBe("unavailable");
    expect(noSqlite.gaps).toContain("sqlite_unavailable");
  });
});
