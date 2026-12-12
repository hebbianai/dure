import fs from "node:fs";
import { describe, expect, it, vi } from "vitest";
import { runBackendTeamTrialCommand } from "../cli/lib/backend-team-trial.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";

const LOCAL = { profile: { id: "local", transport: { kind: "local" } }, transportOptions: {}, managedLocal: true };

/** The command as `dure backend team-trial <args>`, over a backend that
 * answers `answer` (or throws it). */
async function run(args, { answer, backend = LOCAL, environment = {}, json = false } = {}) {
  const requestBackend = vi.fn(async () => {
    if (answer instanceof Error) throw answer;
    return { backend: {}, result: { schemaVersion: 1, ...answer } };
  });
  const selectBackend = vi.fn(async () => backend);
  let out = "";
  let err = "";
  const exitCode = await runBackendTeamTrialCommand(
    { rest: ["team-trial", ...args], json },
    {
      cliScriptPath: "/opt/dure/dure.mjs",
      environment,
      fail: (message) => {
        throw new Error(message);
      },
      requestBackend,
      selectBackend,
      stdout: { write: (text) => (out += text) },
      stderr: { write: (text) => (err += text) },
    },
  );
  return { exitCode, out, err, requestBackend, selectBackend };
}

const OFFERED = { offeredBy: "trial", chosen: false, on: false };

describe("dure backend team-trial", () => {
  it("offers the trial and says what it is, where the keys stay and how to take it back", async () => {
    const { exitCode, out, requestBackend } = await run(["offer"], { answer: OFFERED });
    expect(exitCode).toBe(0);
    expect(requestBackend.mock.calls[0][1]).toEqual({
      operation: "phone_hub.team_trial",
      requiredCapabilities: ["phone_hub.v1"],
      body: { schemaVersion: 1, offer: true },
    });
    expect(out).toContain("internal trial");
    expect(out).toContain("Settings → Workspaces");
    expect(out).toContain("login keychain");
    expect(out).toContain("dure backend team-trial withdraw");
  });

  it("says that an offer made again turns on what was chosen before", async () => {
    const { out } = await run(["offer"], { answer: { offeredBy: "trial", chosen: true, on: true } });
    expect(out).toContain("It is on now, as it was chosen before.");
  });

  it("takes the offer back, and says what stops and what stays", async () => {
    const { out, requestBackend } = await run(["withdraw"], { answer: { offeredBy: null, chosen: true, on: false } });
    expect(requestBackend.mock.calls[0][1].body).toEqual({ schemaVersion: 1, offer: false });
    expect(out).toContain("offline");
    expect(out).toContain("stay");
  });

  it("asks how it stands without changing it", async () => {
    const { out, requestBackend } = await run([], { answer: OFFERED });
    expect(requestBackend.mock.calls[0][1].body).toEqual({ schemaVersion: 1 });
    expect(out).toBe("Team chat is offered on this computer for an internal trial, and is off.\n");
    expect((await run(["status"], { answer: { offeredBy: null, chosen: false, on: false } })).out).toBe(
      "Team chat is not offered on this computer.\n",
    );
    expect((await run(["status"], { answer: { offeredBy: "build", chosen: true, on: true } })).out).toBe(
      "Team chat is offered on this computer by its Dure version, and is on.\n",
    );
  });

  it("prints the backend's answer as JSON when asked to", async () => {
    const { out } = await run(["status"], { answer: OFFERED, json: true });
    expect(JSON.parse(out)).toEqual({ schemaVersion: 1, kind: "dure.backend.team_trial", ok: true, ...OFFERED });
  });

  it("only ever asks this computer's own backend", async () => {
    const { selectBackend } = await run(["offer"], {
      answer: OFFERED,
      environment: { DURE_BACKEND_PROFILE: "studio-server", HOME: "/h" },
    });
    expect(selectBackend).toHaveBeenCalledWith({ cliScriptPath: "/opt/dure/dure.mjs", environment: { HOME: "/h" } });
    const elsewhere = await run(["offer"], { answer: OFFERED, backend: { ...LOCAL, managedLocal: false } });
    expect(elsewhere.exitCode).toBe(2);
    expect(elsewhere.requestBackend).not.toHaveBeenCalled();
    expect(elsewhere.err).toContain("this computer's own backend");
  });

  it("says why a build takes no offer, and that an older backend needs an update", async () => {
    // As the transport gives what a backend refused.
    const refused = (code) => new BackendTransportError("backend_transport_remote_error", { details: { code } });
    const unavailable = await run(["offer"], { answer: refused("team_trial_unavailable") });
    expect(unavailable.exitCode).toBe(2);
    expect(unavailable.err).toContain("Only a release of Dure for macOS");
    const older = await run(["offer"], { answer: refused("backend_operation_unsupported") });
    expect(older.err).toContain("Update Dure");
  });

  it("refuses anything else it is given", async () => {
    await expect(run(["on"])).rejects.toThrow("Usage: dure backend team-trial [offer|withdraw|status] [--json]");
    await expect(run(["offer", "studio"])).rejects.toThrow("Usage:");
  });

  it("is reached from the CLI, and is in neither its help nor the docs", () => {
    const cli = fs.readFileSync(new URL("../cli/dure.mjs", import.meta.url), "utf8");
    expect(cli).toContain("runBackendTeamTrialCommand");
    expect(cli).not.toMatch(/^ {2}dure backend team-trial/m);
    const docs = fs.readdirSync(new URL("../docs/public", import.meta.url), { recursive: true, encoding: "utf8" });
    for (const page of docs.filter((name) => name.endsWith(".mdx"))) {
      expect(fs.readFileSync(new URL(`../docs/public/${page}`, import.meta.url), "utf8")).not.toContain("team-trial");
    }
  });
});
