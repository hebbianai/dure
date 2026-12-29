import {
  chmodSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { profileKnownHostsName } from "../cli/lib/backend-ssh-options.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "../cli/lib/backend-ssh-references.mjs";
import {
  BACKEND_SSH_ROUTES_FILE,
  backendSshRoutesSource,
  parseBackendSshRoutes,
} from "../cli/lib/backend-ssh-routes.mjs";
import { exchangeOverSshProfile } from "../cli/lib/backend-ssh-dial.mjs";
import {
  readRouteRefusal,
  routeProxyCommand,
  routeRefusalCode,
} from "../cli/lib/backend-ssh-route-command.mjs";
import {
  backendTransportErrorReport,
  performBackendProfileRequest,
} from "../cli/lib/backend-transport.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

// The cases the app's reader (crates/dure-app/backend-client ssh_route.rs) is
// held to as well.
const sharedData = (name) =>
  JSON.parse(
    readFileSync(
      fileURLToPath(
        new URL(`../crates/dure-app/backend-client/testdata/${name}`, import.meta.url),
      ),
      "utf8",
    ),
  );
const shared = sharedData("ssh-routes.json");
const routeCommands = sharedData("ssh-route-proxy-commands.json");

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { force: true, recursive: true });
});

function createRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-ssh-routes-"));
  chmodSync(root, 0o700);
  roots.push(root);
  return root;
}

function rejection(promise) {
  return promise.then(
    () => {
      throw new Error("expected a refusal");
    },
    (error) => error,
  );
}

describe("the backend SSH route catalog", () => {
  it("reads and refuses the shared catalogs as the app does", () => {
    expect([...parseBackendSshRoutes(JSON.stringify(shared.accepted))]).toEqual([
      ["remote-a", "build-box"],
      ["remote-b", "build.example.test"],
    ]);
    for (const { name, catalog } of shared.refused) {
      expect(() => parseBackendSshRoutes(JSON.stringify(catalog)), name).toThrow(
        expect.objectContaining({ code: "backend_transport_reference_unavailable" }),
      );
    }
  });

  it("files pinned keys under the shared known_hosts names", () => {
    for (const { host, port, name } of shared.knownHostsNames) {
      expect(profileKnownHostsName(host, port)).toBe(name);
    }
  });

  it("gives a profile's route from the Dure home that holds its references", () => {
    const root = createRoot();
    const knownHosts = join(root, "known-hosts");
    writeFileSync(knownHosts, "fixture\n", { mode: 0o600 });
    writeFileSync(
      join(root, "backend-ssh-references.json"),
      JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_ssh_references",
        references: [
          { reference: "known-hosts-profile:remote-a", kind: "known_hosts_file", path: knownHosts },
          { reference: "known-hosts-profile:remote-b", kind: "known_hosts_file", path: knownHosts },
        ],
      }),
      { mode: 0o600 },
    );
    const resolve = (profileId) =>
      resolveBackendSshReferencesFromEnvironment(
        {
          auth: { kind: "ssh_agent" },
          profileId,
          trust: { kind: "known_hosts", reference: `known-hosts-profile:${profileId}` },
        },
        { DURE_HOME: root },
      );
    expect(resolve("remote-a").route).toBeUndefined();

    writeFileSync(
      join(root, BACKEND_SSH_ROUTES_FILE),
      backendSshRoutesSource(new Map([["remote-a", "build-box"]])),
      { mode: 0o600 },
    );
    expect(resolve("remote-a").route).toEqual({ sshConfigAlias: "build-box" });
    expect(resolve("remote-b").route).toBeUndefined();

    // Another person could have written a readable one: it is never trusted.
    chmodSync(join(root, BACKEND_SSH_ROUTES_FILE), 0o644);
    expect(() => resolve("remote-a")).toThrow(
      expect.objectContaining({ code: "backend_transport_reference_unavailable" }),
    );
  });
});

