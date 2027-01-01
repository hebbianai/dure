import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { backendInstallErrorReport } from "../cli/lib/backend-install.mjs";
import { AppControlClientError } from "../cli/lib/app-control-client.mjs";
import {
  addSshBackendProfile,
  backendProfileAddErrorReport,
  formatBackendProfileAddReport,
  lookupAppSshHost,
  pinAppSshHostKeys,
  repinSshBackendProfile,
} from "../cli/lib/backend-profile-add.mjs";
import {
  BACKEND_PROFILES_KIND,
  BACKEND_SETUP_GUIDE,
  backendProfilesErrorReport,
  loadBackendProfiles,
  selectBackendProfile,
} from "../cli/lib/backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "../cli/lib/backend-ssh-references.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const GENERATION = "local-v1-0123456789abcdef0123456789abcdef";
const SOCKET_PATH = "/home/dure/.dure/backend/control-plane.sock";
const CAPABILITIES = [
  "backend.transport.ssh_gateway",
  "projects.list",
  "sessions.list",
];
const KNOWN_HOST = "vm.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIfixture";
const TRUSTED_KEY = {
  keyType: "ssh-ed25519",
  blob: "AAAAC3NzaC1lZDI1NTE5AAAAIfixture",
  fingerprint: `SHA256:${"f".repeat(43)}`,
};
const HOST = {
  id: "host-vm1",
  name: "VM",
  host: "vm.example.test",
  port: 22,
  user: "dure",
  auth: "auto",
};
// What the app answers for the Host: the keys it trusts for it.
const HOST_ANSWER = { ok: true, host: HOST, trust: { state: "trusted", keys: [TRUSTED_KEY] } };
const REGISTERED = { ...HOST, trust: HOST_ANSWER.trust };

const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function seededHome() {
  const root = mkdtempSync(join(tmpdir(), "dure-profile-add-"));
  roots.push(root);
  writeFileSync(
    join(root, "backend-profiles.json"),
    `${JSON.stringify({
      schemaVersion: 1,
      kind: BACKEND_PROFILES_KIND,
      profiles: [sshBackendProfile({ id: "other", defaultProfile: true })],
    })}\n`,
    { mode: 0o600 },
  );
  return root;
}

function success(text) {
  return { kind: "success", stdout: Buffer.from(text, "utf8") };
}

/** Where a dial's route command reports a refusal: the `--report` word of
 * its ProxyCommand. */
function routeReportOf(argv) {
  const proxy = argv.find((argument) => argument.startsWith("ProxyCommand="));
  return proxy?.match(/--report '([^']+)'$/)?.[1];
}

/** One SSH host: its shell reads a descriptor, its gateway answers a ping.
 * Hmux follows routes; with `routeRefusal`, the route command of a profile
 * that follows an alias refuses every dial and reports it. `shell` answers in
 * place of the shell when given. */
function remoteHost({
  descriptor = {
    backendId: "dure-local",
    generation: GENERATION,
    socketPath: SOCKET_PATH,
  },
  answers = true,
  routeRefusal,
  shell,
} = {}) {
  const calls = [];
  const sshExchange = async (argv, input) => {
    calls.push(argv);
    if (argv[1] === "capabilities") {
      return success(JSON.stringify({ schemaVersion: 2, capabilities: ["ssh_route_stdio_v1"] }));
    }
    const report = routeReportOf(argv);
    if (routeRefusal && report) {
      writeFileSync(report, JSON.stringify({ schemaVersion: 1, ...routeRefusal }), {
        mode: 0o600,
        flag: "wx",
      });
      return { kind: "nonzero", code: 255, stdout: Buffer.alloc(0) };
    }
    if (argv.at(-1) === "/bin/sh -s") {
      if (shell) return shell;
      return success(descriptor === null ? "absent\n" : JSON.stringify(descriptor));
    }
    if (!answers) return { kind: "exit", stdout: Buffer.alloc(0) };
    const request = JSON.parse(input.toString("utf8"));
    return success(
      JSON.stringify({
        schemaVersion: 1,
        apiVersion: "dure.backend-transport/v1",
        kind: "dure.backend.response",
        requestId: request.requestId,
        backend: {
          id: "dure-local",
          generation: GENERATION,
          protocol: { major: 1, minor: 0 },
          capabilities: CAPABILITIES,
          observedAtMs: Date.now(),
        },
        result: { schemaVersion: 1, status: "ready" },
      }),
    );
  };
  return { calls, sshExchange };
}

function dependencies(root, remote, overrides = {}) {
  const environment = { DURE_HOME: root };
  return {
    environment,
    loadCatalog: async () => loadBackendProfiles({ environment }),
    lookupHost: async () => REGISTERED,
    // An app before profile_pins_v1: this CLI writes the copy (#2231's path).
    pinHostKeys: async () => null,
    sshExchange: remote.sshExchange,
    ...overrides,
  };
}

function snapshot(root) {
  return {
    entries: readdirSync(root).sort(),
    catalog: readFileSync(join(root, "backend-profiles.json"), "utf8"),
  };
}

async function refusal(promise) {
  try {
    await promise;
  } catch (error) {
    return error;
  }
  throw new Error("expected the command to refuse");
}

function runCli(args, environment) {
  // A disposable HOME as well as DURE_HOME: never reach a live app or backend.
  return spawnSync(process.execPath, [cliPath, ...args], {
    encoding: "utf8",
    env: {
      ...process.env,
      HOME: environment.DURE_HOME,
      DURE_BACKEND_PROFILE: "",
      // An agent's own home would come before DURE_HOME.
      DURE_ORCHESTRATION_HOME: "",
      ...environment,
    },
    timeout: 30_000,
  });
}

