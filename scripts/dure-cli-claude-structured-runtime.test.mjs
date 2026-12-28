import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  ClaudeStructuredRuntimeBundleError,
  claudeStructuredRuntimeArguments,
  resolveBundledClaudeStructuredRuntime,
} from "../cli/lib/claude-structured-runtime.mjs";
import { realPath } from "../cli/lib/owner-file.mjs";

const WINDOWS = process.platform === "win32";
const RELAY = `dure-claude-process-relay${WINDOWS ? ".exe" : ""}`;

const temporaryRoots = [];

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function temporaryRoot() {
  const root = fs.mkdtempSync(
    path.join(os.tmpdir(), "dure-claude-runtime-bundle-"),
  );
  temporaryRoots.push(root);
  return root;
}

function writeBundle(root) {
  const cliRoot = path.join(root, "version", "bin");
  const driverRoot = path.join(cliRoot, "provider-drivers", "claude");
  const sdkRoot = path.join(
    driverRoot,
    "node_modules",
    "@anthropic-ai",
    "claude-agent-sdk",
  );
  fs.mkdirSync(sdkRoot, { recursive: true });
  const cliScriptPath = path.join(cliRoot, "dure.mjs");
  fs.writeFileSync(cliScriptPath, "#!/usr/bin/env node\n", { mode: 0o755 });
  fs.writeFileSync(
    path.join(cliRoot, RELAY),
    "#!/bin/sh\nexit 0\n",
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(driverRoot, "shared-sdk-host-entrypoint.mjs"),
    "await Promise.resolve();\n",
    { mode: 0o600 },
  );
  fs.writeFileSync(
    path.join(driverRoot, "runtime-helper.mjs"),
    "export const runtime = true;\n",
  );
  fs.writeFileSync(
    path.join(driverRoot, "package.json"),
    JSON.stringify({
      engines: { node: process.versions.node },
      dependencies: { "@anthropic-ai/claude-agent-sdk": "0.3.234" },
    }),
  );
  fs.writeFileSync(
    path.join(sdkRoot, "package.json"),
    JSON.stringify({ version: "0.3.234", claudeCodeVersion: "2.1.234" }),
  );
  return { cliRoot, cliScriptPath, driverRoot };
}

