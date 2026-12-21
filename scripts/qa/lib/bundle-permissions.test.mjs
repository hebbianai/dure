import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { resolveBundledClaudeStructuredRuntimePayload } from "../../../cli/lib/claude-structured-runtime.mjs";
import { normalizeBundlePermissions, restrictQaUmask } from "./bundle-permissions.mjs";

const describePosix = process.platform === "win32" ? describe.skip : describe;

describePosix("QA bundle permission normalization", () => {
  it("clears group and other write bits from a bundle assembled under umask 002 while keeping executable bits", () => {
    const previousMask = process.umask(0o002);
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-bundle-perms-"));
    try {
      const bundle = path.join(root, "bundle");
      const bin = path.join(bundle, "bin");
      const driver = path.join(bin, "provider-drivers", "claude");
      const sdk = path.join(driver, "node_modules", "@anthropic-ai", "claude-agent-sdk");
      fs.mkdirSync(sdk, { recursive: true });
      fs.writeFileSync(path.join(bin, "dure.mjs"), "#!/usr/bin/env node\n", { mode: 0o775 });
      fs.writeFileSync(path.join(bin, "dure-claude-process-relay"), "#!/bin/sh\n", { mode: 0o775 });
      fs.writeFileSync(path.join(driver, "package.json"), JSON.stringify({
        name: "claude-driver",
        version: "0.0.1",
        engines: { node: process.versions.node },
        dependencies: { "@anthropic-ai/claude-agent-sdk": "0.1.0" },
      }));
      fs.writeFileSync(path.join(driver, "shared-sdk-host-entrypoint.mjs"), "export {};\n");
      fs.writeFileSync(path.join(sdk, "package.json"), JSON.stringify({
        name: "@anthropic-ai/claude-agent-sdk",
        version: "0.1.0",
        claudeCodeVersion: "2.0.0",
        main: "index.mjs",
      }));
      fs.writeFileSync(path.join(sdk, "index.mjs"), "export {};\n");
      fs.writeFileSync(path.join(sdk, "cli.js"), "#!/usr/bin/env node\n", { mode: 0o775 });
      const outside = path.join(root, "outside.txt");
      fs.writeFileSync(outside, "keep me writable", { mode: 0o664 });
      fs.symlinkSync(outside, path.join(bundle, "external-link"));

      // Under umask 002, assembled files are group-writable and refused with entrypoint_invalid.
      expect(fs.statSync(path.join(driver, "shared-sdk-host-entrypoint.mjs")).mode & 0o022).not.toBe(0);
      expect(() =>
        resolveBundledClaudeStructuredRuntimePayload({ cliScriptPath: path.join(bin, "dure.mjs") }),
      ).toThrow(/entrypoint_invalid/u);

      normalizeBundlePermissions(bundle);

      expect(fs.statSync(bundle).mode & 0o022).toBe(0);
      expect(fs.statSync(path.join(bin, "dure.mjs")).mode & 0o777).toBe(0o755);
      expect(fs.statSync(path.join(driver, "shared-sdk-host-entrypoint.mjs")).mode & 0o022).toBe(0);
      expect(fs.statSync(outside).mode & 0o020).toBe(0o020);

      const payload = resolveBundledClaudeStructuredRuntimePayload({
        cliScriptPath: path.join(bin, "dure.mjs"),
      });
      expect(payload?.sdkVersion).toBe("0.1.0");
    } finally {
      process.umask(previousMask);
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("restricts process umask to 022 so newly written files are not group-writable", () => {
    const previousMask = process.umask(0o002);
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-umask-"));
    try {
      restrictQaUmask();
      const created = path.join(root, "created.txt");
      fs.writeFileSync(created, "hello\n");
      expect(fs.statSync(created).mode & 0o022).toBe(0);
    } finally {
      process.umask(previousMask);
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