describe("dure profiles add", () => {
  it("reports a host with no Dure backend and leaves nothing behind", async () => {
    const root = seededHome();
    const before = snapshot(root);
    const remote = remoteHost({ descriptor: null });

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_no_backend");
    expect(error.message).toContain("no Dure backend answered");
    expect(error.message).toContain("nothing was installed or written");
    expect(remote.calls).toHaveLength(1);
    expect(snapshot(root)).toEqual(before);
  });

  it("says how to start a backend on the host, after why it stopped", async () => {
    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(seededHome(), remoteHost({ descriptor: null })),
      ),
    );

    const detail = error.message.indexOf("no backend descriptor on the host");
    const nextStep = error.message.indexOf("dure backend install");
    expect(detail).toBeGreaterThan(0);
    expect(nextStep).toBeGreaterThan(detail);
    expect(error.message).toContain("dure backend activate");
    expect(error.message).toContain("dure version --json");
    expect(error.message.endsWith(BACKEND_SETUP_GUIDE)).toBe(true);
  });

  it("reports a backend that left a descriptor but does not answer", async () => {
    const root = seededHome();
    const before = snapshot(root);

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost({ answers: false })),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_no_backend");
    expect(snapshot(root)).toEqual(before);
  });

  it("writes a pinned profile that dure profiles show reads back", async () => {
    const root = seededHome();
    const remote = remoteHost();

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remote),
    );

    const expected = {
      id: "vm-1",
      default: false,
      transport: {
        kind: "ssh",
        host: "vm.example.test",
        port: 22,
        user: "dure",
        endpoint: { kind: "unix_socket" },
        batchMode: true,
        strictHostKeyChecking: "yes",
        connectTimeoutMs: 5_000,
      },
      auth: { kind: "ssh_agent", referenceKind: null },
      trust: { kind: "known_hosts", referenceKind: "known_hosts_file" },
      expected: {
        backendId: "dure-local",
        generation: GENERATION,
        protocol: {
          minimum: { major: 1, minor: 0 },
          maximum: { major: 1, minor: 0 },
        },
        capabilities: CAPABILITIES,
      },
      deadlineMs: 185_000,
    };
    expect(report).toMatchObject({
      kind: "dure.backend_profiles.add",
      hostId: HOST.id,
      hostLinked: true,
      replaced: false,
      profile: expected,
    });

    const shown = runCli(["profiles", "show", "vm-1", "--json"], {
      DURE_HOME: root,
    });
    expect(shown.status).toBe(0);
    expect(JSON.parse(shown.stdout).profile).toEqual({ ...report.profile, hostKeysPinned: true });

    const written = loadBackendProfiles({ environment: { DURE_HOME: root } }).profiles.find(
      (profile) => profile.id === "vm-1",
    );
    expect(written.transport.endpoint).toEqual({
      kind: "unix_socket",
      path: SOCKET_PATH,
    });
    expect(statSync(join(root, "backend-profiles.json")).mode & 0o077).toBe(0);
    expect(statSync(join(root, "backend-ssh-references.json")).mode & 0o077).toBe(0);
    const material = resolveBackendSshReferencesFromEnvironment(
      {
        auth: { kind: "ssh_agent" },
        profileId: "vm-1",
        trust: {
          kind: "known_hosts",
          reference: "known-hosts-profile:vm-1",
        },
      },
      { DURE_HOME: root },
    ).pin();
    try {
      expect(readFileSync(material.knownHostsFile, "utf8")).toBe(`${KNOWN_HOST}\n`);
    } finally {
      material.dispose();
    }
    expect(readdirSync(root).filter((name) => name.includes(".tmp"))).toEqual([]);
    expect(readdirSync(root).filter((name) => name.includes("probe"))).toEqual([]);
  });

  it("connects with the host's registered key file", async () => {
    const root = seededHome();
    const keyPath = join(root, "id_vm");
    writeFileSync(keyPath, "private key fixture\n", { mode: 0o600 });
    chmodSync(keyPath, 0o600);
    const remote = remoteHost();

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remote, {
        lookupHost: async () => ({ ...REGISTERED, auth: "key", keyPath }),
      }),
    );

    expect(report.profile.auth).toEqual({
      kind: "identity_file",
      referenceKind: "private_key_file",
    });
    const catalog = JSON.parse(
      readFileSync(join(root, "backend-ssh-references.json"), "utf8"),
    );
    expect(catalog.references).toContainEqual({
      reference: "credential-profile:vm-1",
      kind: "identity_file",
      path: keyPath,
    });
    expect(remote.calls[0].join(" ")).toContain("IdentitiesOnly=yes");
  });

  it.each([
    ["unknown", "backend_profiles_add_host_key_unknown"],
    ["revoked", "backend_profiles_add_host_key_unknown"],
    ["certificateAuthority", "backend_profiles_add_host_key_certified_only"],
  ])("refuses a host the app trusts no key for (%s), before connecting", async (reason, code) => {
    const root = seededHome();
    const before = snapshot(root);
    const remote = remoteHost();
    const advice =
      "vm.example.test has no enrolled known_hosts key. Connect once with " +
      "`ssh -- vm.example.test`, check and accept its host key, then try again.";
    const trust = {
      state: "untrusted",
      advice,
      refusal: { name: "vm.example.test", jumpHost: false, reason },
    };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, { lookupHost: async () => ({ ...HOST, trust }) }),
      ),
    );

    expect(error.code).toBe(code);
    expect(error.message).toContain(advice);
    expect(remote.calls).toHaveLength(0);
    expect(snapshot(root)).toEqual(before);
  });

  it("refuses a password host, which the batch SSH transport cannot use", async () => {
    const root = seededHome();
    const remote = remoteHost();

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, {
          lookupHost: async () => ({ ...REGISTERED, auth: "password" }),
        }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_password_auth");
    expect(remote.calls).toHaveLength(0);
  });

  it("does not take over a profile ID that points somewhere else", async () => {
    const root = seededHome();
    const before = snapshot(root);
    const remote = remoteHost();

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "other", hostId: HOST.id },
        dependencies(root, remote),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_profile_exists");
    expect(error.message).toBe("that backend profile ID already points to a different destination. "
      + "Add it under another ID, or first take the old profile out with `dure profiles remove` and that ID, "
      + "which also drops the consents given for it");
    expect(remote.calls).toHaveLength(0);
    expect(snapshot(root)).toEqual(before);
  });

  it("refreshes the pin when the same host is added again", async () => {
    const root = seededHome();
    const deps = dependencies(root, remoteHost());
    await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, deps);

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      deps,
    );

    expect(report.replaced).toBe(true);
    const profiles = loadBackendProfiles({ environment: { DURE_HOME: root } }).profiles;
    expect(profiles.map((profile) => profile.id)).toEqual(["other", "vm-1"]);
    expect(profiles[0].default).toBe(true);
  });

  it("links the profile to the Host it was pinned for, and moves that link to the next one", async () => {
    const root = seededHome();
    const linksOf = () =>
      JSON.parse(readFileSync(join(root, "backend-hosts.json"), "utf8"));
    await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, dependencies(root, remoteHost()));

    expect(linksOf()).toEqual({
      schemaVersion: 1,
      kind: "dure.backend_hosts",
      links: [{ profileId: "vm-1", hostId: HOST.id }],
    });
    expect(statSync(join(root, "backend-hosts.json")).mode & 0o777).toBe(0o600);

    // A Host has one backend: the profile pinned for it last.
    await addSshBackendProfile({ profileId: "vm-2", hostId: HOST.id }, dependencies(root, remoteHost()));
    expect(linksOf().links).toEqual([{ profileId: "vm-2", hostId: HOST.id }]);
    expect(
      loadBackendProfiles({ environment: { DURE_HOME: root } }).profiles.map((profile) => profile.id),
    ).toEqual(["other", "vm-1", "vm-2"]);
  });

  it("adds the profile and says so when its Host's link can't be written", async () => {
    const root = seededHome();
    // A later release's catalog this CLI can't read.
    writeFileSync(
      join(root, "backend-hosts.json"),
      `${JSON.stringify({ schemaVersion: 2, kind: "dure.backend_hosts", links: [] })}\n`,
      { mode: 0o600 },
    );

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remoteHost()),
    );

    expect(report).toMatchObject({ hostLinked: false, profile: { id: "vm-1" } });
    expect(formatBackendProfileAddReport(report).split("\n")[1]).toBe(
      `  not recorded as the backend of SSH host ${HOST.name} (${HOST.id}): it is found by its address`,
    );
    // Removing it finishes too, leaving the link file as it was.
    const removed = runCli(["profiles", "remove", "vm-1", "--json"], { DURE_HOME: root });
    expect(removed.status).toBe(0);
    expect(JSON.parse(removed.stdout).removed).toMatchObject({ profile: true, pinnedKeys: true, hostLink: false });
  });

  it("takes no Host's link away when the profile itself can't be written", async () => {
    const root = seededHome();
    const linksOf = () => JSON.parse(readFileSync(join(root, "backend-hosts.json"), "utf8")).links;
    await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, dependencies(root, remoteHost()));
    // While vm-2 is pinned, someone saves a vm-2 that reaches another host.
    const remote = remoteHost();
    const pinged = () =>
      remote.calls.some((argv) => argv[1] !== "capabilities" && argv.at(-1) !== "/bin/sh -s");
    const catalogPath = join(root, "backend-profiles.json");
    const lookupHost = async () => {
      if (pinged()) {
        const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
        if (!catalog.profiles.some((profile) => profile.id === "vm-2")) {
          catalog.profiles.push(sshBackendProfile({ id: "vm-2", host: "elsewhere.example.test" }));
          writeFileSync(catalogPath, `${JSON.stringify(catalog)}\n`, { mode: 0o600 });
        }
      }
      return REGISTERED;
    };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-2", hostId: HOST.id },
        dependencies(root, remote, { lookupHost }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_profile_exists");
    expect(linksOf()).toEqual([{ profileId: "vm-1", hostId: HOST.id }]);
  });

  it("refuses a Host ID the app never makes before contacting anything", async () => {
    const root = seededHome();
    const before = snapshot(root);
    const remote = remoteHost();
    let asked = false;

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: "host.vm1" },
        dependencies(root, remote, {
          lookupHost: async () => {
            asked = true;
            return REGISTERED;
          },
        }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_host_invalid");
    expect(asked).toBe(false);
    expect(remote.calls).toHaveLength(0);
    expect(snapshot(root)).toEqual(before);
  });

  it("files the keys the app trusts under the address and port the profile dials", async () => {
    const root = seededHome();
    const rsa = { keyType: "ssh-rsa", blob: "AAAAB3NzaC1yc2EAAAADfixture", fingerprint: TRUSTED_KEY.fingerprint };
    // The app looked them up as the Host's connections do, perhaps under its
    // alias's HostKeyAlias; the profile's ssh dials the address with no config.
    const deps = dependencies(root, remoteHost(), {
      lookupHost: async () => ({
        ...HOST,
        host: "VM.Example.test",
        port: 2222,
        trust: { state: "trusted", keys: [TRUSTED_KEY, rsa] },
      }),
    });

    await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, deps);

    expect(readFileSync(join(root, "backend-ssh", "vm-1.known_hosts"), "utf8")).toBe(
      `[vm.example.test]:2222 ssh-ed25519 ${TRUSTED_KEY.blob}\n` +
        `[vm.example.test]:2222 ssh-rsa ${rsa.blob}\n`,
    );
  });

  it("follows the alias a Host's connections follow, and records it beside the profile", async () => {
    const root = seededHome();
    const remote = remoteHost();
    const following = { ...REGISTERED, sshConfigAlias: "vm", followsSshConfig: true };

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remote, { lookupHost: async () => following }),
    );

    // The Host keeps its saved address as the profile's identity, and its
    // keys stay filed under that name.
    expect(report.profile.transport.host).toBe("vm.example.test");
    expect(readFileSync(join(root, "backend-ssh", "vm-1.known_hosts"), "utf8")).toBe(
      `vm.example.test ssh-ed25519 ${TRUSTED_KEY.blob}\n`,
    );
    // Each connection takes the alias's route from Hmux and dials the saved
    // name with the pin.
    const dials = remote.calls.filter((argv) => argv[1] !== "capabilities");
    expect(dials.length).toBeGreaterThan(0);
    for (const dial of dials) {
      const proxy = dial.find((argument) => argument.startsWith("ProxyCommand="));
      expect(proxy).toMatch(/ssh-route-stdio --alias 'vm' --host 'vm\.example\.test' --port 22 /);
      expect(dial.some((argument) => argument.startsWith("HostKeyAlias="))).toBe(false);
      expect(dial[dial.indexOf("--") + 1]).toBe("vm.example.test");
      expect(dial.join(" ")).toContain("-p 22 -l dure");
    }
    expect(JSON.parse(readFileSync(join(root, "backend-ssh-routes.json"), "utf8"))).toEqual({
      schemaVersion: 1,
      kind: "dure.backend_ssh_routes",
      routes: [{ profileId: "vm-1", sshConfigAlias: "vm" }],
    });
    expect(statSync(join(root, "backend-ssh-routes.json")).mode & 0o777).toBe(0o600);
    const references = resolveBackendSshReferencesFromEnvironment(
      {
        auth: { kind: "ssh_agent" },
        profileId: "vm-1",
        trust: { kind: "known_hosts", reference: "known-hosts-profile:vm-1" },
      },
      { DURE_HOME: root },
    );
    expect(references.route).toEqual({ sshConfigAlias: "vm" });

    // Added again from a Host that dials its saved address, it follows none.
    await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remoteHost(), {
        lookupHost: async () => ({ ...following, followsSshConfig: false }),
      }),
    );
    expect(JSON.parse(readFileSync(join(root, "backend-ssh-routes.json"), "utf8")).routes).toEqual([]);
  });

  it("refreshes a saved profile's login with the exact profiles add command from the refusal", async () => {
    const root = seededHome();
    const request = { profileId: "vm-1", hostId: HOST.id };
    await addSshBackendProfile(request, dependencies(root, remoteHost()));
    const rejected = remoteHost({ shell: { kind: "nonzero", code: 255, loginDenied: true } });
    const error = await refusal(repinSshBackendProfile({ profileId: request.profileId }, dependencies(root, rejected)));
    expect(error.code).toBe("backend_profiles_add_ssh_failed");
    expect(error.message).toContain("dure profiles add vm-1 --host host-vm1");
    const keyPath = join(root, "chosen");
    writeFileSync(keyPath, "fixture", { mode: 0o600 });
    const report = await addSshBackendProfile(request, dependencies(root, remoteHost(), {
      lookupHost: async () => ({ ...REGISTERED, auth: "key", keyPath }),
    }));
    expect(report.replaced).toBe(true);
    expect(report.profile.auth.kind).toBe("identity_file");
    expect(JSON.parse(readFileSync(join(root, "backend-ssh-references.json"), "utf8")).references)
      .toContainEqual({ reference: "credential-profile:vm-1", kind: "identity_file", path: keyPath });
    const again = await refusal(repinSshBackendProfile({ profileId: request.profileId }, dependencies(root, rejected)));
    expect(again.message).toContain("dure profiles add vm-1 --host host-vm1");
    expect(again.message).not.toContain(keyPath);
    expect(backendProfilesErrorReport(again).error.login).toEqual({ reason: "keyRejected" });
  });

  it("says that a server shows another key, and how a saved profile takes the new one", async () => {
    const root = seededHome();
    const request = { profileId: "vm-1", hostId: HOST.id };
    const other = remoteHost({ shell: { kind: "nonzero", code: 255, serverKeyRefused: true } });
    const adding = await refusal(addSshBackendProfile(request, dependencies(root, other)));
    expect(backendProfilesErrorReport(adding).error).toMatchObject({ code: "backend_profiles_add_ssh_failed", serverKey: "refused" });
    expect(adding.message).toContain("server's key isn't the one Dure trusts");
    expect(adding.message).toMatch(/run the same command again\.$/);
    await addSshBackendProfile(request, dependencies(root, remoteHost()));
    const saved = await refusal(repinSshBackendProfile({ profileId: request.profileId }, dependencies(root, other)));
    expect(saved.message).toContain("dure profiles add vm-1 --host host-vm1");
    expect(saved.message).not.toContain("network");
  });

  it("gives key advice instead of network advice for a refused login", async () => {
    const remote = remoteHost({ shell: { kind: "nonzero", code: 255, loginDenied: true } });
    const error = await refusal(addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id }, dependencies(seededHome(), remote),
    ));
    expect(error.code).toBe("backend_profiles_add_ssh_failed");
    expect(error.message).toContain("Key file");
    expect(error.message).not.toContain("network");
    expect(error.message).not.toContain("profiles add vm-1");
  });

  it("names where it dialled and how ssh ended when the host can't be reached", async () => {
    const remote = remoteHost({ shell: { kind: "nonzero", code: 255, stdout: Buffer.alloc(0) } });
    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(seededHome(), remote, {
          lookupHost: async () => ({ ...REGISTERED, sshConfigAlias: "vm", followsSshConfig: true }),
        }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_ssh_failed");
    expect(error.message).toBe(
      "could not connect to that SSH host: dure@vm.example.test:22 (via alias vm): " +
        "ssh exited with status 255. Check its key, SSH agent and network, then retry",
    );
  });

  it("reports a route Hmux refused as that, and writes nothing", async () => {
    const root = seededHome();
    const before = snapshot(root);
    const routeRefusal = {
      code: "hmux_ssh_jump_host_untrusted",
      message:
        "the jump host bastion has no enrolled known_hosts key. Connect once with " +
        "`ssh bastion`, check and accept its host key, then try again",
    };
    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost({ routeRefusal }), {
          lookupHost: async () => ({ ...REGISTERED, sshConfigAlias: "vm", followsSshConfig: true }),
        }),
      ),
    );

    for (const report of [backendProfileAddErrorReport(error), backendInstallErrorReport(error)]) {
      expect(report.error).toEqual({
        code: "backend_transport_jump_host_untrusted",
        message:
          "a jump host on the route this backend profile follows isn't trusted yet: " +
          routeRefusal.message,
      });
    }
    expect(snapshot(root)).toEqual(before);
  });

  it("refuses a key file that SSH could not safely use", async () => {
    const root = seededHome();
    const keyPath = join(root, "id_shared");
    writeFileSync(keyPath, "private key fixture\n", { mode: 0o644 });
    chmodSync(keyPath, 0o644);
    const remote = remoteHost();

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, {
          lookupHost: async () => ({ ...REGISTERED, auth: "key", keyPath }),
        }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_key_unavailable");
    expect(remote.calls).toHaveLength(0);
  });

  it("takes --check on no host command: dure backend check checks", () => {
    const root = seededHome();
    const before = snapshot(root);
    for (const args of [
      ["backend", "install", "vm-1", "--host", HOST.id, "--check"],
      ["profiles", "add", "vm-1", "--host", HOST.id, "--check"],
      ["backend", "update", "vm-1", "--check"],
      ["backend", "repin", "vm-1", "--check"],
      ["profiles", "remove", "other", "--check"],
    ]) {
      const result = runCli(args, { DURE_HOME: root });
      expect(result.status, args.join(" ")).not.toBe(0);
      expect(result.stderr, args.join(" ")).toContain("Usage:");
    }
    expect(snapshot(root)).toEqual(before);
    // The check is a command of its own: here it asks the app for the Host,
    // which isn't running.
    const check = runCli(["backend", "check", "vm-1", "--host", HOST.id, "--json"], { DURE_HOME: root });
    expect(check.status).toBe(2);
    expect(JSON.parse(check.stdout).kind).toBe("dure.backend.install.error");
    expect(snapshot(root)).toEqual(before);
  });

  it("explains its usage and where the host ID comes from when --host is missing", () => {
    const root = seededHome();

    const result = runCli(["profiles", "add", "vm-1"], { DURE_HOME: root });

    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("dure profiles add <ID> --host");
    expect(result.stderr).toContain("host.id that dure client host add");
  });

  it("dials and pins nothing more once the app stops trusting the host's key while the backend is checked", async () => {
    const root = seededHome();
    const before = snapshot(root);
    const remote = remoteHost();
    // The person stops trusting the key once the host's descriptor was read.
    const lookupHost = async () =>
      remote.calls.length === 0
        ? REGISTERED
        : { ...HOST, trust: { state: "untrusted", advice: "Dure stopped trusting its key." } };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, { lookupHost }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_host_key_unknown");
    expect(error.message).toContain("Dure stopped trusting its key.");
    // The backend's ping, the next dial, never left this computer.
    expect(remote.calls.map((argv) => argv.at(-1))).toEqual(["/bin/sh -s"]);
    expect(snapshot(root)).toEqual(before);
  });

  it("dials and pins nothing more once the keys the app trusts change while the backend is checked", async () => {
    const root = seededHome();
    const before = snapshot(root);
    const remote = remoteHost();
    const other = { ...TRUSTED_KEY, blob: "AAAAC3NzaC1lZDI1NTE5AAAAIanother" };
    const lookupHost = async () =>
      remote.calls.length === 0 ? REGISTERED : { ...HOST, trust: { state: "trusted", keys: [other] } };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, { lookupHost }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_host_key_changed");
    expect(error.message).toContain("the profile was not added or refreshed");
    expect(error.message).toContain("run the same command again with the same ID and --host");
    expect(remote.calls).toHaveLength(1);
    expect(snapshot(root)).toEqual(before);
  });

  describe("when the app stops trusting the key just as the copy lands", () => {
    const copyOf = (root) => join(root, "backend-ssh", "vm-1.known_hosts");
    const untrusted = { ...HOST, trust: { state: "untrusted", advice: "Dure stopped trusting its key." } };
    /** The app's answers: `REGISTERED` until the profile's copy holds
     * `written`, then `after(copy)`. */
    const withdrawnOnceWritten = (root, written, after) => async () =>
      existsSync(copyOf(root)) && readFileSync(copyOf(root), "utf8") === written
        ? after(copyOf(root))
        : REGISTERED;

    it("takes a new profile's copy away again and writes nothing else", async () => {
      const root = seededHome();
      const before = snapshot(root);

      const error = await refusal(
        addSshBackendProfile(
          { profileId: "vm-1", hostId: HOST.id },
          dependencies(root, remoteHost(), {
            lookupHost: withdrawnOnceWritten(root, `${KNOWN_HOST}\n`, () => untrusted),
          }),
        ),
      );

      expect(error.code).toBe("backend_profiles_add_host_key_unknown");
      expect(existsSync(copyOf(root))).toBe(false);
      expect(readdirSync(join(root, "backend-ssh"))).toEqual([]);
      expect(snapshot(root)).toEqual({ ...before, entries: [...before.entries, "backend-ssh"].sort() });
    });

    it("takes away the copy of a profile it was refreshing, which pins no key until it is added again", async () => {
      const root = seededHome();
      await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, dependencies(root, remoteHost()));
      const before = snapshot(root);
      // The refresh writes the same key over the copy: the app stops trusting
      // it once the new copy (a new file) is in place. The copy from before
      // holds that key too, so it is not put back.
      const pinned = statSync(copyOf(root)).ino;

      const error = await refusal(
        addSshBackendProfile(
          { profileId: "vm-1", hostId: HOST.id },
          dependencies(root, remoteHost(), {
            lookupHost: async () =>
              existsSync(copyOf(root)) && statSync(copyOf(root)).ino !== pinned ? untrusted : REGISTERED,
          }),
        ),
      );

      expect(error.code).toBe("backend_profiles_add_host_key_unknown");
      expect(existsSync(copyOf(root))).toBe(false);
      expect(snapshot(root)).toEqual(before);
      // Added again once the app trusts a key, the profile pins it.
      await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, dependencies(root, remoteHost()));
      expect(readFileSync(copyOf(root), "utf8")).toBe(`${KNOWN_HOST}\n`);
    });

    it("takes the copy away where the app already took the key out of it", async () => {
      const root = seededHome();
      const before = snapshot(root);

      const error = await refusal(
        addSshBackendProfile(
          { profileId: "vm-1", hostId: HOST.id },
          dependencies(root, remoteHost(), {
            // The app's pass after it dropped its own line rewrote the copy
            // before this answer (src-tauri/src/ssh/accepted/profile_pins.rs).
            lookupHost: withdrawnOnceWritten(root, `${KNOWN_HOST}\n`, (copy) => {
              writeFileSync(copy, `# Dure stopped trusting ssh-ed25519 ${TRUSTED_KEY.fingerprint}\n`);
              return untrusted;
            }),
          }),
        ),
      );

      expect(error.code).toBe("backend_profiles_add_host_key_unknown");
      // No copy is left for a profile the catalog doesn't have.
      expect(readdirSync(join(root, "backend-ssh"))).toEqual([]);
      expect(snapshot(root)).toEqual({ ...before, entries: [...before.entries, "backend-ssh"].sort() });
    });
  });

  it("pins a key again over a copy whose key the app took back", async () => {
    const root = seededHome();
    await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, dependencies(root, remoteHost()));
    // What the app leaves when the person stops trusting the key
    // (src-tauri/src/ssh/accepted/profile_pins.rs): a comment in its place.
    const copy = join(root, "backend-ssh", "vm-1.known_hosts");
    writeFileSync(copy, `# Dure stopped trusting ssh-ed25519 ${TRUSTED_KEY.fingerprint}\n`);
    const references = {
      auth: { kind: "ssh_agent" },
      profileId: "vm-1",
      trust: { kind: "known_hosts", reference: "known-hosts-profile:vm-1" },
    };
    // The profile pins no key now, so nothing dials with it (#2232).
    let refused;
    try {
      resolveBackendSshReferencesFromEnvironment(references, { DURE_HOME: root });
    } catch (error) {
      refused = error;
    }
    expect(refused?.code).toBe("backend_transport_host_key_not_pinned");
    expect(refused.message).toContain("dure profiles add vm-1 --host");

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remoteHost()),
    );

    expect(report.replaced).toBe(true);
    expect(readFileSync(copy, "utf8")).toBe(`${KNOWN_HOST}\n`);
  });

  it("rejects an invalid profile ID before contacting anything", async () => {
    const root = seededHome();
    const remote = remoteHost();

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "Not Valid", hostId: HOST.id },
        dependencies(root, remote),
      ),
    );

    expect(error.code).toBe("backend_profiles_profile_id_invalid");
    expect(remote.calls).toHaveLength(0);
  });
});

