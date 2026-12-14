import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
import { performBackendProfileRequest } from "../cli/lib/backend-transport.mjs";
import { sshConfigAddressOf } from "../cli/lib/ssh-config-address.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

// The cases the app's reader (crates/dure-app/backend-client ssh_route.rs) is
// held to as well.
const shared = JSON.parse(
  readFileSync(
    fileURLToPath(
      new URL("../crates/dure-app/backend-client/testdata/ssh-routes.json", import.meta.url),
    ),
    "utf8",
  ),
);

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

  it("reads the shared ssh -G answers as the app does", () => {
    for (const { name, answer, address } of shared.answers) {
      expect(sshConfigAddressOf(answer), name).toEqual(address);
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

describe("an SSH backend profile that follows its alias", () => {
  const profile = { ...sshBackendProfile({ id: "remote-a", host: "192.0.2.1" }) };
  profile.transport = { ...profile.transport, port: 2222 };
  const material = { knownHostsFile: "/tmp/dure-fixture-known-hosts", dispose() {} };
  const references = (route) => ({ pin: () => material, ...(route ? { route } : {}) });

  /** An ssh that answers `-G` with `answer` (or ends as `lookup` says) and
   * fails or answers every dial. */
  function ssh({
    answer = "hostname 100.64.0.5\nport 2201\n",
    lookup,
    dial = { kind: "nonzero", code: 255 },
  } = {}) {
    const calls = [];
    const options = [];
    const sshExchange = async (argv, _input, exchangeOptions) => {
      calls.push(argv);
      options.push(exchangeOptions);
      if (argv[1] === "-G") {
        if (lookup) return { stdout: Buffer.alloc(0), ...lookup };
        return answer === null
          ? { kind: "nonzero", code: 255, stdout: Buffer.alloc(0) }
          : { kind: "success", stdout: Buffer.from(answer) };
      }
      return { stdout: Buffer.alloc(0), ...dial };
    };
    return { calls, options, sshExchange };
  }

  const request = (route, runner) =>
    performBackendProfileRequest(
      profile,
      { body: {}, operation: "sessions.list" },
      { resolveSshReferences: () => references(route), sshExchange: runner.sshExchange },
    );

  it("dials the address ssh -G gives its alias and checks the key under the saved name", async () => {
    const runner = ssh();
    const error = await rejection(request({ sshConfigAlias: "moved" }, runner));

    expect(runner.calls[0]).toEqual(["ssh", "-G", "--", "moved"]);
    const dial = runner.calls[1];
    expect(dial.slice(0, 3)).toEqual(["ssh", "-F", "/dev/null"]);
    expect(dial).toContain("StrictHostKeyChecking=yes");
    expect(dial).toContain(`UserKnownHostsFile=${material.knownHostsFile}`);
    expect(dial).toContain("HostKeyAlias=[192.0.2.1]:2222");
    expect(dial.join(" ")).toContain("-p 2201 -l dure");
    expect(dial.slice(dial.indexOf("--") + 1, dial.indexOf("--") + 2)).toEqual(["100.64.0.5"]);
    expect(runner.calls).toHaveLength(2);

    // What it dialled and how ssh ended, never ssh's own output.
    expect(error.code).toBe("backend_transport_ssh_failed");
    expect(error.message).toBe(
      "the SSH backend transport failed: dure@100.64.0.5:2201 (via alias moved): " +
        "ssh exited with status 255",
    );
  });

  it("dials its saved address, and asks ssh -G nothing, without an alias", async () => {
    const runner = ssh();
    const error = await rejection(request(undefined, runner));

    expect(runner.calls).toHaveLength(1);
    const [dial] = runner.calls;
    expect(dial.some((argument) => argument.startsWith("HostKeyAlias="))).toBe(false);
    expect(dial.join(" ")).toContain("-p 2222 -l dure");
    expect(dial[dial.indexOf("--") + 1]).toBe("192.0.2.1");
    expect(error.message).toBe(
      "the SSH backend transport failed: dure@192.0.2.1:2222: ssh exited with status 255",
    );
  });

  it("reads the address lines of an answer whose other lines are not UTF-8", async () => {
    const answer = Buffer.concat([
      Buffer.from("setenv GREETING=caf"),
      Buffer.from([0xe9]),
      Buffer.from("\nhostname 100.64.0.5\nport 2201\n"),
    ]);
    const runner = ssh({ answer });
    await rejection(request({ sshConfigAlias: "moved" }, runner));
    expect(runner.calls[1][runner.calls[1].indexOf("--") + 1]).toBe("100.64.0.5");
  });

  it("reports a lookup that ran out of time or was stopped as any request would be", async () => {
    for (const [kind, code] of [
      ["timeout", "backend_transport_timeout"],
      ["aborted", "backend_transport_aborted"],
    ]) {
      const runner = ssh({ lookup: { kind } });
      const error = await rejection(request({ sshConfigAlias: "moved" }, runner));

      expect(error.code).toBe(code);
      expect(runner.calls).toHaveLength(1);
    }
  });

  it("gives the lookup and the connection one deadline between them", async () => {
    const runner = ssh({ dial: { kind: "success" } });
    let clock = 0;
    const now = () => clock;
    const lookUpThenDial = async (argv, input, options) => {
      const result = await runner.sshExchange(argv, input, options);
      if (argv[1] === "-G") clock += 1_500;
      return result;
    };
    await exchangeOverSshProfile(
      profile,
      references({ sshConfigAlias: "moved" }),
      () => ["ssh", "dial"],
      Buffer.alloc(0),
      { deadlineMs: 4_000, now, sshExchange: lookUpThenDial },
    );
    expect(runner.options.map((options) => options.deadlineMs)).toEqual([1_000, 2_500]);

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
        { deadlineMs: 4_000, now, sshExchange: late },
      ),
    );
    expect(error.code).toBe("backend_transport_timeout");
  });

  it("dials nothing when ssh -G names no address for the alias", async () => {
    for (const answer of [null, "hostname -oProxyCommand=x\nport 22\n", "user dure\n"]) {
      const runner = ssh({ answer });
      const error = await rejection(request({ sshConfigAlias: "moved" }, runner));

      expect(error.code).toBe("backend_transport_ssh_route_unresolved");
      expect(error.message).toContain("`ssh -G moved` named no host and port");
      expect(runner.calls).toEqual([["ssh", "-G", "--", "moved"]]);
    }
  });
});
