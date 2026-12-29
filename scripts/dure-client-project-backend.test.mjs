import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 } from "../cli/lib/backend-capabilities.mjs";
import { parseBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { BACKEND_TRANSPORT_API_VERSION, performBackendProfileRequest } from "../cli/lib/backend-transport.mjs";
import { clientProjectBackendGuidance, formatClientProjectBackendGuidance } from "../cli/lib/client-project-backend.mjs";
import { localEndpoint } from "./lib/dure-cli-local-backend-fixture.mjs";

/** The guidance with no Host links unless a test gives some, so nothing
 * reads the Dure home of whoever runs the tests. */
const guidance = (registration, options) =>
  clientProjectBackendGuidance(registration, { loadLinks: () => new Map(), ...options });
const registration = { hostId: "local", project: { id: "proj-AppID", path: "/work/operations", kind: "local" } };
const local = { id: "local", transport: { kind: "local" } };
const loadProfiles = () => ({ profiles: [local, { id: "remote", default: true, transport: { kind: "ssh" } }] });

describe("client project backend guidance", () => {
  it("returns the canonical backend identity without selecting the environment's remote default", async () => {
    const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, project: { id: "operations" }, root: "/work/operations" } }));
    const result = await guidance(registration, { environment: { DURE_BACKEND_PROFILE: "remote" }, loadProfiles, requestBackend });
    expect(result).toEqual({ state: "registered", backendProfileId: "local", executionHost: "local", projectId: "operations", root: "/work/operations", registration: "existing", scheduleArguments: ["--project", "operations", "--backend", "local"] });
    expect(requestBackend).toHaveBeenCalledExactlyOnceWith(local, { operation: "projects.resolve", requiredCapabilities: ["projects.resolve"], body: { schemaVersion: 1, path: registration.project.path } }, { deadlineMs: 2500, resolveSshReferences: expect.any(Function) });
    expect(formatClientProjectBackendGuidance(result)).toContain("--project operations --backend local");
  });

  it("returns a shell-quoted registration command for an unregistered folder", async () => {
    const result = await guidance({ ...registration, project: { ...registration.project, path: "/work/O'Brien $(touch bad)" } }, {
      loadProfiles, requestBackend: async () => ({ result: { schemaVersion: 1, project: null, root: null } }),
    });
    expect(result.state).toBe("unregistered");
    expect(result.registration).toBe("not_requested");
    expect(formatClientProjectBackendGuidance(result)).toContain("--register-backend");
    expect(result.registerCommand).toMatch(/^dure projects register project-[a-f0-9]{12} --path /);
    expect(result.registerCommand).toContain("'/work/O'\\''Brien $(touch bad)' --backend local");
    expect(result.registerCommand).not.toContain("proj-AppID");
  });

  it("keeps app success and honest guidance when a backend is unavailable or old", async () => {
    const result = await guidance(registration, { loadProfiles, requestBackend: async () => { throw Object.assign(new Error(), { code: "backend_transport_capability_missing" }); } });
    expect(result).toMatchObject({ state: "unavailable", reason: "backend_transport_capability_missing" });
    expect(formatClientProjectBackendGuidance(result)).toContain("could not be checked");
    expect(result.registerCommand).toContain("--backend local");
  });

  it("does not mistake an app SSH host ID for a backend profile or query the local folder", async () => {
    const requestBackend = vi.fn();
    const result = await guidance({ ...registration, hostId: "ssh-AppID", project: { ...registration.project, kind: "ssh" } }, { loadProfiles, requestBackend });
    expect(requestBackend).not.toHaveBeenCalled();
    expect(result).toMatchObject({ executionHost: "ssh-AppID", reason: "run_registration_on_owning_ssh_host" });
    expect(formatClientProjectBackendGuidance(result)).toContain("On SSH host ssh-AppID");
    expect(result.registerCommand).not.toContain("ssh-AppID");
  });

  it("prints the exact command that creates a backend profile for the SSH host", async () => {
    const result = await guidance({ ...registration, hostId: "ssh-AppID", project: { ...registration.project, kind: "ssh" } }, { loadProfiles, requestBackend: vi.fn() });
    expect(result.profileAddCommand).toBe("dure profiles add ssh-appid --host ssh-AppID");
    expect(formatClientProjectBackendGuidance(result)).toContain("dure profiles add ssh-appid --host ssh-AppID");
  });

  describe("an SSH folder with a backend profile that reaches its host", () => {
    const sshRegistration = { hostId: "ssh-AppID", project: { id: "proj-AppID", path: "/srv/operations", kind: "ssh" } };
    const appHost = { id: "ssh-AppID", name: "Build box", host: "build.example.test", port: 2222, user: "dure", auth: "key" };
    const buildbox = { id: "buildbox", transport: { kind: "ssh", host: "build.example.test", port: 2222, user: "dure" } };
    const sshProfiles = () => ({ profiles: [
      local,
      { id: "remote", default: true, transport: { kind: "ssh", host: "build.example.test", port: 22, user: "dure" } },
      buildbox,
    ] });
    const lookupHost = vi.fn(async () => appHost);

    it("reads the backend project through that profile from here", async () => {
      const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, project: { id: "operations" }, root: "/srv/operations" } }));
      const result = await guidance(sshRegistration, { loadProfiles: sshProfiles, lookupHost, requestBackend });
      expect(lookupHost).toHaveBeenCalledWith("ssh-AppID");
      expect(requestBackend).toHaveBeenCalledExactlyOnceWith(buildbox, expect.objectContaining({ operation: "projects.resolve" }), expect.objectContaining({ resolveSshReferences: expect.any(Function) }));
      expect(result).toEqual({
        state: "registered", backendProfileId: "buildbox", executionHost: "local", projectId: "operations", root: "/srv/operations",
        registration: "existing", scheduleArguments: ["--project", "operations", "--backend", "buildbox"],
      });
      expect(formatClientProjectBackendGuidance(result)).toContain("--project operations --backend buildbox");
    });

    it("--register-backend registers the folder on that host's backend", async () => {
      const requests = [];
      const requestBackend = vi.fn(async (_profile, request) => {
        requests.push(request);
        if (request.operation === "projects.register") return { result: { schemaVersion: 1, project: { id: request.body.projectId } } };
        return requests.length > 1
          ? { result: { schemaVersion: 1, project: { id: requests[1].body.projectId }, root: "/srv/operations" } }
          : { result: { schemaVersion: 1, project: null, root: null } };
      });
      const result = await guidance(sshRegistration, { loadProfiles: sshProfiles, lookupHost, requestBackend, registerBackend: true });
      expect(requests.map(({ operation }) => operation)).toEqual(["projects.resolve", "projects.register", "projects.resolve"]);
      expect(requests[1].body).toEqual({ schemaVersion: 1, projectId: expect.stringMatching(/^project-[a-f0-9]{12}$/), displayName: "operations", root: "/srv/operations" });
      expect(requestBackend.mock.calls.every(([profile]) => profile === buildbox)).toBe(true);
      expect(result).toMatchObject({ state: "registered", backendProfileId: "buildbox", executionHost: "local", registration: "created", projectId: requests[1].body.projectId });
      expect(formatClientProjectBackendGuidance(result)).toContain(`Backend project registered: ${requests[1].body.projectId}`);
    });

    it("names that profile in the command to run from here when the registration fails", async () => {
      const requestBackend = async (_profile, request) => {
        if (request.operation === "projects.register") throw Object.assign(new Error(), { code: "backend_transport_timeout" });
        return { result: { schemaVersion: 1, project: null, root: null } };
      };
      const result = await guidance(sshRegistration, { loadProfiles: sshProfiles, lookupHost, requestBackend, registerBackend: true });
      expect(result).toMatchObject({ state: "unregistered", registration: "failed", reason: "backend_transport_timeout", backendProfileId: "buildbox", executionHost: "local" });
      expect(result.registerCommand).toMatch(/^dure projects register project-[a-f0-9]{12} --path '\/srv\/operations' --backend buildbox$/);
      expect(result).not.toHaveProperty("profileAddCommand");
      const text = formatClientProjectBackendGuidance(result);
      expect(text).toContain(`On this host, register the folder for dure run and schedules:\n  ${result.registerCommand}`);
      expect(text).toContain("dure run --project PROJECT --backend buildbox");
      expect(text).not.toContain("--backend local");
    });

    it("uses the profile pinned for the host over others at its address", async () => {
      const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, project: { id: "operations" }, root: "/srv/operations" } }));
      const stale = { id: "old", transport: buildbox.transport };
      const twin = { id: "twin", transport: buildbox.transport };
      const result = await guidance(sshRegistration, {
        loadProfiles: () => ({ profiles: [local, stale, buildbox, twin] }),
        loadLinks: () => new Map([
          ["buildbox", { profileId: "buildbox", hostId: "ssh-AppID" }],
          ["twin", { profileId: "twin", hostId: "ssh-Twin" }],
        ]),
        lookupHost,
        requestBackend,
      });
      expect(result).toMatchObject({ state: "registered", backendProfileId: "buildbox" });
      expect(requestBackend.mock.calls.every(([profile]) => profile === buildbox)).toBe(true);
    });

    it("matches by address when the link file can't be read", async () => {
      const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, project: { id: "operations" }, root: "/srv/operations" } }));
      const root = mkdtempSync(join(tmpdir(), "dure-project-links-"));
      try {
        writeFileSync(join(root, "backend-hosts.json"),
          '{"schemaVersion":2,"kind":"dure.backend_hosts","links":[]}', { mode: 0o600 });
        const result = await clientProjectBackendGuidance(sshRegistration, {
          environment: { DURE_HOME: root },
          loadProfiles: () => ({ profiles: [local, buildbox] }),
          lookupHost,
          requestBackend,
        });
        expect(result).toMatchObject({ state: "registered", backendProfileId: "buildbox" });
      } finally {
        rmSync(root, { recursive: true, force: true });
      }
    });

    it("uses none of several profiles that reach the host, and names them instead of offering another", async () => {
      const requestBackend = vi.fn();
      const stale = { id: "old", transport: buildbox.transport };
      const result = await guidance(sshRegistration, {
        loadProfiles: () => ({ profiles: [local, stale, buildbox] }), lookupHost, requestBackend, registerBackend: true,
      });
      expect(requestBackend).not.toHaveBeenCalled();
      expect(result).toMatchObject({
        state: "unavailable", registration: "failed", reason: "ssh_host_backend_profiles_ambiguous",
        matchingProfileIds: ["old", "buildbox"], backendProfileId: "local", executionHost: "ssh-AppID",
      });
      expect(result).not.toHaveProperty("profileAddCommand");
      expect(result.registerCommand).toMatch(/ --backend local$/);
      const text = formatClientProjectBackendGuidance(result);
      expect(text).toContain("On SSH host ssh-AppID, register the folder");
      expect(text).toContain("Backend profiles old, buildbox all reach this SSH host, so none was used");
      expect(text).not.toContain("dure profiles add");
    });

    it.each([
      ["no profile reaches the host's port", { lookupHost: async () => ({ ...appHost, port: 2200 }) }],
      ["no profile reaches the host's user", { lookupHost: async () => ({ ...appHost, user: "other" }) }],
      ["the app cannot read the host", { lookupHost: async () => { throw Object.assign(new Error(), { code: "client_capability_missing" }); } }],
      ["there is no profile catalog", { loadProfiles: () => { throw Object.assign(new Error(), { code: "backend_profiles_config_missing" }); } }],
    ])("keeps the owning-host guidance when %s", async (_case, dependencies) => {
      const requestBackend = vi.fn();
      const result = await guidance(sshRegistration, { loadProfiles: sshProfiles, lookupHost, requestBackend, registerBackend: true, ...dependencies });
      expect(requestBackend).not.toHaveBeenCalled();
      expect(result).toMatchObject({
        state: "unavailable", registration: "failed", reason: "run_registration_on_owning_ssh_host",
        backendProfileId: "local", executionHost: "ssh-AppID", profileAddCommand: "dure profiles add ssh-appid --host ssh-AppID",
      });
      expect(result.registerCommand).toMatch(/ --backend local$/);
    });
  });

  describe("--register-backend", () => {
    const unregistered = { result: { schemaVersion: 1, project: null, root: null } };
    const suggestedId = /^project-[a-f0-9]{12}$/;

    it("registers an unregistered local folder on the local backend under the path-derived ID, then re-reads it", async () => {
      const requests = [];
      const requestBackend = vi.fn(async (_profile, request) => {
        requests.push(request);
        if (request.operation === "projects.register") {
          return { result: { schemaVersion: 1, project: { id: request.body.projectId, displayName: request.body.displayName, rootId: `root_${"0".repeat(32)}`, repositoryId: `repo_${"0".repeat(32)}` } } };
        }
        return requests.some(({ operation }) => operation === "projects.register")
          ? { result: { schemaVersion: 1, project: { id: requests[1].body.projectId }, root: "/work/operations-canonical" } }
          : unregistered;
      });
      const result = await guidance(registration, { loadProfiles, requestBackend, registerBackend: true, environment: { DURE_BACKEND_PROFILE: "remote" } });
      expect(requests.map(({ operation }) => operation)).toEqual(["projects.resolve", "projects.register", "projects.resolve"]);
      expect(requests[1]).toEqual({
        operation: "projects.register", requiredCapabilities: ["projects.register"],
        body: { schemaVersion: 1, projectId: expect.stringMatching(suggestedId), displayName: "operations", root: "/work/operations" },
      });
      expect(requestBackend.mock.calls.every(([profile]) => profile === local)).toBe(true);
      expect(result).toEqual({
        state: "registered", backendProfileId: "local", executionHost: "local",
        projectId: requests[1].body.projectId, root: "/work/operations-canonical", registration: "created",
        scheduleArguments: ["--project", requests[1].body.projectId, "--backend", "local"],
      });
      expect(formatClientProjectBackendGuidance(result)).toContain(`Backend project registered: ${requests[1].body.projectId}`);
      expect(formatClientProjectBackendGuidance(result)).toContain("dure run and schedules");
    });

    it("prefers the app's project name, falling back to the folder name for a registrable display name", async () => {
      const seen = [];
      const requestBackend = async (_profile, request) => {
        if (request.operation === "projects.register") {
          seen.push(request.body.displayName);
          return { result: { schemaVersion: 1, project: { id: request.body.projectId } } };
        }
        return unregistered;
      };
      await guidance({ ...registration, project: { ...registration.project, name: "  Operations Desk  " } }, { loadProfiles, requestBackend, registerBackend: true });
      await guidance({ ...registration, project: { ...registration.project, name: "bad\u0007name" } }, { loadProfiles, requestBackend, registerBackend: true });
      await guidance({ ...registration, project: { id: "proj-AppID", path: "/work/operations", kind: "local" } }, { loadProfiles, requestBackend, registerBackend: true });
      expect(seen).toEqual(["Operations Desk", "operations", "operations"]);
    });

    it("writes nothing and reports existing when the folder is already registered", async () => {
      const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, project: { id: "operations" }, root: "/work/operations" } }));
      const result = await guidance(registration, { loadProfiles, requestBackend, registerBackend: true });
      expect(requestBackend).toHaveBeenCalledOnce();
      expect(result).toMatchObject({ state: "registered", projectId: "operations", registration: "existing" });
    });

    it("keeps the app registration honest when the requested backend registration is refused", async () => {
      const requestBackend = async (_profile, request) => {
        if (request.operation === "projects.register") throw Object.assign(new Error(), { code: "backend_transport_capability_missing" });
        return unregistered;
      };
      const result = await guidance(registration, { loadProfiles, requestBackend, registerBackend: true });
      expect(result).toMatchObject({ state: "unregistered", registration: "failed", reason: "backend_transport_capability_missing" });
      expect(result.registerCommand).toContain("--backend local");
      expect(formatClientProjectBackendGuidance(result)).toContain("requested but not performed (backend_transport_capability_missing)");
    });

    it("names the backend's remote refusal code and gives project-root advice when registration is refused for folder permissions (#481)", async () => {
      const { BackendTransportError } = await import("../cli/lib/backend-transport-error.mjs");
      for (const [remoteCode, expectedAdvice] of [
        ["backend_project_root_writable_by_others", process.platform === "win32" ? "choose it in Dure’s main window" : "chmod go-w"],
        ["backend_project_root_unsafe", "directory you own"],
      ]) {
        const requestBackend = async (_profile, request) => {
          if (request.operation === "projects.register") {
            throw new BackendTransportError("backend_transport_remote_error", { details: { code: remoteCode } });
          }
          return unregistered;
        };
        const result = await guidance(registration, { loadProfiles, requestBackend, registerBackend: true });
        expect(result).toMatchObject({
          state: "unregistered",
          registration: "failed",
          reason: remoteCode,
        });
        expect(result.message).toContain(expectedAdvice);
        const formatted = formatClientProjectBackendGuidance(result);
        expect(formatted).toContain(`requested but not performed (${remoteCode})`);
        expect(formatted).toContain(expectedAdvice);
      }

      // Non-root remote refusals also surface their typed remote code without fabricating root advice.
      const conflictBackend = async (_profile, request) => {
        if (request.operation === "projects.register") {
          throw new BackendTransportError("backend_transport_remote_error", { details: { code: "backend_project_id_conflict" } });
        }
        return unregistered;
      };
      const conflict = await guidance(registration, { loadProfiles, requestBackend: conflictBackend, registerBackend: true });
      expect(conflict).toMatchObject({
        state: "unregistered",
        registration: "failed",
        reason: "backend_project_id_conflict",
      });
      expect(conflict.message).toBeUndefined();
    });

    it("still falls back to the sent values when the confirming re-read fails after a successful registration", async () => {
      let registered = false;
      const requestBackend = async (_profile, request) => {
        if (request.operation === "projects.register") { registered = true; return { result: { schemaVersion: 1, project: { id: request.body.projectId } } }; }
        if (registered) throw Object.assign(new Error(), { code: "backend_transport_timeout" });
        return unregistered;
      };
      const result = await guidance(registration, { loadProfiles, requestBackend, registerBackend: true });
      expect(result).toMatchObject({ state: "registered", root: "/work/operations", registration: "created" });
      expect(result.projectId).toMatch(suggestedId);
    });

    it("does not register when there is no usable local backend or the project lives on an SSH host", async () => {
      const requestBackend = vi.fn();
      const ssh = await guidance({ ...registration, hostId: "ssh-AppID" }, { loadProfiles, requestBackend, registerBackend: true });
      expect(requestBackend).not.toHaveBeenCalled();
      expect(ssh).toMatchObject({ state: "unavailable", registration: "failed", reason: "run_registration_on_owning_ssh_host", executionHost: "ssh-AppID" });
      const noProfile = await guidance(registration, {
        loadProfiles: () => { throw Object.assign(new Error(), { code: "backend_profiles_config_unavailable" }); }, requestBackend, registerBackend: true,
      });
      expect(noProfile).toMatchObject({ state: "unavailable", registration: "failed", reason: "backend_profiles_config_unavailable" });
      expect(requestBackend).not.toHaveBeenCalled();
    });

    it("reads projects.resolve and projects.register responses carrying a full advertised capability list", async () => {
      const capabilities = [
        "projects.resolve",
        "projects.register",
        ...Array.from(
          { length: MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 - 2 },
          (_, index) => `agent_runtime.capability_limit_check.long_feature_name_${String(index).padStart(4, "0")}.v1`,
        ),
      ];
      const profile = parseBackendProfiles(JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_profiles",
        profiles: [{
          id: "local",
          default: true,
          transport: { kind: "local", endpoint: localEndpoint(join(tmpdir(), "dure-project-cap-limit.sock")) },
          auth: { kind: "peer" },
          trust: { kind: "local_peer" },
          expected: {
            backendId: "local-backend",
            generation: "generation-local-1",
            protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 3 } },
            capabilities,
          },
          deadlineMs: 2500,
        }],
      })).profiles[0];

      let registeredId = null;
      const operations = [];
      const responseLengths = [];
      const canonicalRoot = "/work/operations-canonical";
      const localExchange = async (_endpoint, input, { maxResponseBytes }) => {
        const request = JSON.parse(input.toString("utf8"));
        operations.push(request.operation);
        let result;
        if (request.operation === "projects.register") {
          registeredId = request.body.projectId;
          result = { schemaVersion: 1, project: { id: registeredId } };
        } else {
          result = registeredId
            ? { schemaVersion: 1, project: { id: registeredId }, root: canonicalRoot }
            : { schemaVersion: 1, project: null, root: null };
        }
        const stdout = Buffer.from(`${JSON.stringify({
          schemaVersion: 1,
          apiVersion: BACKEND_TRANSPORT_API_VERSION,
          kind: "dure.backend.response",
          requestId: request.requestId,
          backend: {
            id: profile.expected.backendId,
            generation: profile.expected.generation,
            protocol: { major: 1, minor: 1 },
            capabilities,
            observedAtMs: 900,
          },
          result,
        })}\n`, "utf8");
        responseLengths.push(stdout.length);
        if (stdout.length > maxResponseBytes) return { kind: "output_limit", stdout: Buffer.alloc(0) };
        return { kind: "success", stdout };
      };

      const result = await guidance(registration, {
        loadProfiles: () => ({ profiles: [profile] }),
        requestBackend: (selected, operation, options) =>
          performBackendProfileRequest(selected, operation, { ...options, localExchange, now: () => 1_000 }),
        registerBackend: true,
      });
      expect(operations).toEqual(["projects.resolve", "projects.register", "projects.resolve"]);
      expect(responseLengths).toHaveLength(3);
      for (const length of responseLengths) expect(length).toBeGreaterThan(16 * 1024);
      expect(result).toMatchObject({
        state: "registered",
        backendProfileId: "local",
        projectId: registeredId,
        root: canonicalRoot,
        registration: "created",
      });
    });
  });
});