describe("dure profiles add, where the app pins the keys (#2232)", () => {
  const copyOf = (root) => join(root, "backend-ssh", "vm-1.known_hosts");
  const PINNED = { keyType: TRUSTED_KEY.keyType, fingerprint: TRUSTED_KEY.fingerprint };

  /** The app's side of `/ssh/hosts/pin`: it writes `copy` as the profile's
   * copy, as src-tauri/src/ssh/trust/profile_pin.rs does, and answers. */
  function appPinning(root, { copy = `${KNOWN_HOST}\n`, answer } = {}) {
    const requests = [];
    const pinHostKeys = async (request) => {
      requests.push(request);
      mkdirSync(join(root, "backend-ssh"), { recursive: true, mode: 0o700 });
      writeFileSync(copyOf(root), copy, { mode: 0o600 });
      return answer ?? { changed: true, keys: [PINNED] };
    };
    return { requests, pinHostKeys };
  }

  it("has the app write the copy from the keys it verified the backend with", async () => {
    const root = seededHome();
    const app = appPinning(root);
    const remote = remoteHost();
    let lookups = 0;

    const report = await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remote, {
        pinHostKeys: app.pinHostKeys,
        lookupHost: async () => {
          lookups += 1;
          return REGISTERED;
        },
      }),
    );

    expect(report).toMatchObject({ kind: "dure.backend_profiles.add", replaced: false });
    expect(app.requests).toEqual([
      {
        hostId: HOST.id,
        profileId: "vm-1",
        name: "vm.example.test",
        fingerprints: [TRUSTED_KEY.fingerprint],
      },
    ]);
    // Once to start and once before each dial; none around the pin.
    expect(lookups).toBe(1 + remote.calls.length);
    expect(readFileSync(copyOf(root), "utf8")).toBe(`${KNOWN_HOST}\n`);
    const references = JSON.parse(readFileSync(join(root, "backend-ssh-references.json"), "utf8"));
    expect(references.references).toContainEqual({
      reference: "known-hosts-profile:vm-1",
      kind: "known_hosts_file",
      path: copyOf(root),
    });
  });

  it("writes no copy itself when the app refuses, and says what the profile pins", async () => {
    const root = seededHome();
    const keysChanged = async () => {
      throw new AppControlClientError(
        "ssh_host_keys_changed",
        "The keys Dure trusts for vm.example.test changed since they were read, so nothing was pinned.",
      );
    };
    const before = snapshot(root);

    const added = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost(), { pinHostKeys: keysChanged }),
      ),
    );

    expect(added.code).toBe("backend_profiles_add_host_key_changed");
    expect(added.message).toContain("changed while Dure connected to it: the profile was not added");
    expect(existsSync(copyOf(root))).toBe(false);
    expect(snapshot(root)).toEqual(before);

    // A refresh the app refuses keeps the copy the profile had.
    await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remoteHost(), { pinHostKeys: appPinning(root).pinHostKeys }),
    );
    const pinned = snapshot(root);
    const refreshed = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost(), { pinHostKeys: keysChanged }),
      ),
    );
    expect(refreshed.message).toContain("profile vm-1 still pins 1 host key");
    expect(readFileSync(copyOf(root), "utf8")).toBe(`${KNOWN_HOST}\n`);
    expect(snapshot(root)).toEqual(pinned);

    // Any other refusal keeps the app's own code.
    const removing = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost(), {
          pinHostKeys: async () => {
            throw new AppControlClientError("ssh_host_not_found", "The SSH Host is being removed, so nothing was pinned.");
          },
        }),
      ),
    );
    expect(removing.code).toBe("ssh_host_not_found");
    expect(removing.message).toContain("Profile vm-1 still pins 1 host key.");
  });

  it("says a refresh left pinning nothing when an app before profile_pins_v1 went away mid-pin", async () => {
    const root = seededHome();
    await addSshBackendProfile({ profileId: "vm-1", hostId: HOST.id }, dependencies(root, remoteHost()));
    const pinned = statSync(copyOf(root)).ino;
    // The app quits once this CLI's new copy is in place, so the second ask
    // fails and the copy is taken away (#2231's path).
    const lookupHost = async () => {
      if (existsSync(copyOf(root)) && statSync(copyOf(root)).ino !== pinned) {
        throw new AppControlClientError("client_unavailable", "The Dure app is not running.");
      }
      return REGISTERED;
    };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost(), { lookupHost }),
      ),
    );

    expect(error.code).toBe("client_unavailable");
    expect(existsSync(copyOf(root))).toBe(false);
    expect(error.message).toContain(
      "Profile vm-1 now pins no host key, so it won't connect until it is added again.",
    );
  });

  it("asks through the app's control route, with its token, and the app's refusal there reaches the add", async () => {
    const root = seededHome();
    const requests = [];
    let refuse = false;
    // The app's control server: `/ssh/hosts/pin` answers only its token, and
    // the app writes the copy as src-tauri/src/ssh/trust/profile_pin.rs does.
    const server = createServer((request, response) => {
      let body = "";
      request.on("data", (chunk) => {
        body += chunk;
      });
      request.on("end", () => {
        requests.push({ method: request.method, url: request.url, authorization: request.headers.authorization, body: JSON.parse(body) });
        response.setHeader("content-type", "application/json");
        if (request.headers.authorization !== "Bearer control-token" || request.url !== "/ssh/hosts/pin") {
          response.statusCode = 401;
          response.end(JSON.stringify({ ok: false, error: { code: "unauthorized", message: "no" } }));
          return;
        }
        if (refuse) {
          response.end(JSON.stringify({
            ok: false,
            error: { code: "ssh_host_keys_changed", message: "The keys Dure trusts for vm.example.test changed since they were read, so nothing was pinned." },
          }));
          return;
        }
        mkdirSync(join(root, "backend-ssh"), { recursive: true, mode: 0o700 });
        writeFileSync(copyOf(root), `${KNOWN_HOST}\n`, { mode: 0o600 });
        response.end(JSON.stringify({ ok: true, pin: { changed: true, keys: [PINNED] } }));
      });
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const descriptor = {
      port: server.address().port,
      token: "control-token",
      capabilities: ["ssh_hosts.get_v1"],
      capabilityFeatures: { "ssh_hosts.get_v1": ["trusted_keys_v1", "profile_pins_v1"] },
    };
    const add = () =>
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost(), {
          pinHostKeys: (request) => pinAppSshHostKeys(request, { descriptor }),
        }),
      );
    try {
      const report = await add();
      expect(report).toMatchObject({ kind: "dure.backend_profiles.add", replaced: false });
      expect(requests).toEqual([
        {
          method: "POST",
          url: "/ssh/hosts/pin",
          authorization: "Bearer control-token",
          body: {
            hostId: HOST.id,
            profileId: "vm-1",
            name: "vm.example.test",
            fingerprints: [TRUSTED_KEY.fingerprint],
          },
        },
      ]);
      expect(readFileSync(copyOf(root), "utf8")).toBe(`${KNOWN_HOST}\n`);

      refuse = true;
      const refused = await refusal(add());
      expect(refused.code).toBe("backend_profiles_add_host_key_changed");
      expect(refused.message).toContain("profile vm-1 still pins 1 host key");
      expect(readFileSync(copyOf(root), "utf8")).toBe(`${KNOWN_HOST}\n`);
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
  });

  it("refuses an app that pinned other keys than the ones asked for", async () => {
    const root = seededHome();
    const other = { keyType: "ssh-ed25519", fingerprint: `SHA256:${"o".repeat(43)}` };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remoteHost(), {
          pinHostKeys: appPinning(root, { answer: { changed: true, keys: [other] } }).pinHostKeys,
        }),
      ),
    );

    expect(error.code).toBe("client_response_invalid");
    expect(loadBackendProfiles({ environment: { DURE_HOME: root } }).profiles.map(({ id }) => id)).toEqual([
      "other",
    ]);
  });

  it("does not report a profile added whose key the app stopped trusting just after it pinned it", async () => {
    const root = seededHome();
    const app = appPinning(root);
    const remote = remoteHost();

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, {
          pinHostKeys: async (request) => {
            const answer = await app.pinHostKeys(request);
            // The person stops trusting the key at once: the app takes it out.
            writeFileSync(copyOf(root), `# Dure stopped trusting ssh-ed25519 ${TRUSTED_KEY.fingerprint}\n`);
            return answer;
          },
        }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_host_key_changed");
    expect(error.message).toContain(
      "profile vm-1 now pins no host key, so it won't connect until it is added again",
    );
  });

  it("refuses a CLI whose Dure home isn't the app's, before asking anything, and names both", async () => {
    const root = seededHome();
    const elsewhere = mkdtempSync(join(tmpdir(), "dure-profile-add-elsewhere-"));
    roots.push(elsewhere);
    const remote = remoteHost();
    let asked = false;
    const lookupHost = async () => {
      asked = true;
      return REGISTERED;
    };

    const error = await refusal(
      addSshBackendProfile(
        { profileId: "vm-1", hostId: HOST.id },
        dependencies(root, remote, {
          environment: { DURE_HOME: elsewhere, DURE_ORCHESTRATION_HOME: root },
          lookupHost,
        }),
      ),
    );

    expect(error.code).toBe("backend_profiles_add_home_mismatch");
    expect(error.message).toContain(root);
    expect(error.message).toContain(elsewhere);
    expect(error.message).toContain("DURE_ORCHESTRATION_HOME");
    expect(asked).toBe(false);
    expect(remote.calls).toHaveLength(0);

    // One folder under two names is one folder.
    const linked = join(elsewhere, "linked");
    symlinkSync(root, linked);
    await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remoteHost(), {
        environment: { DURE_HOME: root, DURE_ORCHESTRATION_HOME: linked },
      }),
    );
  });

  it("leaves the pin to this CLI only for an app without profile_pins_v1", async () => {
    const descriptor = (features) => ({
      port: 4242,
      token: "control-token",
      capabilities: ["ssh_hosts.get_v1"],
      capabilityFeatures: { "ssh_hosts.get_v1": features },
    });
    const request = {
      hostId: HOST.id,
      profileId: "vm-1",
      name: "vm.example.test",
      fingerprints: [TRUSTED_KEY.fingerprint],
    };
    const asked = [];
    const fetchImpl = async (url, init) => {
      asked.push({ url, body: JSON.parse(init.body) });
      return new Response(JSON.stringify({ ok: true, pin: { changed: false, keys: [PINNED] } }));
    };

    await expect(
      pinAppSshHostKeys(request, { descriptor: descriptor(["trusted_keys_v1"]), fetchImpl }),
    ).resolves.toBeNull();
    expect(asked).toEqual([]);
    await expect(
      pinAppSshHostKeys(request, {
        descriptor: descriptor(["trusted_keys_v1", "profile_pins_v1"]),
        fetchImpl,
      }),
    ).resolves.toEqual({ changed: false, keys: [PINNED] });
    expect(asked).toEqual([{ url: "http://127.0.0.1:4242/ssh/hosts/pin", body: request }]);

    const unreadable = await refusal(
      pinAppSshHostKeys(request, {
        descriptor: descriptor(["trusted_keys_v1", "profile_pins_v1"]),
        fetchImpl: async () => new Response(JSON.stringify({ ok: true, pin: { keys: [PINNED] } })),
      }),
    );
    expect(unreadable.code).toBe("client_response_invalid");
  });
});