describe("the route command a profile that follows an alias runs", () => {
  const words = (fields) => ({
    hmux: fields.hmux,
    alias: fields.alias,
    host: fields.host,
    port: fields.port,
    user: fields.user,
    connectTimeoutMs: fields.connectTimeoutMs,
    report: fields.report,
  });

  it("writes and refuses the shared ProxyCommands as the app does", () => {
    for (const fields of routeCommands.commands) {
      expect(routeProxyCommand(words(fields)), fields.name).toBe(fields.proxyCommand);
    }
    for (const fields of routeCommands.refused) {
      expect(() => routeProxyCommand(words(fields)), fields.name).toThrow(
        expect.objectContaining({ code: "backend_transport_ssh_route_unresolved" }),
      );
    }
  });

  it("reads the shared report codes as the app does", () => {
    for (const [code, expected] of Object.entries(routeCommands.reportCodes)) {
      expect(routeRefusalCode(code), code).toBe(expected);
    }
  });

  it("reads the shared reported jump hosts as the app does", () => {
    for (const { name, jumpHost, read } of routeCommands.reportedJumpHosts) {
      const path = join(createRoot(), "route-report.json");
      const message = "the jump host\u001b[31m did not answer";
      writeFileSync(
        path,
        JSON.stringify({ schemaVersion: 1, code: "hmux_ssh_jump_host_failed", message, jumpHost }),
        { mode: 0o600 },
      );
      const refusal = readRouteRefusal(path);
      expect(refusal.details.jumpHost ?? null, name).toEqual(read);
      expect(refusal.message, name).toContain("the jump host[31m did not answer");
      const report = backendTransportErrorReport(refusal);
      expect(report.error.jumpHost ?? null, name).toEqual(read);
    }
  });

  it("reads a report once, owner-only, bounded and never through a link", () => {
    const root = createRoot();
    const report = join(root, "route-report.json");
    const source = JSON.stringify({
      schemaVersion: 1,
      code: "hmux_ssh_jump_host_untrusted",
      message: "the jump host bastion has no enrolled known_hosts key",
    });
    writeFileSync(report, source, { mode: 0o600 });
    const refusal = readRouteRefusal(report);
    expect(refusal.code).toBe("backend_transport_jump_host_untrusted");
    expect(refusal.message).toContain("the jump host bastion");
    expect(refusal.details.routeCode).toBe("hmux_ssh_jump_host_untrusted");

    const link = join(root, "link.json");
    symlinkSync(report, link);
    expect(readRouteRefusal(link)).toBeUndefined();
    const open = join(root, "open.json");
    writeFileSync(open, source, { mode: 0o644 });
    chmodSync(open, 0o644);
    expect(readRouteRefusal(open)).toBeUndefined();
    const long = join(root, "long.json");
    writeFileSync(long, JSON.stringify({ schemaVersion: 1, code: "x", message: "x".repeat(9000) }), {
      mode: 0o600,
    });
    expect(readRouteRefusal(long)).toBeUndefined();
    expect(readRouteRefusal(join(root, "missing.json"))).toBeUndefined();
  });
});

