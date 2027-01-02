import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  backendReplacementLimits,
  backendUpdateAdvice,
  backendUpdateStep,
  rememberBackendRelease,
} from "../cli/lib/backend-release-record.mjs";
import {
  backendCapabilityUnsupported,
  backendRequestFailure,
} from "../cli/lib/backend-request-failure.mjs";
import {
  backendTransportErrorReport,
  createBackendTransportRequest,
  parseBackendTransportResponse,
} from "../cli/lib/backend-transport.mjs";
import { BACKEND_COMMANDS } from "../cli/lib/backend-commands-help.mjs";
import { runClaimCommand } from "../cli/lib/claim-command.mjs";
import { formatSubcommandHelp } from "../cli/lib/command-help.mjs";
import { runGoalCommand } from "../cli/lib/goal-command.mjs";
import { runOweCommand } from "../cli/lib/owe-command.mjs";
import { resolveRunParent } from "../cli/lib/run-parent.mjs";
import { runStorageCommand } from "../cli/lib/storage-command.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const CLIENT = JSON.parse(
  readFileSync(new URL("../cli/package.json", import.meta.url), "utf8"),
).version;
// What a person with agents on that host has to know before running it (#2670).
const EFFECT = "its agents keep running, and Chats keep their turn and the commands they started";
const GENERAL = `Update Dure on that host, then run \`dure backend activate\` there (${EFFECT})`;
const GENERATION = `local-v1-${"a".repeat(32)}`;
const roots = [];