describe("dure profiles remove", () => {
  const environmentOf = (root) => ({ DURE_HOME: root });
  const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));

  /** Profile vm-1, added from a Host with a key file that follows an alias. */
  async function addedProfile(root) {
    const keyPath = join(root, "id_vm");
    writeFileSync(keyPath, "private key fixture\n", { mode: 0o600 });
    await addSshBackendProfile(
      { profileId: "vm-1", hostId: HOST.id },
      dependencies(root, remoteHost(), {
        lookupHost: async () => ({
          ...REGISTERED,
          auth: "key",
          keyPath,
          sshConfigAlias: "vm",
          followsSshConfig: true,
        }),
      }),
    );
    return { keyPath };
  }

  it("takes out the profile, its references, its route and the host keys it pinned", async () => {
    const root = seededHome();
    const { keyPath } = await addedProfile(root);
    const copy = join(root, "backend-ssh", "vm-1.known_hosts");
    expect(existsSync(copy)).toBe(true);

    const result = runCli(["profiles", "remove", "vm-1", "--json"], environmentOf(root));

    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout)).toEqual({
      schemaVersion: 1,
      apiVersion: "dure.backend-profiles/v1",
      kind: "dure.backend_profiles.remove",
      profileId: "vm-1",
      removed: { profile: true, references: true, route: true, hostLink: true, pinnedKeys: true },
    });
    expect(
      loadBackendProfiles({ environment: environmentOf(root) }).profiles.map((profile) => profile.id),
    ).toEqual(["other"]);
    expect(readJson(join(root, "backend-ssh-references.json")).references).toEqual([]);
    expect(readJson(join(root, "backend-ssh-routes.json")).routes).toEqual([]);
    expect(readJson(join(root, "backend-hosts.json")).links).toEqual([]);
    // Recorded, so this computer's backend drops its consents and relays
    // even if it is added again as it was (#2202): before it went and once it
    // was gone, each a file of its own.
    const removals = readdirSync(join(root, "backend-profile-removals.d"));
    expect(removals.length).toBeGreaterThanOrEqual(1);
    for (const name of removals) expect(name).toMatch(/^vm-1-\d+\.json$/);
    expect(existsSync(copy)).toBe(false);
    // The person's key file is theirs: only the reference to it goes.
    expect(readFileSync(keyPath, "utf8")).toBe("private key fixture\n");
    for (const file of [
      "backend-profiles.json",
      "backend-ssh-references.json",
      "backend-ssh-routes.json",
      "backend-hosts.json",
      "backend-profile-removals.d",
    ]) {
      expect(statSync(join(root, file)).mode & 0o077).toBe(0);
    }
    expect(readdirSync(root).filter((name) => name.includes(".tmp"))).toEqual([]);

    const shown = runCli(["profiles", "show", "vm-1", "--json"], environmentOf(root));
    expect(shown.status).toBe(2);
    expect(JSON.parse(shown.stdout).error.code).toBe("backend_profiles_selection_not_found");
  });

  it("removes nothing while its record of removals can't be read, and names the repair", async () => {
    const root = seededHome();
    await addedProfile(root);
    mkdirSync(join(root, "backend-profile-removals.d"), { mode: 0o700 });
    writeFileSync(join(root, "backend-profile-removals.d", "vm-1-1.json"), "{not a record", { mode: 0o600 });
    const before = snapshot(root);

    const refused = runCli(["profiles", "remove", "vm-1", "--json"], environmentOf(root));

    expect(refused.status).not.toBe(0);
    const { error } = JSON.parse(refused.stdout);
    expect(error.code).toBe("backend_profiles_removals_unreadable");
    expect(`${error.message} ${error.nextStep ?? ""}`).toContain("dure profiles messages --reset");
    expect(snapshot(root)).toEqual(before);
  });

  it("says so in a sentence, and refuses a profile it does not have", async () => {
    const root = seededHome();
    await addedProfile(root);

    const removed = runCli(["profiles", "remove", "vm-1"], environmentOf(root));
    expect(removed.status).toBe(0);
    expect(removed.stdout).toBe("Removed backend profile vm-1 and the host keys it pinned\n");

    const before = snapshot(root);
    const again = runCli(["profiles", "remove", "vm-1", "--json"], environmentOf(root));
    expect(again.status).toBe(2);
    expect(JSON.parse(again.stdout).error.code).toBe("backend_profiles_selection_not_found");
    expect(snapshot(root)).toEqual(before);
  });

  it("finishes a removal cut short after the profile went", async () => {
    const root = seededHome();
    await addedProfile(root);
    // Cut short: the profile is out of the catalog, its files are still there.
    const catalog = join(root, "backend-profiles.json");
    const document = readJson(catalog);
    document.profiles = document.profiles.filter((profile) => profile.id !== "vm-1");
    writeFileSync(catalog, `${JSON.stringify(document)}\n`);

    const result = runCli(["profiles", "remove", "vm-1", "--json"], environmentOf(root));

    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout).removed).toEqual({
      profile: false,
      references: true,
      route: true,
      hostLink: true,
      pinnedKeys: true,
    });
    expect(existsSync(join(root, "backend-ssh", "vm-1.known_hosts"))).toBe(false);
    const done = runCli(["profiles", "remove", "vm-1", "--json"], environmentOf(root));
    expect(done.status).toBe(2);
    expect(JSON.parse(done.stdout).error.code).toBe("backend_profiles_selection_not_found");
  });

  it("never deletes a known_hosts file a reference names outside Dure's own copy", () => {
    const root = seededHome();
    const theirs = join(root, "known_hosts");
    writeFileSync(theirs, `${KNOWN_HOST}\n`, { mode: 0o600 });
    writeFileSync(
      join(root, "backend-ssh-references.json"),
      `${JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_ssh_references",
        references: [{ reference: "known-hosts-profile:other", kind: "known_hosts_file", path: theirs }],
      })}\n`,
      { mode: 0o600 },
    );

    const result = runCli(["profiles", "remove", "other", "--json"], environmentOf(root));

    expect(result.status).toBe(0);
    expect(readFileSync(theirs, "utf8")).toBe(`${KNOWN_HOST}\n`);
    expect(readJson(join(root, "backend-ssh-references.json")).references).toEqual([]);
    // It was the only profile: the catalog goes with it, as before any was added.
    expect(existsSync(join(root, "backend-profiles.json"))).toBe(false);
  });

  it("keeps this computer's own backend profile", () => {
    const root = seededHome();
    const catalog = join(root, "backend-profiles.json");
    const document = readJson(catalog);
    document.profiles.push({
      id: "local",
      transport: { kind: "local", endpoint: { kind: "unix_socket", path: join(root, "backend.sock") } },
      auth: { kind: "peer" },
      trust: { kind: "local_peer" },
      expected: {
        backendId: "dure-local",
        generation: GENERATION,
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
        capabilities: [],
      },
    });
    writeFileSync(catalog, `${JSON.stringify(document)}\n`);
    const before = snapshot(root);

    const result = runCli(["profiles", "remove", "local", "--json"], environmentOf(root));

    expect(result.status).toBe(2);
    expect(JSON.parse(result.stdout).error.code).toBe("backend_profiles_remove_not_ssh");
    expect(snapshot(root)).toEqual(before);
  });

  it("names itself in the profiles usage, and takes exactly one ID", () => {
    const root = seededHome();
    expect(runCli(["profiles", "--help"], environmentOf(root)).stdout).toContain(
      "dure profiles remove <ID> [--json]",
    );
    for (const args of [["profiles", "remove"], ["profiles", "remove", "a", "b"]]) {
      const result = runCli(args, environmentOf(root));
      expect(result.status).not.toBe(0);
      expect(result.stderr).toContain("Usage: dure profiles remove <ID> [--json]");
    }
  });
});

