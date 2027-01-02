import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, expect, test } from "vitest";
import {
  createDureCliInstallerFixture, dureCliInstallerFixtureEnvironment, writeClaudeRelayFixture, writeControlPlaneFixture,
} from "./lib/dure-cli-install-test-fixture.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

// The fixture's programs are shell scripts.
test.skipIf(process.platform === "win32")("a package whose programs were signed afterwards installs once its lists are written anew", async () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dure-cli-reseal-")));
  roots.push(root);
  const repository = createDureCliInstallerFixture(root);
  const controlPlane = path.join(root, "dure-control-plane");
  writeControlPlaneFixture(controlPlane);
  writeClaudeRelayFixture(controlPlane);
  const bundle = path.join(root, "bundle");
  const environment = dureCliInstallerFixtureEnvironment(repository, scriptTestEnvironment({
    HOME: path.join(root, "home"), DURE_APP_CHANNEL: "stable",
    DURE_CONTROL_PLANE_BIN: controlPlane,
    DURE_CLAUDE_PROCESS_RELAY_BIN: path.join(root, "dure-claude-process-relay"),
    DURE_HMUX_BIN: controlPlane, DURE_HMUX_RUNTIME_BIN: controlPlane,
    DURE_HMUX_BUILD_ID: "hmux-reseal-fixture", DURE_CLI_SOURCE_REVISION: "a".repeat(40),
  }));
  const run = (...args) => spawnSync(process.execPath, args, { cwd: repository, env: environment, encoding: "utf8", timeout: 30_000 });
  const packed = run("scripts/install-dure-cli.mjs", "--bundle", bundle);
  expect(packed.status, packed.stderr).toBe(0);

  const versions = path.join(bundle, "versions");
  const only = () => {
    const names = fs.readdirSync(versions);
    expect(names).toHaveLength(1);
    return names[0];
  };
  const install = async (to) => {
    const version = path.join(versions, only());
    const { promoteDureCli } = await import(pathToFileURL(path.join(version, "bin/lib/dure-cli-promotion.mjs")).href);
    return promoteDureCli({
      sourceVersionDirectory: version, installRoot: path.join(root, to), commandDirectory: path.join(root, to, "bin"),
    });
  };
  const before = only();
  for (const name of ["dure-control-plane", "dure-claude-process-relay", "hmux", "hmux-runtime"]) {
    fs.appendFileSync(path.join(versions, before, "bin", name), `\n# signature of ${name}\n`);
  }
  await expect(install("refused")).rejects.toThrow("digest does not match");

  const reseal = path.resolve("scripts/reseal-dure-cli.mjs");
  const resealed = run(reseal, bundle);
  expect(resealed.status, resealed.stderr).toBe(0);
  const after = only();
  expect(after).not.toBe(before);
  expect(resealed.stdout.trim()).toBe(after);
  await expect(install("installed")).resolves.toMatchObject({ buildId: after });
}, 40_000);
