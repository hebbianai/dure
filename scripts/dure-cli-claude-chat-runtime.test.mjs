import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { runBackendPrepareCommand } from "../cli/lib/backend-setup-command.mjs";
import {
  claudeChatRuntimeDependency,
  inspectClaudeChatRuntime,
  prepareClaudeChatRuntime,
} from "../cli/lib/claude-chat-runtime.mjs";
import { environmentDoctorLines } from "../cli/lib/environment-doctor-lines.mjs";

const DRIVER_SOURCE = fileURLToPath(
  new URL("../crates/dure-app/control-plane/provider-drivers/claude/", import.meta.url),
);
const SDK_VERSION = "0.3.234";
const CLAUDE_CODE_VERSION = "2.1.234";

const MB = 1024 * 1024;

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

/**
 * A CLI payload with the real runtime-artifact contract and stand-ins for the
 * SDK loader and the npm download: `provision` decides what the download does.
 */
function payload(provision, { freeBytes = 4096 * MB } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-chat-runtime-"));
  roots.push(root);
  const cliRoot = path.join(root, "version", "bin");
  const driverRoot = path.join(cliRoot, "provider-drivers", "claude");
  const sdkRoot = path.join(driverRoot, "node_modules", "@anthropic-ai", "claude-agent-sdk");
  fs.mkdirSync(sdkRoot, { recursive: true });
  const cliScriptPath = path.join(cliRoot, "dure.mjs");
  fs.writeFileSync(cliScriptPath, "#!/usr/bin/env node\n", { mode: 0o755 });
  fs.writeFileSync(path.join(cliRoot, "dure-claude-process-relay"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  fs.writeFileSync(path.join(driverRoot, "shared-sdk-host-entrypoint.mjs"), "await Promise.resolve();\n", {
    mode: 0o600,
  });
  fs.writeFileSync(
    path.join(driverRoot, "package.json"),
    JSON.stringify({
      engines: { node: process.versions.node },
      dependencies: { "@anthropic-ai/claude-agent-sdk": SDK_VERSION },
    }),
  );
  fs.writeFileSync(
    path.join(sdkRoot, "package.json"),
    JSON.stringify({ version: SDK_VERSION, claudeCodeVersion: CLAUDE_CODE_VERSION }),
  );
  for (const name of ["claude-runtime-artifact.mjs", "program-launch.mjs"]) {
    fs.copyFileSync(path.join(DRIVER_SOURCE, name), path.join(driverRoot, name));
  }
  fs.writeFileSync(
    path.join(driverRoot, "sdk-runtime.mjs"),
    `import { claudeRuntimeTarget } from "./claude-runtime-artifact.mjs";
export const pinnedClaudeRuntimeSource = () => ({ executableSize: ${292 * MB} });
export async function loadPinnedClaudeSdkRuntime() {
  return {
    metadata: { claudeCodeVersion: "${CLAUDE_CODE_VERSION}", sdkVersion: "${SDK_VERSION}" },
    runtimeSource: { target: claudeRuntimeTarget() },
  };
}
`,
  );
  const source = path.join(root, "claude");
  fs.writeFileSync(source, `#!/bin/sh\necho "${CLAUDE_CODE_VERSION} (Claude Code)"\n`, { mode: 0o755 });
  fs.writeFileSync(
    path.join(driverRoot, "claude-runtime-provision.mjs"),
    `export const claudeRuntimeRoom = ({ executableSize }) => ({ freeBytes: ${freeBytes}, neededBytes: executableSize });
export const lacksRoom = ({ freeBytes, neededBytes }) => freeBytes !== null && freeBytes < neededBytes;
` +
    (provision === "download"
      ? `import { installClaudeRuntimeArtifact } from "./claude-runtime-artifact.mjs";
export function ensureClaudeRuntimeArtifact(configuration) {
  return installClaudeRuntimeArtifact({
    claudeCodeVersion: configuration.claudeCodeVersion,
    runtimeRoot: configuration.runtimeRoot,
    sdkVersion: configuration.sdkVersion,
    target: configuration.runtimeSource.target,
    sourceExecutable: ${JSON.stringify(source)},
  });
}
`
      : `export async function ensureClaudeRuntimeArtifact() {
  const error = new Error("dure_claude_runtime_provision_download_failed");
  error.reason = "download_failed";
  throw error;
}
`),
  );
  const home = path.join(root, "dure-home");
  fs.mkdirSync(home, { mode: 0o700 });
  return { cliScriptPath, environment: { DURE_HOME: home, HOME: root } };
}

describe("Claude chat runtime readiness", () => {
  it("has nothing to fix on a host whose first Claude chat will download it", async () => {
    const options = payload("download");

    const runtime = await inspectClaudeChatRuntime(options);
    const dependency = claudeChatRuntimeDependency(runtime);

    expect(runtime).toMatchObject({
      state: "not_provisioned",
      sdkVersion: SDK_VERSION,
      room: { enough: true, neededBytes: 292 * MB },
    });
    expect(dependency).toMatchObject({ id: "claude-chat-runtime", ok: true });
    expect(dependency.fixCommand).toBeUndefined();
    expect(dependency.guidance).toBe(
      "Not here yet: the first Claude chat on this host downloads it, which takes 292 MB in its home.",
    );
    expect(fs.readdirSync(options.environment.DURE_HOME)).toEqual([]);
    expect(environmentDoctorLines({ dependencies: [dependency] })).toEqual([
      expect.stringContaining("✓"),
      `    ${dependency.guidance}`,
    ]);
  });

  it("says how much room is missing, and that no command can fix it", async () => {
    const dependency = claudeChatRuntimeDependency(
      await inspectClaudeChatRuntime(payload("download", { freeBytes: 120 * MB })),
    );

    expect(dependency).toMatchObject({ ok: false, state: "not_provisioned" });
    expect(dependency.fixCommand).toBeUndefined();
    expect(dependency.guidance).toContain("It takes 292 MB in this host's home, where 120 MB is free.");
  });

  it("doesn't call a home too small whose free room is unknown", async () => {
    const runtime = await inspectClaudeChatRuntime(payload("download", { freeBytes: null }));

    expect(claudeChatRuntimeDependency(runtime).ok).toBe(true);
  });

  it("downloads only where an earlier one is, when asked to", async () => {
    const options = payload("download");
    const runtimes = path.join(options.environment.DURE_HOME, "runtimes", "claude-code");
    fs.mkdirSync(runtimes, { recursive: true, mode: 0o700 });

    expect(await prepareClaudeChatRuntime({ ...options, onlyIfPresent: true })).toMatchObject({
      state: "not_provisioned",
    });
    expect(fs.readdirSync(runtimes)).toEqual([]);

    const earlier = path.join(runtimes, "sdk-0.3.100", "cli-2.1.100", `${process.platform}-any`);
    fs.mkdirSync(earlier, { recursive: true, mode: 0o700 });
    expect(await prepareClaudeChatRuntime({ ...options, onlyIfPresent: true })).toMatchObject({
      state: "not_provisioned",
    });

    fs.writeFileSync(path.join(earlier, "manifest.json"), "{}");
    expect(await prepareClaudeChatRuntime({ ...options, onlyIfPresent: true })).toMatchObject({ state: "current" });
  });

  it("takes --if-present on the command, and nothing else", async () => {
    const { cliScriptPath, environment } = payload("download");
    vi.stubEnv("DURE_HOME", environment.DURE_HOME);
    const written = vi.spyOn(process.stdout, "write").mockReturnValue(true);
    const fail = (message) => {
      throw new Error(message);
    };
    const prepare = async (...rest) => {
      written.mockClear();
      await runBackendPrepareCommand({ rest: ["prepare", ...rest], json: true }, { cliScriptPath, fail });
      return JSON.parse(written.mock.calls[0][0]).dependencies[0].state;
    };
    try {
      expect(await prepare("--if-present")).toBe("not_provisioned");
      expect(await prepare()).toBe("current");
      await expect(prepare("--if-absent")).rejects.toThrow("Usage: dure backend prepare [--if-present] [--json]");
    } finally {
      written.mockRestore();
      vi.unstubAllEnvs();
    }
  });

  it("downloads it with the payload's own driver, after which the check passes", async () => {
    const options = payload("download");

    const prepared = await prepareClaudeChatRuntime(options);

    expect(prepared).toMatchObject({ state: "current", claudeCodeVersion: CLAUDE_CODE_VERSION });
    expect(claudeChatRuntimeDependency(await inspectClaudeChatRuntime(options)).ok).toBe(true);
  });

  it("keeps why the download failed, which the first turn would otherwise hide", async () => {
    const options = payload("fail");

    const dependency = claudeChatRuntimeDependency(await prepareClaudeChatRuntime(options));

    expect(dependency).toMatchObject({ ok: false, state: "not_provisioned", fixCommand: "dure backend prepare" });
    expect(dependency.guidance).toContain("Downloading it here failed (download_failed).");
  });

  it("names the repair for a bundle file its group or other users can change (#3216)", async () => {
    const options = payload("download");
    const entrypoint = path.join(
      path.dirname(options.cliScriptPath), "provider-drivers", "claude", "shared-sdk-host-entrypoint.mjs",
    );
    fs.chmodSync(entrypoint, 0o664);

    const runtime = await inspectClaudeChatRuntime(options);

    expect(runtime).toEqual({ state: "unavailable", reason: "entrypoint_invalid", fault: "writable_by_others" });
    expect(claudeChatRuntimeDependency(runtime)).toMatchObject({
      ok: false,
      fixCommand: "dure install --global",
      guidance: "Claude chats cannot start on this host: a file of this Dure CLI bundle can be changed " +
        "by its group or by other users (entrypoint_invalid). Run dure install --global to remove that write access.",
    });
    expect(environmentDoctorLines({ dependencies: [claudeChatRuntimeDependency(runtime)] })).toEqual([
      expect.stringMatching(/✗.* Claude chat runtime — dure install --global$/),
      `    ${claudeChatRuntimeDependency(runtime).guidance}`,
    ]);
    // `dure backend prepare` reports the same.
    expect(claudeChatRuntimeDependency(await prepareClaudeChatRuntime(options)).fixCommand).toBe(
      "dure install --global",
    );
  });

  it("says a CLI without the Claude driver cannot run Claude chat at all", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-chat-runtime-"));
    roots.push(root);
    fs.writeFileSync(path.join(root, "dure.mjs"), "");

    const runtime = await inspectClaudeChatRuntime({
      cliScriptPath: path.join(root, "dure.mjs"),
      environment: { DURE_HOME: root },
    });

    expect(runtime).toEqual({ state: "unavailable", reason: "payload_absent" });
    expect(claudeChatRuntimeDependency(runtime).fixCommand).toBeUndefined();
  });
});