describe("dure profiles add from the command line", () => {
  const servers = [];

  afterEach(async () => {
    await Promise.all(
      servers.splice(0).map(
        (server) => new Promise((resolve) => server.close(resolve)),
      ),
    );
  });

  /** A disposable machine: fake app on loopback, stub ssh, the app's trusted keys. */
  async function machine({ descriptor }) {
    const home = mkdtempSync(join(tmpdir(), "dure-profile-add-cli-"));
    roots.push(home);
    const root = join(home, ".dure");
    const bin = join(home, "bin");
    for (const directory of [root, bin, join(home, ".ssh")]) {
      mkdirSync(directory, { recursive: true, mode: 0o700 });
    }
    writeFileSync(
      join(root, "backend-profiles.json"),
      `${JSON.stringify({
        schemaVersion: 1,
        kind: BACKEND_PROFILES_KIND,
        profiles: [sshBackendProfile({ id: "other", defaultProfile: true })],
      })}\n`,
      { mode: 0o600 },
    );
    writeFileSync(
      join(bin, "ssh"),
      `#!/usr/bin/env node
const input = require("node:fs").readFileSync(0, "utf8");
if (process.argv.at(-1) === "/bin/sh -s") {
  process.stdout.write(${JSON.stringify(descriptor)});
  process.exit(0);
}
process.stdout.write(JSON.stringify({
  schemaVersion: 1,
  apiVersion: "dure.backend-transport/v1",
  kind: "dure.backend.response",
  requestId: JSON.parse(input).requestId,
  backend: {
    id: "dure-local",
    generation: ${JSON.stringify(GENERATION)},
    protocol: { major: 1, minor: 0 },
    capabilities: ${JSON.stringify(CAPABILITIES)},
    observedAtMs: Date.now(),
  },
  result: { schemaVersion: 1, status: "ready" },
}));
`,
      { mode: 0o755 },
    );

    const requests = [];
    const server = createServer((incoming, response) => {
      let body = "";
      incoming.setEncoding("utf8");
      incoming.on("data", (chunk) => {
        body += chunk;
      });
      incoming.on("end", () => {
        requests.push({ url: incoming.url, body: JSON.parse(body) });
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify(HOST_ANSWER));
      });
    });
    servers.push(server);
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    writeFileSync(
      join(root, "server.json"),
      JSON.stringify({
        schemaVersion: 1,
        apiVersion: 1,
        packageVersion: "0.1.4",
        buildId: "0.1.4+fixture",
        port: server.address().port,
        token: "client-control-token",
        channel: "stable",
        generation: "client-generation-1",
        capabilities: ["ssh_hosts.get_v1"],
        capabilityFeatures: { "ssh_hosts.get_v1": ["trusted_keys_v1"] },
        processId: 42,
      }),
    );

    const environment = {
      ...process.env,
      HOME: home,
      DURE_HOME: root,
      HMUX_DISCOVERY_ROOT: join(home, "hmux-discovery"),
      PATH: `${bin}${delimiter}${process.env.PATH}`,
    };
    for (const name of [
      "DURE_APP_CHANNEL",
      "HEBBIAN_APP_CHANNEL",
      "DURE_BACKEND_PROFILE",
      "DURE_ORCHESTRATION_HOME",
      "HMUX_SESSION_ID",
      "HMUX_WORKSPACE_ID",
    ]) {
      delete environment[name];
    }
    return { environment, requests, root };
  }

  /** Asynchronous so the fake app can answer while the CLI waits on it. */
  function run(args, environment) {
    return new Promise((resolve) => {
      const child = spawn(process.execPath, [cliPath, ...args], {
        env: environment,
        stdio: ["ignore", "pipe", "pipe"],
      });
      let stdout = "";
      let stderr = "";
      child.stdout.on("data", (chunk) => {
        stdout += chunk;
      });
      child.stderr.on("data", (chunk) => {
        stderr += chunk;
      });
      child.on("close", (code) => resolve({ code, stdout, stderr }));
    });
  }

  it(
    "reads the host from the app, verifies it and leaves a usable profile",
    async () => {
      const { environment, requests, root } = await machine({
        descriptor: JSON.stringify({
          backendId: "dure-local",
          generation: GENERATION,
          socketPath: SOCKET_PATH,
        }),
      });

      const added = await run(
        ["profiles", "add", "vm-1", "--host", HOST.id, "--json"],
        environment,
      );

      expect(added.code).toBe(0);
      expect(JSON.parse(added.stdout)).toMatchObject({
        kind: "dure.backend_profiles.add",
        profile: { id: "vm-1", expected: { generation: GENERATION } },
      });
      // Once to connect, again before each of its four dials (the
      // descriptor, the ping, and the instance and release the pin records),
      // and on each side of the copy's write, so a key the person stopped
      // trusting meanwhile is never used or pinned.
      expect(requests).toEqual(
        Array.from({ length: 7 }, () => ({ url: "/ssh/hosts/get", body: { hostId: HOST.id } })),
      );
      const tested = await run(["profiles", "test", "vm-1", "--json"], environment);
      expect(JSON.parse(tested.stdout)).toMatchObject({
        kind: "dure.backend_profiles.test",
        status: "ready",
      });
      expect(readFileSync(join(root, "backend-ssh", "vm-1.known_hosts"), "utf8")).toContain(
        "vm.example.test ssh-ed25519",
      );
    },
  );

  it(
    "prints why it stopped when the host has no Dure backend",
    async () => {
      const { environment, root } = await machine({ descriptor: "absent\n" });

      const added = await run(["profiles", "add", "vm-1", "--host", HOST.id], environment);

      expect(added.code).toBe(2);
      expect(added.stderr).toContain("backend_profiles_add_no_backend");
      expect(added.stderr).toContain("nothing was installed or written");
      expect(added.stderr).toContain("dure backend activate");
      expect(added.stderr).toContain(BACKEND_SETUP_GUIDE);
      expect(readdirSync(root)).not.toContain("backend-ssh-references.json");
    },
  );
});

