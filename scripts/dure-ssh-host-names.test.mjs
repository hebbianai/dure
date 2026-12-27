import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { parseBackendProfiles, sshHostForBackendProfile } from "../cli/lib/backend-profiles.mjs";
import {
  formatAppSshHostLabel,
  resolveAppSshHostId,
  selectAppSshHost,
} from "../cli/lib/ssh-host-selection.mjs";

const CLI_PATH = resolve(dirname(fileURLToPath(import.meta.url)), "../cli/dure.mjs");
const roots = [];
const servers = [];

function tempRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-ssh-host-names-"));
  roots.push(root);
  return root;
}

function writeRegistry(controlDir, sshHosts) {
  mkdirSync(controlDir, { recursive: true });
  writeFileSync(
    join(controlDir, "agents.json"),
    JSON.stringify({
      version: 3,
      updatedAt: Date.now(),
      clientPresentation: { schemaVersion: 1, spaces: [] },
      sshHosts,
      agents: [],
      projects: [],
    }),
    "utf8",
  );
}

async function startFixtureApp(handler, { sshHosts = [], capabilities = [], capabilityFeatures = {} } = {}) {
  const root = tempRoot();
  const controlDir = join(root, ".dure");
  mkdirSync(controlDir, { recursive: true });
  writeRegistry(controlDir, sshHosts);

  const requests = [];
  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = chunks.length ? JSON.parse(Buffer.concat(chunks).toString("utf8")) : {};
    requests.push({ method: req.method, url: req.url, body });
    const reply = req.url === "/ping"
      ? { status: 200, body: { ok: true } }
      : handler({ method: req.method, url: req.url, body });
    res.writeHead(reply.status ?? 200, { "content-type": "application/json" });
    res.end(JSON.stringify(reply.body));
  });
  await new Promise((resolveListen) => server.listen(0, "127.0.0.1", resolveListen));
  servers.push(server);
  const { port } = server.address();
  writeFileSync(
    join(controlDir, "server.json"),
    JSON.stringify({
      port,
      token: "fixture-token",
      channel: "stable",
      generation: "gen-1",
      buildId: "build-1",
      capabilities,
      capabilityFeatures,
    }),
    "utf8",
  );
  return {
    root,
    controlDir,
    requests,
    environment: {
      HOME: root,
      DURE_HOME: controlDir,
      DURE_APP_CONTROL_DIR: controlDir,
    },
  };
}