describe("an SSH backend profile that follows its alias", () => {
  const profile = { ...sshBackendProfile({ id: "remote-a", host: "192.0.2.1" }) };
  profile.transport = { ...profile.transport, port: 2222 };
  let hmuxCount = 0;
  /** A Hmux path of its own for each test: what one answered is kept. */
  const freshHmux = () => `/opt/dure-route-fixture-${(hmuxCount += 1)}/hmux`;

  function material(root = "/tmp/dure-fixture-material") {
    return {
      knownHostsFile: join(root, "known_hosts"),
      routeReport: join(root, "route-report.json"),
      dispose() {},
    };
  }

  const references = (route, pinned = material()) => ({
    pin: () => pinned,
    ...(route ? { route } : {}),
  });

  /** A runner that answers Hmux's capability probe with `capabilities` (or
   * ends as `probe` says), and fails or answers every dial. */
  function ssh({
    capabilities = ["pairing_v1", "ssh_route_stdio_v1"],
    probe,
    dial = { kind: "nonzero", code: 255 },
  } = {}) {
    const calls = [];
    const options = [];
    const sshExchange = async (argv, _input, exchangeOptions) => {
      calls.push(argv);
      options.push(exchangeOptions);
      if (argv[1] === "capabilities") {
        if (probe) return { stdout: Buffer.alloc(0), ...probe };
        return {
          kind: "success",
          stdout: Buffer.from(JSON.stringify({ schemaVersion: 2, capabilities })),
        };
      }
      return typeof dial === "function" ? dial(argv) : { stdout: Buffer.alloc(0), ...dial };
    };
    return { calls, options, sshExchange };
  }

  const request = (route, runner, { hmuxCommand = freshHmux(), pinned } = {}) =>
    performBackendProfileRequest(
      profile,
      { body: {}, operation: "sessions.list" },
      {
        hmuxCommand,
        resolveSshReferences: () => references(route, pinned),
        sshExchange: runner.sshExchange,
      },
    );

  it("takes its route from Hmux as its ProxyCommand and checks the key under the saved name", async () => {
    const hmux = freshHmux();
    const runner = ssh();
    const error = await rejection(request({ sshConfigAlias: "moved" }, runner, { hmuxCommand: hmux }));

    expect(runner.calls[0]).toEqual([hmux, "capabilities", "--json"]);
    const dial = runner.calls[1];
    expect(dial.slice(0, 3)).toEqual(["ssh", "-F", "/dev/null"]);
    expect(dial).toContain("StrictHostKeyChecking=yes");
    expect(dial).toContain(`UserKnownHostsFile=${material().knownHostsFile}`);
    expect(dial).toContain(
      `ProxyCommand=${routeProxyCommand({
        hmux,
        alias: "moved",
        host: "192.0.2.1",
        port: 2222,
        user: "dure",
        connectTimeoutMs: profile.transport.connectTimeoutMs,
        report: material().routeReport,
      })}`,
    );
    expect(dial.some((argument) => argument.startsWith("HostKeyAlias="))).toBe(false);
    expect(dial.join(" ")).toContain("-p 2222 -l dure");
    expect(dial[dial.indexOf("--") + 1]).toBe("192.0.2.1");
    // A route gets a second to say where it stopped before ssh gives up.
    const seconds = Math.ceil(profile.transport.connectTimeoutMs / 1_000) + 1;
    expect(dial).toContain(`ConnectTimeout=${seconds}`);
    expect(runner.calls).toHaveLength(2);

    // What it dialled and how ssh ended, never ssh's own output.
    expect(error.code).toBe("backend_transport_ssh_failed");
    expect(error.message).toBe(
      "the SSH backend transport failed: dure@192.0.2.1:2222 (via alias moved): " +
        "ssh exited with status 255",
    );

    // A Hmux that answered is asked once.
    await rejection(request({ sshConfigAlias: "moved" }, runner, { hmuxCommand: hmux }));
    expect(runner.calls.filter((argv) => argv[1] === "capabilities")).toHaveLength(1);
  });

  it("dials its saved address, and asks Hmux nothing, without an alias", async () => {
    const runner = ssh();
    const error = await rejection(request(undefined, runner));

    expect(runner.calls).toHaveLength(1);
    const [dial] = runner.calls;
    expect(dial.some((argument) => argument.startsWith("ProxyCommand="))).toBe(false);
    expect(dial.join(" ")).toContain("-p 2222 -l dure");
    expect(dial[dial.indexOf("--") + 1]).toBe("192.0.2.1");
    expect(error.message).toBe(
      "the SSH backend transport failed: dure@192.0.2.1:2222: ssh exited with status 255",
    );
  });

  it("says why the route refused, from the route command's report", async () => {
    const root = createRoot();
    const pinned = material(root);
    const runner = ssh({
      dial: () => {
        writeFileSync(
          pinned.routeReport,
          JSON.stringify({
            schemaVersion: 1,
            code: "hmux_ssh_alias_lost",
            message: "The SSH config no longer has an address for \u201cmoved\u201d",
          }),
          { mode: 0o600, flag: "wx" },
        );
        return { kind: "nonzero", code: 255, stdout: Buffer.alloc(0) };
      },
    });
    const error = await rejection(request({ sshConfigAlias: "moved" }, runner, { pinned }));

    expect(error.code).toBe("backend_transport_ssh_route_refused");
    expect(error.message).toContain("no longer has an address for \u201cmoved\u201d");
    expect(error.message).toContain("Restore the SSH alias and run dure profiles test ID.");
    expect(error.message).toContain("dure profiles add NEW_ID --host APP_SSH_HOST_ID.");
    expect(error.details.routeCode).toBe("hmux_ssh_alias_lost");
  });

  it("refuses to dial a profile whose Hmux can't follow routes", async () => {
    for (const runner of [ssh({ capabilities: ["pairing_v1"] }), ssh({ probe: { kind: "nonzero", code: 2 } })]) {
      const error = await rejection(request({ sshConfigAlias: "moved" }, runner));

      expect(error.code).toBe("backend_transport_ssh_route_unsupported");
      expect(runner.calls).toHaveLength(1);
    }
  });

  it("reports a probe that ran out of time or was stopped as any request would be, and asks again", async () => {
    for (const [kind, code] of [
      ["timeout", "backend_transport_timeout"],
      ["aborted", "backend_transport_aborted"],
    ]) {
      const hmuxCommand = freshHmux();
      const runner = ssh({ probe: { kind } });
      const error = await rejection(request({ sshConfigAlias: "moved" }, runner, { hmuxCommand }));
      expect(error.code).toBe(code);
      expect(runner.calls).toHaveLength(1);
      // Nothing was learned about that Hmux: it is asked again.
      const answering = ssh();
      await rejection(request({ sshConfigAlias: "moved" }, answering, { hmuxCommand }));
      expect(answering.calls[0]).toEqual([hmuxCommand, "capabilities", "--json"]);
    }
  });

  it("gives the probe and the connection one deadline between them", async () => {
    const runner = ssh({ dial: { kind: "success" } });
    let clock = 0;
    const now = () => clock;
    const probeThenDial = async (argv, input, options) => {
      const result = await runner.sshExchange(argv, input, options);
      if (argv[1] === "capabilities") clock += 1_500;
      return result;
    };
    await exchangeOverSshProfile(
      profile,
      references({ sshConfigAlias: "moved" }),
      () => ["ssh", "dial"],
      Buffer.alloc(0),
      { deadlineMs: 4_000, now, sshExchange: probeThenDial, hmuxCommand: freshHmux() },
    );
    expect(runner.options.map((options) => options.deadlineMs)).toEqual([2_500, 2_500]);

    clock = 0;
    const late = async (argv, input, options) => {
      clock += 4_000;
      return runner.sshExchange(argv, input, options);
    };
    const error = await rejection(
      exchangeOverSshProfile(
        profile,
        references({ sshConfigAlias: "moved" }),
        () => ["ssh", "dial"],
        Buffer.alloc(0),
        { deadlineMs: 4_000, now, sshExchange: late, hmuxCommand: freshHmux() },
      ),
    );
    expect(error.code).toBe("backend_transport_timeout");
  });
});