describe("finding the commands that set up a server", () => {
  it.each([
    [["profiles", "add"], "dure profiles add <ID> --host <APP_SSH_HOST_ID>"],
    [["backend", "install"], "dure backend install <ID> --host <APP_SSH_HOST_ID>"],
  ])("%j --help says where the host ID comes from and what comes next", (command, usage) => {
    const result = runCli([...command, "--help"], { DURE_HOME: seededHome() });

    expect(result.status).toBe(0);
    expect(result.stdout).toContain(usage);
    expect(result.stdout).toContain(
      "<APP_SSH_HOST_ID> is the host.id that dure client host add <SSH_CONFIG_ALIAS>",
    );
    expect(result.stdout).toContain(
      "sign a provider in on its host: dure accounts add PROVIDER --backend ID (see dure accounts help).",
    );
  });

  it("lists them under one heading in dure --help", () => {
    const result = runCli(["--help"], { DURE_HOME: seededHome() });

    const section = result.stdout
      .split("\n\n")
      .find((block) => block.startsWith("Set up a server over SSH"));
    expect(section).toBeDefined();
    for (const command of [
      "dure client host add <SSH_CONFIG_ALIAS>",
      "dure client host add --hostname HOST --user USER",
      "dure backend install <ID> --host <APP_SSH_HOST_ID>",
      "dure profiles add <ID> --host <APP_SSH_HOST_ID>",
      "dure client project add",
    ]) {
      expect(section).toContain(command);
      expect(result.stdout.split(command)).toHaveLength(2);
    }
  });

  it("says the app keeps the host list when no app is running", () => {
    const result = runCli(["profiles", "add", "vm-1", "--host", HOST.id, "--json"], {
      DURE_HOME: seededHome(),
    });

    expect(result.status).toBe(2);
    const { error } = JSON.parse(result.stdout);
    expect(error.code).toBe("client_unavailable");
    expect(error.message).toContain("Dure keeps SSH hosts in its desktop app");
    expect(error.message).toContain("ask the person to");
    expect(error.message).not.toContain("inspect the original delivery");
  });
});