function runCli(args, env) {
  return new Promise((resolveResult) => {
    const child = spawn(process.execPath, [CLI_PATH, ...args], {
      env: { ...process.env, ...env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("close", (code) => resolveResult({ code, stdout, stderr }));
  });
}

afterEach(async () => {
  while (servers.length) {
    const server = servers.pop();
    await new Promise((done) => server.close(done));
  }
  while (roots.length) {
    rmSync(roots.pop(), { recursive: true, force: true });
  }
});

describe("SSH host display name selection (#2690)", () => {
  const hosts = [
    { id: "host-build", name: "Build Box", sshConfigAlias: "build", host: "10.0.0.10", port: 22, user: "dev" },
    { id: "host-gpu", name: "GPU Runner", sshConfigAlias: "gpu-east", host: "10.0.0.20", port: 22, user: "ml" },
  ];

  it("matches exact ID, display name (case/space insensitive), and unique SSH alias", () => {
    expect(selectAppSshHost(hosts, "host-build").host?.id).toBe("host-build");
    expect(selectAppSshHost(hosts, "Build Box").host?.id).toBe("host-build");
    expect(selectAppSshHost(hosts, "  build   box ").host?.id).toBe("host-build");
    expect(selectAppSshHost(hosts, "gpu-east").host?.id).toBe("host-gpu");
    expect(formatAppSshHostLabel(hosts[0])).toBe("Build Box (host-build)");
    expect(formatAppSshHostLabel({ id: "host-1", name: "host-1" })).toBe("host-1");
  });

  it("refuses ambiguous display names and display-name vs alias collisions", () => {
    const dupes = [
      { id: "host-1", name: "Prod", sshConfigAlias: "prod-1" },
      { id: "host-2", name: "prod", sshConfigAlias: "prod-2" },
    ];
    expect(() => resolveAppSshHostId("Prod", { registry: { sshHosts: dupes } })).toThrow(
      /More than one SSH host matches "Prod": Prod \(host-1\), prod \(host-2\)/,
    );

    const collision = [
      { id: "host-1", name: "staging", sshConfigAlias: "box-a" },
      { id: "host-2", name: "QA Box", sshConfigAlias: "staging" },
    ];
    expect(selectAppSshHost(collision, "staging").error).toBe("ambiguous");
  });

  it("passes unknown selectors and local through unchanged", () => {
    expect(resolveAppSshHostId("local", { registry: { sshHosts: hosts }, allowLocal: true })).toBe("local");
    expect(resolveAppSshHostId("host-brand-new", { registry: { sshHosts: hosts } })).toBe("host-brand-new");
    expect(resolveAppSshHostId("Build Box", { registry: { sshHosts: [] } })).toBe("Build Box");
  });

  it("accepts long SSH host IDs (up to 2048 chars) and SSH config aliases (>256 chars)", () => {
    const longId = `host-${"a".repeat(300)}`;
    const longAlias = `alias-${"b".repeat(300)}`;
    const longHosts = [{ id: longId, name: "Long Box", sshConfigAlias: longAlias, host: "10.0.0.30", port: 22, user: "dev" }];
    expect(selectAppSshHost(longHosts, longId).host?.id).toBe(longId);
    expect(resolveAppSshHostId(longAlias, { registry: { sshHosts: longHosts } })).toBe(longId);
  });

  it("reuses profileHostLink/FOLDED_HOST_IDS and destination checks for backend profiles", () => {
    const makeProfile = (id, ssh) => ({
      id,
      default: false,
      transport: {
        kind: "ssh",
        host: "10.0.0.10",
        port: 22,
        user: "dev",
        endpoint: { kind: "unix_socket", path: "/home/dev/.dure/backend/control-plane.sock" },
        batchMode: true,
        strictHostKeyChecking: "yes",
        connectTimeoutMs: 5000,
      },
      auth: { kind: "ssh_agent" },
      trust: { kind: "known_hosts", reference: `known-hosts-profile:${id}` },
      ...(ssh ? { ssh } : {}),
      expected: {
        backendId: "backend-1",
        generation: "gen-1",
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
        capabilities: ["backend.ping"],
      },
      deadlineMs: 10000,
    });
    const catalog = parseBackendProfiles(
      JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_profiles",
        profiles: [
          makeProfile("folded-owner", { knownHostsFile: "/tmp/kh-owner", hostId: "host-build" }),
          makeProfile("legacy-stale"),
          makeProfile("folded-unlinked", { knownHostsFile: "/tmp/kh-unlinked" }),
        ],
      }),
    );
    const [foldedOwner, legacyStale, foldedUnlinked] = catalog.profiles;
    const staleLinks = new Map([
      ["legacy-stale", { profileId: "legacy-stale", hostId: "host-build" }],
      ["folded-unlinked", { profileId: "folded-unlinked", hostId: "host-build" }],
    ]);
    // Folded owner wins; legacy stale link is invalidated by FOLDED_HOST_IDS;
    // folded unlinked never resurrects backend-hosts.json or steals foldedOwner's host.
    expect(sshHostForBackendProfile(catalog, foldedOwner, hosts, staleLinks)?.id).toBe("host-build");
    expect(sshHostForBackendProfile(catalog, legacyStale, hosts, staleLinks)).toBeUndefined();
    expect(sshHostForBackendProfile(catalog, foldedUnlinked, hosts, staleLinks)).toBeUndefined();
    // Moved host address no longer matches an old profile's link.
    const movedHosts = [{ ...hosts[0], host: "10.0.0.99" }];
    expect(sshHostForBackendProfile(catalog, foldedOwner, movedHosts, staleLinks)).toBeUndefined();
    // Unlinked profile falls back to unique destination match when no other profile claims it.
    const singleCatalog = { profiles: [legacyStale] };
    expect(sshHostForBackendProfile(singleCatalog, legacyStale, hosts)?.id).toBe("host-build");
  });
});

describe("CLI commands read and accept app SSH server display names (#2690)", () => {
  const sshHosts = [
    { id: "host-build", name: "Build Box", sshConfigAlias: "build-alias", host: "10.0.0.10", port: 22, user: "dev", auth: "key", keyPath: null },
    { id: "host-dup-1", name: "Shared Name", sshConfigAlias: null, host: "10.0.0.11", port: 22, user: "dev", auth: "key", keyPath: null },
    { id: "host-dup-2", name: "Shared Name", sshConfigAlias: null, host: "10.0.0.12", port: 22, user: "dev", auth: "key", keyPath: null },
  ];

  it("resolves display names for client host key/ports, project add, pane create, and lists them in client observe", async () => {
    const fp = `SHA256:${"a".repeat(43)}`;
    const app = await startFixtureApp(
      ({ url, body }) => {
        if (url === "/ssh/hosts/key") {
          return { body: { ok: true, host: { id: body.hostId, name: "Build Box" }, trust: { state: "known", keyType: "ssh-ed25519", fingerprint: fp } } };
        }
        if (url === "/ssh/hosts/key/ask") {
          return { body: { ok: true, hostId: body.hostId, ask: null, accepted: [{ name: "10.0.0.10", keyType: "ssh-ed25519", fingerprint: fp, via: "app", at: "2026-12-27T00:00:00Z" }] } };
        }
        if (url === "/ssh/hosts/ports") {
          return { body: { ok: true, host: { id: body.hostId, name: "Build Box" }, ports: [] } };
        }
        if (url === "/project/add") {
          return { body: { ok: true, registration: { hostId: body.hostId, project: { id: "p-1", name: "app", path: body.path } } } };
        }
        if (url === "/hmux/create") {
          return { body: { ok: true, pane: { spaceId: "space-1", panelId: "term:1" } } };
        }
        return { status: 404, body: { ok: false, error: { code: "not_found", message: url } } };
      },
      {
        sshHosts,
        capabilities: ["ssh_hosts.add_v1", "ssh_hosts.get_v1", "project_registration.add_v1", "terminal_pane.create_v1"],
        capabilityFeatures: { "ssh_hosts.add_v1": ["key_v1", "key_wait_v1", "ports_v1"] },
      },
    );

    const observed = await runCli(["client", "observe", "--json"], app.environment);
    expect(observed.code, observed.stderr).toBe(0);
    expect(JSON.parse(observed.stdout).sshHosts).toEqual([
      { id: "host-build", name: "Build Box", sshConfigAlias: "build-alias" },
      { id: "host-dup-1", name: "Shared Name" },
      { id: "host-dup-2", name: "Shared Name" },
    ]);

    const key = await runCli(["client", "host", "key", "Build Box"], app.environment);
    expect(key.code, key.stderr).toBe(0);
    expect(key.stdout).toContain("SSH host Build Box (host-build):");
    expect(app.requests.at(-1)).toMatchObject({ url: "/ssh/hosts/key", body: { hostId: "host-build" } });

    const keyWait = await runCli(["client", "host", "key", "Build Box", "--wait", "--timeout", "0"], app.environment);
    expect(keyWait.code, keyWait.stderr).toBe(0);
    expect(keyWait.stdout).toContain("for SSH host Build Box (host-build):");
    expect(app.requests.at(-1)).toMatchObject({ url: "/ssh/hosts/key/ask", body: { hostId: "host-build" } });

    const ports = await runCli(["client", "host", "ports", "build-alias"], app.environment);
    expect(ports.code, ports.stderr).toBe(0);
    expect(ports.stdout).toContain("Ports on SSH host Build Box (host-build):");
    expect(app.requests.at(-1)).toMatchObject({ url: "/ssh/hosts/ports", body: { hostId: "host-build" } });

    const pane = await runCli(["client", "pane", "create", "--host", "Build Box", "--json"], app.environment);
    expect(pane.code, pane.stderr).toBe(0);
    expect(app.requests.at(-1)).toMatchObject({ url: "/hmux/create", body: { hostId: "host-build" } });

    const project = await runCli(["client", "project", "add", "/srv/app", "--host", "Build Box", "--json"], app.environment);
    expect(project.code, project.stderr).toBe(0);
    expect(app.requests.find((r) => r.url === "/project/add")?.body).toMatchObject({ hostId: "host-build", path: "/srv/app" });

    const ambiguous = await runCli(["client", "host", "ports", "Shared Name", "--json"], app.environment);
    expect(ambiguous.code).toBe(2);
    expect(JSON.parse(ambiguous.stderr).error.code).toBe("invalid_request");
    expect(JSON.parse(ambiguous.stderr).error.message).toContain("More than one SSH host matches");
  });

  it("resolves display names for profiles add --host and refuses ambiguous names before calling the app", async () => {
    const app = await startFixtureApp(
      ({ url, body }) => {
        if (url === "/ssh/hosts/get") {
          return {
            body: {
              ok: true,
              host: { id: body.hostId, name: "Build Box", host: "10.0.0.10", port: 22, user: "dev", auth: "key" },
              trust: { state: "untrusted", advice: "accept host key first" },
            },
          };
        }
        return { status: 404, body: { ok: false, error: { code: "not_found", message: url } } };
      },
      {
        sshHosts,
        capabilities: ["ssh_hosts.get_v1"],
        capabilityFeatures: { "ssh_hosts.get_v1": ["trusted_keys_v1"] },
      },
    );

    // Resolves "Build Box" -> "host-build" before asking /ssh/hosts/get.
    const lookup = await runCli(["profiles", "add", "build-box", "--host", "Build Box", "--json"], app.environment);
    expect(lookup.code).toBe(2);
    expect(app.requests).toEqual([expect.objectContaining({ url: "/ssh/hosts/get", body: { hostId: "host-build" } })]);

    const ambiguous = await runCli(["profiles", "add", "dup", "--host", "Shared Name", "--json"], app.environment);
    expect(ambiguous.code).toBe(2);
    expect(JSON.parse(ambiguous.stdout).error.code).toBe("invalid_request");
    expect(JSON.parse(ambiguous.stdout).error.message).toContain("More than one SSH host matches");
    expect(app.requests).toHaveLength(1);
  });

  it("shows renamed SSH server display names in dure profiles list/show/resolve even when the app is closed", async () => {
    const root = tempRoot();
    const controlDir = join(root, ".dure");
    writeRegistry(controlDir, [
      { id: "host-build", name: "Renamed Build Server", sshConfigAlias: "build", host: "10.0.0.10", port: 22, user: "dev", auth: "key", keyPath: null },
    ]);
    writeFileSync(
      join(controlDir, "backend-profiles.json"),
      JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_profiles",
        profiles: [
          {
            id: "build-prof",
            default: true,
            transport: {
              kind: "ssh",
              host: "10.0.0.10",
              port: 22,
              user: "dev",
              endpoint: { kind: "unix_socket", path: "/home/dev/.dure/backend/control-plane.sock" },
              batchMode: true,
              strictHostKeyChecking: "yes",
              connectTimeoutMs: 5000,
            },
            auth: { kind: "ssh_agent" },
            trust: { kind: "known_hosts", reference: "known-hosts-profile:build-prof" },
            expected: {
              backendId: "backend-1",
              generation: "gen-1",
              protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
              capabilities: ["backend.ping"],
            },
            deadlineMs: 10000,
          },
        ],
      }),
      { mode: 0o600 },
    );
    writeFileSync(
      join(controlDir, "backend-hosts.json"),
      JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_hosts",
        links: [{ profileId: "build-prof", hostId: "host-build" }],
      }),
      { mode: 0o600 },
    );
    const env = { HOME: root, DURE_HOME: controlDir, DURE_APP_CONTROL_DIR: controlDir, DURE_CLIENT_ID: "bad client id!" };

    const list = await runCli(["profiles", "list"], env);
    expect(list.code, list.stderr).toBe(0);
    expect(list.stdout).toContain("* build-prof (ssh, Renamed Build Server)");

    const listJson = await runCli(["profiles", "list", "--json"], env);
    expect(JSON.parse(listJson.stdout).profiles[0]).toMatchObject({
      id: "build-prof",
      hostId: "host-build",
      hostName: "Renamed Build Server",
    });

    const show = await runCli(["profiles", "show", "build-prof"], env);
    expect(show.code, show.stderr).toBe(0);
    expect(show.stdout).toContain("  ssh host: Renamed Build Server (host-build)");
  });
});