afterEach(() => {
  vi.unstubAllEnvs();
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function home() {
  const root = mkdtempSync(join(tmpdir(), "dure-backend-release-record-"));
  roots.push(root);
  return root;
}

const localProfile = (generation = GENERATION) => ({
  id: "local",
  transport: { kind: "local", endpoint: { kind: "unix_socket", path: "/tmp/dure-absent.sock" } },
  expected: {
    backendId: "dure-control-plane",
    generation,
    protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
    capabilities: ["sessions.list"],
  },
  deadlineMs: 1_000,
});

/** This computer's backend, serving from an installed release. */
function runLocalBackend(root, packageVersion, { generation = GENERATION, channel = "stable" } = {}) {
  const version = join(root, "cli", "versions", "recorded");
  mkdirSync(join(version, "bin"), { recursive: true });
  mkdirSync(join(root, "backend"), { recursive: true, mode: 0o700 });
  const executablePath = join(version, "bin", "dure-control-plane");
  writeFileSync(executablePath, "");
  writeFileSync(join(version, "install.json"), JSON.stringify({
    schemaVersion: 3, buildId: "recorded", packageVersion, command: "dure",
    bundle: { app: { schemaVersion: 1, channel } },
  }));
  writeFileSync(join(root, "backend", "control-plane.json"),
    JSON.stringify({ generation, controlPlaneIdentity: { executablePath } }), { mode: 0o600 });
}

const step = (profile, root) =>
  backendUpdateStep(profile, { environment: { DURE_HOME: root }, clientVersion: "0.2.144" });

describe("what a refusal says of the backend's release", () => {
  it("names this computer's older backend and the command that activates the current one", () => {
    const root = home();
    runLocalBackend(root, "0.2.140");
    expect(step(localProfile(), root)).toBe(
      "Backend local runs Dure 0.2.140; this client is 0.2.144. " +
        `Run \`dure backend activate --backend local\` to start the current one (${EFFECT})`,
    );
  });

  it("reads the home the CLI found the backend in, which an agent's shell may override", () => {
    const root = home();
    runLocalBackend(root, "0.2.140");
    const environment = { DURE_HOME: home(), DURE_ORCHESTRATION_HOME: root };
    expect(backendUpdateStep(localProfile(), { environment, clientVersion: "0.2.144" }))
      .toMatch(/^Backend local runs Dure 0\.2\.140;/u);
  });

  it("names what an SSH backend ran when it was pinned, as it may have been updated since", () => {
    const root = home();
    const profile = sshBackendProfile({ id: "vm" });
    const command = `Run \`dure backend update vm\` to update it (${EFFECT}), ` +
      "or `dure backend repin vm` if it was updated since";
    rememberBackendRelease(profile, { state: "reported", version: "0.2.140" }, { DURE_HOME: root });
    expect(step(profile, root)).toBe(
      `Backend vm ran Dure 0.2.140 when this computer pinned it; this client is 0.2.144. ${command}`,
    );
    rememberBackendRelease(profile, { state: "unreported" }, { DURE_HOME: root });
    expect(step(profile, root)).toBe(
      "Backend vm ran a Dure release too old to report its version when this computer pinned it; " +
        `this client is 0.2.144. ${command}`,
    );
  });

  it.each(["0.2.144", "0.2.150"])("offers no command of its own for a backend on %s", (version) => {
    const root = home();
    runLocalBackend(root, version);
    expect(step(localProfile(), root)).toBe(`Backend local runs Dure ${version}; this client is 0.2.144`);
    // A command that words the refusal itself still ends in an instruction.
    expect(backendUpdateAdvice(localProfile(), { environment: { DURE_HOME: root }, clientVersion: "0.2.144" }))
      .toBe(GENERAL);
  });

  it("says nothing it can't read from this computer, and writes nothing", () => {
    const root = home();
    const ssh = sshBackendProfile({ id: "vm" });
    expect(step(localProfile(), root)).toBeNull();
    expect(step(ssh, root)).toBeNull();
    expect(readdirSync(root)).toEqual([]);
    // Another generation's release, and a build that is no release, say
    // nothing of the backend that refused.
    runLocalBackend(root, "0.2.140", { generation: `local-v1-${"b".repeat(32)}` });
    expect(step(localProfile(), root)).toBeNull();
    runLocalBackend(root, "0.2.140", { channel: "dev" });
    expect(step(localProfile(), root)).toBeNull();
    rememberBackendRelease(localProfile(), { state: "reported", version: "0.2.140" }, { DURE_HOME: root });
    expect(step(localProfile(), root)).toBeNull();
    expect(backendUpdateAdvice(localProfile(), { environment: { DURE_HOME: root } }))
      .toBe(GENERAL);
  });
});

describe("the help of a command that replaces a backend", () => {
  it.each(["activate", "install", "update"])("says what dure backend %s does to the agents there", (name) => {
    const help = formatSubcommandHelp(BACKEND_COMMANDS, name);
    expect(help).toContain(EFFECT);
    // And what can still end (#3099).
    expect(help).toContain(
      `${EFFECT}. A Chat that can't be reattached keeps running for up to 15 minutes, then restarts: ` +
        "it loses the commands it started, though a script may run on by itself. A backend older than 0.2.147 ends its Chats' turns and the commands they started when it is replaced.",
    );
  });

  it("names what an older backend ends when it is replaced only for a release before the handover", () => {
    const older = "A backend older than 0.2.147 ends its Chats' turns and the commands they started when it is replaced.";
    expect(backendReplacementLimits("0.2.146")).toContain(older);
    expect(backendReplacementLimits("0.2.147")).not.toContain(older);
    expect(backendReplacementLimits("0.3.4")).toHaveLength(1);
    expect(backendReplacementLimits(null)).toHaveLength(1);
  });

  it("says nothing of it where the backend stays", () => {
    expect(formatSubcommandHelp(BACKEND_COMMANDS, "repin")).not.toContain(EFFECT);
  });
});

describe("a refusal over a capability the backend lacks", () => {
  const ADVICE = `Backend vm ran Dure 0.0.1 when this computer pinned it; this client is ${CLIENT}. ` +
    `Run \`dure backend update vm\` to update it (${EFFECT}), or \`dure backend repin vm\` if it was updated since`;
  const profile = sshBackendProfile({ id: "vm" });

  function olderBackend() {
    const root = home();
    vi.stubEnv("DURE_HOME", root);
    rememberBackendRelease(profile, { state: "reported", version: "0.0.1" }, { DURE_HOME: root });
  }

  function refusal(run) {
    try {
      run();
    } catch (error) {
      return error;
    }
    throw new Error("nothing was refused");
  }

  const answer = (fields, capabilities = profile.expected.capabilities) =>
    parseBackendTransportResponse(Buffer.from(JSON.stringify({
      schemaVersion: 1,
      apiVersion: "dure.backend-transport/v1",
      requestId: "request-1",
      backend: {
        id: profile.expected.backendId, generation: profile.expected.generation,
        protocol: { major: 1, minor: 0 }, capabilities, observedAtMs: 1_000,
      },
      ...fields,
    })), { nowMs: 1_000, profile, requestId: "request-1" });

  const undeclared = () => refusal(() => createBackendTransportRequest(profile, {
    body: {}, operation: "agents.list", requiredCapabilities: ["agents.list"],
  }));
  const refused = (code) => refusal(() => answer({ kind: "dure.backend.error", error: { code, message: code } }));

  it("is reported with the backend's release and the command, whichever side found it missing", () => {
    olderBackend();
    const missing = refusal(() => answer({ kind: "dure.backend.response", result: {} }, ["sessions.list"]));
    for (const error of [undeclared(), missing, refused("backend_operation_unsupported")]) {
      expect(error.message).not.toContain("0.0.1");
      // As a command with no profile in hand reports it, too.
      expect(backendRequestFailure(error).message).toBe(`${error.message}. ${ADVICE}`);
      expect(backendRequestFailure(error, profile)).toEqual({
        ...backendTransportErrorReport(error, profile).error, message: `${error.message}. ${ADVICE}`,
      });
    }
  });

  it("leaves every other refusal, and a backend whose release isn't known, as they were", () => {
    expect(backendRequestFailure(undeclared()).message).toBe(undeclared().message);
    olderBackend();
    expect(backendRequestFailure(refused("backend_busy")).message).toBe("the backend rejected the request");
  });

  it("is named by the commands that word it themselves", async () => {
    olderBackend();
    expect(backendCapabilityUnsupported({ profile }, "agents.pin.v1", "pin an Agent").message)
      .toBe(`The selected backend can't pin an Agent. ${ADVICE}.`);
    expect(() => resolveRunParent({ selector: "session-1", workspaceId: "workspace-1", backend: { profile } }))
      .toThrow(`The selected backend can't record a parent link. ${ADVICE}. Or drop --parent.`);

    const said = async (run, args) => {
      const errors = [];
      await run(args, {
        resolveBackend: async () => ({ profile, transportOptions: {} }),
        output: () => {},
        errorOutput: (text) => errors.push(text),
      });
      return errors.join("\n");
    };
    expect(await said((args, options) => runClaimCommand("claims", args, options), []))
      .toMatch(new RegExp(`^This backend does not support work claims \\(.+\\)\\. ${ADVICE.replace(/[.()]/g, "\\$&")}\\.$`));
    expect(await said((args, options) => runOweCommand("owes", args, options), []))
      .toMatch(new RegExp(`^This backend does not support commitments \\(.+\\)\\. ${ADVICE.replace(/[.()]/g, "\\$&")}\\.$`));
    const printed = [];
    await runGoalCommand(["show", "agent-1"], {
      resolveBackend: async () => ({ profile, transportOptions: {} }), output: (text) => printed.push(text),
    });
    expect(JSON.parse(printed[0]).error.message).toContain(ADVICE);
    expect(await said(runStorageCommand, []))
      .toMatch(new RegExp(`^This backend is too old for this dure storage \\(.+\\)\\. ${ADVICE.replace(/[.()]/g, "\\$&")}\\.$`));
  });
});
