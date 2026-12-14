import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  claudeChatRuntimeDependency,
  inspectClaudeChatRuntime,
  prepareClaudeChatRuntime,
} from "../cli/lib/claude-chat-runtime.mjs";

const DRIVER_SOURCE = fileURLToPath(
  new URL("../crates/dure-app/control-plane/provider-drivers/claude/", import.meta.url),
);
const SDK_VERSION = "0.3.234";
const CLAUDE_CODE_VERSION = "2.1.234";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

/**
 * A CLI payload with the real runtime-artifact contract and stand-ins for the
 * SDK loader and the npm download: `provision` decides what the download does.
 */
function payload(provision) {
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
    provision === "download"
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
`,
  );
  const home = path.join(root, "dure-home");
  fs.mkdirSync(home, { mode: 0o700 });
  return { cliScriptPath, environment: { DURE_HOME: home, HOME: root } };
}

describe("Claude chat runtime readiness", () => {
  it("reports a host that has not downloaded the runtime yet and names the command", async () => {
    const options = payload("download");

    const runtime = await inspectClaudeChatRuntime(options);
    const dependency = claudeChatRuntimeDependency(runtime);

    expect(runtime).toMatchObject({ state: "not_provisioned", sdkVersion: SDK_VERSION });
    expect(dependency).toMatchObject({
      id: "claude-chat-runtime",
      ok: false,
      fixCommand: "dure backend prepare",
    });
    expect(fs.readdirSync(options.environment.DURE_HOME)).toEqual([]);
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

    expect(dependency).toMatchObject({ ok: false, state: "not_provisioned" });
    expect(dependency.guidance).toContain("downloading it here failed (download_failed)");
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