describe("bundled Claude structured runtime", () => {
  it("resolves one exact local runtime tuple and creates no service process", () => {
    const root = temporaryRoot();
    const bundle = writeBundle(root);
    const appRoot = path.join(root, "dure");
    fs.mkdirSync(appRoot, { mode: 0o700 });

    const runtime = resolveBundledClaudeStructuredRuntime({
      appRoot,
      cliScriptPath: bundle.cliScriptPath,
    });

    expect(runtime).toEqual({
      claudeCodeVersion: "2.1.234",
      payloadDigest: expect.stringMatching(/^[a-f0-9]{64}$/),
      hostEntrypoint: realPath(
        path.join(bundle.driverRoot, "shared-sdk-host-entrypoint.mjs"),
      ),
      nodeBin: realPath(process.execPath),
      relayBin: realPath(
        path.join(bundle.cliRoot, RELAY),
      ),
      runtimeRoot: realPath(
        path.join(appRoot, "runtimes", "claude-code"),
      ),
      sdkVersion: "0.3.234",
    });
    expect(claudeStructuredRuntimeArguments(runtime)).toEqual([
      "--claude-node-bin",
      runtime.nodeBin,
      "--claude-host-entrypoint",
      runtime.hostEntrypoint,
      "--claude-relay-bin",
      runtime.relayBin,
      "--claude-runtime-root",
      runtime.runtimeRoot,
    ]);
    if (!WINDOWS) expect(fs.statSync(runtime.runtimeRoot).mode & 0o077).toBe(0);
  });

  it("digests runtime payloads independently of their install path", () => {
    const firstRoot = temporaryRoot();
    const secondRoot = temporaryRoot();
    const firstBundle = writeBundle(firstRoot);
    const secondBundle = writeBundle(secondRoot);
    for (const root of [firstRoot, secondRoot]) {
      fs.mkdirSync(path.join(root, "dure"), { mode: 0o700 });
    }
    const first = resolveBundledClaudeStructuredRuntime({
      appRoot: path.join(firstRoot, "dure"),
      cliScriptPath: firstBundle.cliScriptPath,
    });
    const copied = resolveBundledClaudeStructuredRuntime({
      appRoot: path.join(secondRoot, "dure"),
      cliScriptPath: secondBundle.cliScriptPath,
    });
    expect(copied.payloadDigest).toBe(first.payloadDigest);

    fs.appendFileSync(
      path.join(secondBundle.driverRoot, "runtime-helper.mjs"),
      "export const updated = true;\n",
    );
    const updated = resolveBundledClaudeStructuredRuntime({
      appRoot: path.join(secondRoot, "dure"),
      cliScriptPath: secondBundle.cliScriptPath,
    });
    expect(updated.payloadDigest).not.toBe(first.payloadDigest);

    const relayUpdatedBundle = writeBundle(temporaryRoot());
    const relayUpdatedRoot = path.resolve(
      relayUpdatedBundle.cliRoot,
      "..",
      "..",
      "dure",
    );
    fs.mkdirSync(relayUpdatedRoot, { mode: 0o700 });
    fs.appendFileSync(
      path.join(relayUpdatedBundle.cliRoot, RELAY),
      "# updated\n",
    );
    const relayUpdated = resolveBundledClaudeStructuredRuntime({
      appRoot: relayUpdatedRoot,
      cliScriptPath: relayUpdatedBundle.cliScriptPath,
    });
    expect(relayUpdated.payloadDigest).not.toBe(first.payloadDigest);
  });

  it("keeps source checkouts without a bundled driver terminal-only", () => {
    const root = temporaryRoot();
    const appRoot = path.join(root, "dure");
    const cliRoot = path.join(root, "source", "cli");
    fs.mkdirSync(appRoot, { mode: 0o700 });
    fs.mkdirSync(cliRoot, { recursive: true });

    expect(
      resolveBundledClaudeStructuredRuntime({
        appRoot,
        cliScriptPath: path.join(cliRoot, "dure.mjs"),
      }),
    ).toBeNull();
    expect(fs.existsSync(path.join(appRoot, "runtimes"))).toBe(false);
  });

  it("rejects a partially replaced provider payload", () => {
    const root = temporaryRoot();
    const appRoot = path.join(root, "dure");
    const cliRoot = path.join(root, "version", "bin");
    fs.mkdirSync(appRoot, { mode: 0o700 });
    fs.mkdirSync(cliRoot, { recursive: true });
    fs.writeFileSync(
      path.join(cliRoot, RELAY),
      "#!/bin/sh\nexit 0\n",
      { mode: 0o755 },
    );

    expect(() =>
      resolveBundledClaudeStructuredRuntime({
        appRoot,
        cliScriptPath: path.join(cliRoot, "dure.mjs"),
      }),
    ).toThrow(
      expect.objectContaining({
        code: "claude_structured_runtime_bundle_invalid",
        reason: "payload_incomplete",
      }),
    );
  });

  it("rejects a Node generation that differs from the pinned driver", () => {
    const root = temporaryRoot();
    const bundle = writeBundle(root);
    const appRoot = path.join(root, "dure");
    fs.mkdirSync(appRoot, { mode: 0o700 });

    expect(() =>
      resolveBundledClaudeStructuredRuntime({
        appRoot,
        cliScriptPath: bundle.cliScriptPath,
        nodeVersion: "24.15.1",
      }),
    ).toThrow(
      expect.objectContaining({
        code: "claude_structured_runtime_bundle_invalid",
        reason: "node_version_mismatch",
      }),
    );
  });

  // The CLI starts an older backend again where it is installed, which may be
  // a release that came with another Node.
  it.skipIf(WINDOWS)("runs a bundle made for another Node on the Node it carries", () => {
    const root = temporaryRoot();
    const bundle = writeBundle(root);
    const appRoot = path.join(root, "dure");
    fs.mkdirSync(appRoot, { mode: 0o700 });
    const manifestPath = path.join(bundle.driverRoot, "package.json");
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    fs.writeFileSync(manifestPath, JSON.stringify({ ...manifest, engines: { node: "24.1.2" } }));
    const node = path.join(bundle.cliRoot, "node");
    const resolve = () =>
      resolveBundledClaudeStructuredRuntime({ appRoot, cliScriptPath: bundle.cliScriptPath });
    const mismatch = expect.objectContaining({ reason: "node_version_mismatch" });

    expect(resolve).toThrow(mismatch);
    fs.writeFileSync(node, "another Node", { mode: 0o755 });
    expect(resolve().nodeBin).toBe(fs.realpathSync(node));
    // One that others can change is refused, with what is wrong with it.
    fs.chmodSync(node, 0o775);
    expect(resolve).toThrow(
      expect.objectContaining({ reason: "node_invalid", fault: "writable_by_others" }),
    );
    // A bundle that was built with the wrong Node is still refused by its own.
    fs.rmSync(node);
    fs.symlinkSync(process.execPath, node);
    expect(resolve).toThrow(mismatch);
  });

  it.skipIf(WINDOWS)("rejects a provider executable replaced by a symlink", () => {
    const root = temporaryRoot();
    const bundle = writeBundle(root);
    const appRoot = path.join(root, "dure");
    const relay = path.join(bundle.cliRoot, RELAY);
    const replacement = path.join(root, "replacement-relay");
    fs.mkdirSync(appRoot, { mode: 0o700 });
    fs.writeFileSync(replacement, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    fs.rmSync(relay);
    fs.symlinkSync(replacement, relay);

    expect(() =>
      resolveBundledClaudeStructuredRuntime({
        appRoot,
        cliScriptPath: bundle.cliScriptPath,
      }),
    ).toThrow(
      expect.objectContaining({
        code: "claude_structured_runtime_bundle_invalid",
        reason: "relay_invalid",
      }),
    );
  });

  it.skipIf(WINDOWS)("names a provider file other users can change as its fault", () => {
    const root = temporaryRoot();
    const bundle = writeBundle(root);
    const appRoot = path.join(root, "dure");
    fs.mkdirSync(appRoot, { mode: 0o700 });
    const entrypoint = path.join(bundle.driverRoot, "shared-sdk-host-entrypoint.mjs");
    const resolve = () =>
      resolveBundledClaudeStructuredRuntime({ appRoot, cliScriptPath: bundle.cliScriptPath });

    // As a Git archive extracted under umask 002 leaves it (#3216).
    fs.chmodSync(entrypoint, 0o664);
    expect(resolve).toThrow(
      expect.objectContaining({
        code: "claude_structured_runtime_bundle_invalid",
        reason: "entrypoint_invalid",
        fault: "writable_by_others",
      }),
    );
    fs.chmodSync(entrypoint, 0o600);
    expect(resolve().hostEntrypoint).toBe(realPath(entrypoint));

    // The fault names only write access: a file that is wrong otherwise too has none.
    fs.writeFileSync(entrypoint, "");
    fs.chmodSync(entrypoint, 0o664);
    let refusal;
    try {
      resolve();
    } catch (error) {
      refusal = error;
    }
    expect(refusal).toMatchObject({ reason: "entrypoint_invalid" });
    expect(refusal).not.toHaveProperty("fault");
  });

  it.skipIf(WINDOWS)("names no bundle fault for a Node the bundle does not carry", () => {
    const root = temporaryRoot();
    const bundle = writeBundle(root);
    const appRoot = path.join(root, "dure");
    fs.mkdirSync(appRoot, { mode: 0o700 });
    const node = path.join(root, "node");
    fs.writeFileSync(node, "#!/bin/sh\nexit 0\n");
    fs.chmodSync(node, 0o775);

    let refusal;
    try {
      resolveBundledClaudeStructuredRuntime({
        appRoot,
        cliScriptPath: bundle.cliScriptPath,
        nodeExecutable: node,
      });
    } catch (error) {
      refusal = error;
    }
    expect(refusal).toMatchObject({ reason: "node_invalid" });
    expect(refusal).not.toHaveProperty("fault");
  });

  it("uses a typed provider boundary error", () => {
    expect(new ClaudeStructuredRuntimeBundleError("fixture")).toMatchObject({
      code: "claude_structured_runtime_bundle_invalid",
      reason: "fixture",
    });
  });
});
