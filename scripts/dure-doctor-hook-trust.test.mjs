import { execFile } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify, stripVTControlCharacters } from "node:util";
import { expect, it } from "vitest";
import { mutateOrchestrationIntegrations } from "../cli/lib/orchestration-integration.mjs";
import { parseAgentEnvironmentReport } from "../src/lib/agents/agentEnvironment.ts";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";

const cliScriptPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const defaultCommand = "dure run --provider codex --runtime terminal --backend local --account default hello";
const profile = (referenceId, credentialGeneration) =>
  ({ schemaVersion: 1, providerId: "codex", referenceId, credentialGeneration });

function fixture({ onTestFinished }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dt-"));
  onTestFinished(() => fs.rmSync(root, { recursive: true, force: true }));
  const dureHome = path.join(root, ".dure");
  fs.mkdirSync(dureHome, { mode: 0o700 });
  const env = {
    PATH: process.env.PATH, HOME: root, DURE_HOME: dureHome, CODEX_HOME: path.join(root, ".codex"),
    HMUX_DISCOVERY_ROOT: path.join(root, "hmux"), DURE_APP_CHANNEL: "stable",
    DURE_CONTROL_PLANE_BIN: path.join(root, "absent"),
  };
  const install = (provider) => mutateOrchestrationIntegrations({
    action: "install", approval: true, provider, homeDirectory: root, dureHome, global: true, channel: "stable", cliScriptPath,
  });
  // execFile rejects on a nonzero exit in either format.
  const doctor = async (...args) => (await promisify(execFile)(process.execPath,
    [cliScriptPath, "doctor", ...args], { cwd: root, env })).stdout;
  const report = async () => {
    const stdout = await doctor("--json");
    const integration = JSON.parse(stdout).dependencies.find((dep) => dep.id === "orchestration-integration");
    return { stdout, integration, codex: integration.details.find((detail) => detail.provider === "codex") };
  };
  const backend = async (result, capabilities = ["account_recovery.v1", "account_recovery.login_observation.v1"]) => {
    const { profile, socketPath } = managedLocalCatalog(dureHome, capabilities);
    const { server, requests } = localBackendServer(profile, ({ operation }) =>
      operation === "provider_recovery.get" ? result : { schemaVersion: 1, version: "1.0.0" });
    await listen(server, socketPath);
    onTestFinished(() => new Promise((resolve) => server.close(resolve)));
    return requests;
  };
  return { install, doctor, report, backend };
}

it("distinguishes a current installation from unverified trust without failing doctor", async (context) => {
  const { install, doctor, report, backend } = fixture(context);
  install();
  await backend({ schemaVersion: 1, profiles: [] });
  const { integration, codex } = await report();
  expect(integration.ok).toBe(true);
  expect(codex).toMatchObject({ status: "current", notices: [],
    hookTrust: { state: "not_verified", accounts: ["default"], command: defaultCommand } });
  expect(integration.details.find((detail) => detail.provider === "claude")).not.toHaveProperty("hookTrust");
  expect(stripVTControlCharacters(await doctor()).split("\n").slice(0, 2)).toEqual([
    "✓ durable orchestration integration installed",
    `    codex — hook trust not verified for 1 home (default). Run once and review hooks in Codex — ${defaultCommand}`,
  ]);
});

it("omits the trust note and account lookup until Codex is installed", async (context) => {
  const { install, doctor, report, backend } = fixture(context);
  install("claude");
  const requests = await backend({ schemaVersion: 1, profiles: [] });
  expect((await report()).codex).not.toHaveProperty("hookTrust");
  expect(await doctor()).not.toContain("hook trust");
  expect(requests.some(({ operation }) => operation === "provider_recovery.get")).toBe(false);
  install("codex");
  expect(await doctor()).toContain("hook trust not verified");
});

it("groups homes by login, keeps labels private and never treats an agent run as hook evidence", async (context) => {
  const { install, doctor, report, backend } = fixture(context);
  install();
  const work = profile("account-1", "gen-a");
  const requests = await backend({
    schemaVersion: 1,
    profiles: [work, profile("alias", "gen-a"), profile("codex-ci", "gen-b"), profile("other", "gen-c")],
    names: [
      { credentialGeneration: "gen-a", name: "Team Work" },
      { credentialGeneration: "gen-b", name: "private@example.com" },
      { credentialGeneration: "gen-c", name: "/private/folder" },
    ],
    agentRan: [work],
  });
  const { codex, stdout } = await report();
  const command = "dure run --provider codex --runtime terminal --backend local --account ACCOUNT hello";
  expect(codex.hookTrust).toMatchObject({ state: "not_verified", accounts: ["default", "Team Work", "codex-ci", "other"], command });
  const text = await doctor();
  expect(text.split("\n").filter((line) => line.includes("hook trust"))).toEqual([
    `    codex — hook trust not verified for 4 homes (default, Team Work, codex-ci, other). Run once per account and review hooks in Codex — ${command}`,
  ]);
  expect(text + stdout).not.toMatch(/private@example|\/private\/folder|gen-a|alias/);
  expect(requests.filter(({ operation }) => operation !== "backend.release").map(({ body }) => body))
    .toEqual(Array(2).fill({ schemaVersion: 1, providerId: "codex" }));
});

it("keeps the default home unverified on an older backend and preserves the settings reader contract", async (context) => {
  const { install, doctor, report, backend } = fixture(context);
  install();
  const requests = await backend(null, ["backend.release.v1"]);
  const { stdout, codex } = await report();
  expect(codex.hookTrust).toMatchObject({ state: "not_verified", accounts: ["default"], accountListAvailable: false });
  expect(await doctor()).toContain("Account list unavailable.");
  expect(requests.every(({ operation }) => operation === "backend.release")).toBe(true);
  const parsed = parseAgentEnvironmentReport({ code: 0, stdout });
  expect(parsed.cliState).toBe("ok");
  expect(parsed.dependencies.find((dep) => dep.id === "orchestration-integration")?.ok).toBe(true);
});

it("prints the check command and exits zero even without a backend or a Claude install", async (context) => {
  const { install, doctor, report } = fixture(context);
  install("codex");
  const { integration, codex } = await report();
  expect(integration.ok).toBe(false);
  expect(codex.hookTrust?.state).toBe("not_verified");
  expect(await doctor()).toContain(defaultCommand);
});