describe("app SSH host lookup", () => {
  const descriptor = (capabilities, features = ["trusted_keys_v1"]) => ({
    port: 4242,
    token: "control-token",
    capabilities,
    capabilityFeatures: { "ssh_hosts.get_v1": features },
  });
  const answering = (answer) => async () => new Response(JSON.stringify(answer));

  it("needs an app that says which keys it trusts for registered hosts", async () => {
    for (const old of [descriptor([]), descriptor(["ssh_hosts.get_v1"], [])]) {
      const error = await refusal(lookupAppSshHost(HOST.id, { descriptor: old }));

      expect(error.code).toBe("client_capability_missing");
      expect(error.message).toContain("ssh_hosts.get_v1 with trusted_keys_v1");
    }
  });

  it("takes no answer without trust, or with a key it can't file", async () => {
    for (const trust of [
      undefined,
      { state: "trusted", keys: [{ ...TRUSTED_KEY, blob: `${TRUSTED_KEY.blob}\nevil.test ssh-ed25519 AAAA` }] },
      { state: "trusted", keys: [{ ...TRUSTED_KEY, keyType: "ssh-ed25519 x" }] },
      { state: "trusted", keys: [{ blob: TRUSTED_KEY.blob, fingerprint: TRUSTED_KEY.fingerprint }] },
      { state: "untrusted" },
    ]) {
      const error = await refusal(
        lookupAppSshHost(HOST.id, {
          descriptor: descriptor(["ssh_hosts.get_v1"]),
          fetchImpl: answering({ ok: true, host: HOST, trust }),
        }),
      );

      expect(error.code).toBe("client_response_invalid");
    }
  });

  it("takes no alias that ssh can't take as a host name", async () => {
    for (const sshConfigAlias of [undefined, "-oProxyCommand=x", "two words"]) {
      const error = await refusal(
        lookupAppSshHost(HOST.id, {
          descriptor: descriptor(["ssh_hosts.get_v1"]),
          fetchImpl: answering({
            ...HOST_ANSWER,
            host: { ...HOST, sshConfigAlias, followsSshConfig: true },
          }),
        }),
      );

      expect(error.code).toBe("client_response_invalid");
    }
  });

  it("names the command that adds a host the app does not have", async () => {
    const error = await refusal(
      lookupAppSshHost("host-missing", {
        descriptor: descriptor(["ssh_hosts.get_v1"]),
        fetchImpl: async () =>
          new Response(
            JSON.stringify({
              ok: false,
              error: {
                code: "ssh_host_not_found",
                message: "SSH host host-missing is not registered in this app",
              },
            }),
          ),
      }),
    );

    expect(error.code).toBe("ssh_host_not_found");
    expect(error.message).toBe(
      "SSH host host-missing is not registered in this app. Add the server with " +
        "dure client host add <SSH_CONFIG_ALIAS> (or --hostname HOST --user USER) " +
        "and pass the host.id it prints.",
    );
  });

  it("asks the app for exactly that host", async () => {
    const requests = [];
    const host = await lookupAppSshHost(HOST.id, {
      descriptor: descriptor(["ssh_hosts.get_v1"]),
      fetchImpl: async (url, init) => {
        requests.push({ url, body: JSON.parse(init.body) });
        return new Response(JSON.stringify(HOST_ANSWER));
      },
    });

    expect(host).toEqual(REGISTERED);
    expect(requests).toEqual([
      {
        url: "http://127.0.0.1:4242/ssh/hosts/get",
        body: { hostId: HOST.id },
      },
    ]);
  });
});

