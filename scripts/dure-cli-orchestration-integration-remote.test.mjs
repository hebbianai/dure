import { execFileSync, spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { BACKEND_PROFILES_KIND } from "../cli/lib/backend-profiles.mjs";
import { createOrchestrationIntegrationDeliveryPackage } from "../cli/lib/orchestration-integration-bundle.mjs";
import {
  deliveryScript,
  runRemoteOrchestrationIntegration,
} from "../cli/lib/orchestration-integration-remote.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const cliScriptPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/**
 * A worker host set up by `dure backend install`: no Node on PATH, only the
 * one the installed Dure CLI bundles. Its shell runs the delivery script the
 * way SSH would, with nothing on PATH but the two tools the script uses.
 */
function headlessWorker() {
  const root = mkdtempSync(join(tmpdir(), "dure-integration-remote-"));
  roots.push(root);
  const home = join(root, "home");
  const tools = join(root, "tools");
  const dureNode = join(home, ".local", "share", "hebbian-ide-cli", "current", "bin");
  mkdirSync(dureNode, { recursive: true });
  mkdirSync(tools);
  writeFileSync(
    join(dureNode, "node"),
    `#!/bin/sh\n: > "$HOME/dure-node-ran"\nexec ${JSON.stringify(process.execPath)} "$@"\n`,
    { mode: 0o755 },
  );
  for (const tool of ["mktemp", "rm"]) {
    const located = execFileSync("/bin/sh", ["-c", `command -v ${tool}`], { encoding: "utf8" }).trim();
    symlinkSync(located, join(tools, tool));
  }
  const exchange = (argv, input) =>
    new Promise((resolve) => {
      expect(argv.at(-1)).toBe("/bin/sh -s");
      const child = spawn("/bin/sh", ["-s"], { env: { HOME: home, PATH: tools } });
      const stdout = [];
      child.stdout.on("data", (chunk) => stdout.push(chunk));
      child.stderr.on("data", (chunk) => process.stderr.write(chunk));
      child.stdin.on("error", () => {});
      child.on("close", (code) =>
        resolve({ kind: code === 0 ? "success" : "nonzero", code, stdout: Buffer.concat(stdout) }),
      );
      child.stdin.end(input);
    });
  const dureHome = join(root, "client");
  mkdirSync(dureHome, { mode: 0o700 });
  writeFileSync(
    join(dureHome, "backend-profiles.json"),
    `${JSON.stringify({
      schemaVersion: 1,
      kind: BACKEND_PROFILES_KIND,
      profiles: [
        sshBackendProfile({
          id: "vm-1",
          capabilities: ["backend.transport.ssh_gateway", "orchestration.invoke"],
        }),
      ],
    })}\n`,
    { mode: 0o600 },
  );
  return { home, dureHome, exchange };
}

describe("dure integration install --remote", () => {
  it("installs on a host whose only Node is the one its Dure CLI bundles", async () => {
    const worker = headlessWorker();

    const receipts = await runRemoteOrchestrationIntegration(
      {
        action: "install",
        approval: true,
        backend: "vm-1",
        channel: "stable",
        cliScriptPath,
        global: true,
        provider: "claude",
      },
      {
        environment: { DURE_HOME: worker.dureHome },
        exchange: worker.exchange,
        requestBackend: async () => ({
          result: { schemaVersion: 1, status: "ready" },
          backend: { generation: "gen-1" },
        }),
        resolveSshReferences: () => ({
          pin: () => ({ knownHostsFile: "/dev/null", dispose() {} }),
        }),
      },
    );

    expect(receipts).toEqual([
      expect.objectContaining({ provider: "claude", status: "current", scope: "global" }),
    ]);
    expect(existsSync(join(worker.home, "dure-node-ran"))).toBe(true);
  });

  it("leaves a fifth of every delivery budget for the payload to grow into", () => {
    const deliveryPackage = createOrchestrationIntegrationDeliveryPackage(cliScriptPath, {
      action: "install",
      approval: true,
      channel: "stable",
      global: true,
      provider: "claude",
      transportRef: "vm-1",
    });
    const { budgets } = deliveryScript(deliveryPackage);

    expect(budgets.map(({ part }) => part)).toEqual(["decodedArchive", "compressedArchive", "script"]);
    for (const { part, bytes, limit } of budgets) {
      expect(
        bytes,
        `An SSH worker delivery's ${part} spends ${bytes} of its ${limit} bytes. Shrink the ` +
          "orchestration payload, or raise its DELIVERY_BUDGETS entry in " +
          "cli/lib/orchestration-integration-remote.mjs once you know what that bound guards.",
      ).toBeLessThanOrEqual(limit * 0.8);
    }
  });
});