describe("the next command for an app SSH host", () => {
  const catalog = { profiles: [] };

  function selectionError(explicitId) {
    try {
      selectBackendProfile(catalog, { explicitId, environment: {} });
    } catch (error) {
      return error;
    }
    throw new Error("expected selection to fail");
  }

  it("names the exact command when --backend is an app host ID", () => {
    const error = selectionError("host-ssh-config-6162");

    expect(error.code).toBe("backend_profiles_selection_not_found");
    expect(error.message).toContain(
      "dure profiles add host-ssh-config-6162 --host host-ssh-config-6162",
    );
  });

  it("offers a valid profile ID for a generated host ID", () => {
    const error = selectionError("host-aB_3xY9-");

    expect(error.code).toBe("backend_profiles_selector_invalid");
    expect(error.message).toContain(
      "dure profiles add host-ab_3xy9 --host host-aB_3xY9-",
    );
  });

  it("keeps the plain message for any other unknown profile", () => {
    const error = selectionError("staging");

    expect(error.code).toBe("backend_profiles_selection_not_found");
    expect(error.message).not.toContain("dure profiles add");
  });

  it("prints that command from dure runs list", () => {
    const root = seededHome();

    const result = runCli(["runs", "list", "--backend", "host-vm1"], {
      DURE_HOME: root,
    });

    expect(result.status).not.toBe(0);
    expect(`${result.stdout}${result.stderr}`).toContain(
      "dure profiles add host-vm1 --host host-vm1",
    );
  });
});
