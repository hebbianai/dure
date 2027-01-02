import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  BACKEND_UPDATE_GUIDE,
  backendLoopsDependency,
  backendReleaseCurrency,
  backendReleaseDependency,
  backendReleaseNotice,
  observeBackendRelease,
  parseFailingLoops,
} from "../cli/lib/backend-release.mjs";
import { environmentDoctorLines } from "../cli/lib/environment-doctor-lines.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { withBackendRelease } from "../cli/lib/session-query-collector.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";
import {
  hmuxSession,
  installHmuxStub,
  installRemoteBackendFixture,
  runSessionCli,
} from "./lib/dure-session-test-fixture.mjs";

const CLI = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
// The checkout's own release, as `dure --version` reads it here.
const CLIENT = JSON.parse(
  readFileSync(new URL("../cli/package.json", import.meta.url), "utf8"),
).version;
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function temporaryRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-backend-release-"));
  roots.push(root);
  return root;
}

function answering(result, generation = "remote-generation-1") {
  const calls = [];
  const request = async (_profile, requestOptions) => {
    calls.push(requestOptions);
    if (result instanceof Error) throw result;
    return { backend: { generation }, result };
  };
  return { calls, request };
}

const unsupported = () => new BackendTransportError("backend_transport_remote_error", {
  details: { code: "backend_operation_unsupported" },
});

describe("observeBackendRelease", () => {
  it("asks once per backend generation, without requiring a capability", async () => {
    const environment = { DURE_HOME: temporaryRoot() };
    const profile = sshBackendProfile();
    const first = answering({ schemaVersion: 1, version: "0.2.63" });

    expect(await observeBackendRelease({ profile, environment, request: first.request }))
      .toEqual({ state: "reported", version: "0.2.63" });
    expect(await observeBackendRelease({ profile, environment, request: first.request }))
      .toEqual({ state: "reported", version: "0.2.63" });
    expect(first.calls).toEqual([{ operation: "backend.release", body: { schemaVersion: 1 } }]);

    // A replaced backend has a new generation, so it is asked again.
    const replaced = answering({ schemaVersion: 1, version: "0.2.86" }, "remote-generation-2");
    expect(await observeBackendRelease({
      profile: sshBackendProfile({ generation: "remote-generation-2" }),
      environment,
      request: replaced.request,
    })).toEqual({ state: "reported", version: "0.2.86" });
    expect(replaced.calls).toHaveLength(1);
  });

  it("writes nothing for a read-only check, which still takes what was cached", async () => {
    const home = temporaryRoot();
    const environment = { DURE_HOME: home };
    const profile = sshBackendProfile();
    const backend = answering({ schemaVersion: 1, version: "0.2.63" });

    expect(await observeBackendRelease({ profile, environment, request: backend.request, remember: false }))
      .toEqual({ state: "reported", version: "0.2.63" });
    expect(readdirSync(home)).toEqual([]);
    await observeBackendRelease({ profile, environment, request: backend.request });
    expect(await observeBackendRelease({ profile, environment, request: backend.request, remember: false }))
      .toEqual({ state: "reported", version: "0.2.63" });
    expect(backend.calls).toHaveLength(2);
  });

  it("reads a backend that does not know the operation as one that predates the report", async () => {
    const environment = { DURE_HOME: temporaryRoot() };
    const profile = sshBackendProfile();
    const old = answering(unsupported());

    expect(await observeBackendRelease({ profile, environment, request: old.request }))
      .toEqual({ state: "unreported" });
    expect(await observeBackendRelease({ profile, environment, request: old.request }))
      .toEqual({ state: "unreported" });
    expect(old.calls).toHaveLength(1);
  });

  it.each([
    ["an unreachable backend", new BackendTransportError("backend_transport_unavailable")],
    ["another refusal", new BackendTransportError("backend_transport_remote_error", {
      details: { code: "backend_mutation_authority_unavailable" },
    })],
    ["a malformed answer", { schemaVersion: 1, version: "v0.2.86" }],
    ["an answer with extra fields", { schemaVersion: 1, version: "0.2.86", channel: "beta" }],
  ])("says unknown, and asks again next time, for %s", async (_label, answer) => {
    const environment = { DURE_HOME: temporaryRoot() };
    const profile = sshBackendProfile();
    const backend = answering(answer);

    expect(await observeBackendRelease({ profile, environment, request: backend.request }))
      .toEqual({ state: "unknown" });
    await observeBackendRelease({ profile, environment, request: backend.request });
    expect(backend.calls).toHaveLength(2);
  });

  it("says unknown for an answer from another generation", async () => {
    const backend = answering({ schemaVersion: 1, version: "0.2.86" }, "remote-generation-9");
    expect(await observeBackendRelease({
      profile: sshBackendProfile(),
      environment: { DURE_HOME: temporaryRoot() },
      request: backend.request,
    })).toEqual({ state: "unknown" });
  });
});

describe("backendReleaseCurrency and its notice", () => {
  it.each([
    [{ state: "reported", version: "0.2.63" }, "0.2.86", "older", "0.2.63"],
    [{ state: "reported", version: "0.2.86" }, "0.2.86", "current", "0.2.86"],
    [{ state: "reported", version: "0.2.90" }, "0.2.86", "current", "0.2.90"],
    [{ state: "unreported" }, "0.2.86", "older", null],
    [{ state: "unknown" }, "0.2.86", "unknown", null],
    [{ state: "reported", version: "0.2.63" }, "unknown", "unknown", null],
  ])("%j against client %s is %s", (observation, client, state, version) => {
    expect(backendReleaseCurrency(observation, client)).toMatchObject({ state, version });
  });

  it("names both releases and links the update steps, only for an older backend", () => {
    expect(backendReleaseNotice("aiq", backendReleaseCurrency(
      { state: "reported", version: "0.2.63" }, "0.2.86",
    ))).toBe(`Backend aiq runs Dure 0.2.63; this client is 0.2.86. Update it: ${BACKEND_UPDATE_GUIDE}`);
    expect(backendReleaseNotice("aiq", backendReleaseCurrency({ state: "unreported" }, "0.2.86")))
      .toBe(
        "Backend aiq runs a Dure release older than this client's (it does not report its version); " +
          `this client is 0.2.86. Update it: ${BACKEND_UPDATE_GUIDE}`,
      );
    for (const observation of [{ state: "reported", version: "0.2.86" }, { state: "unknown" }]) {
      expect(backendReleaseNotice("aiq", backendReleaseCurrency(observation, "0.2.86"))).toBeNull();
    }
  });
});

describe("withBackendRelease", () => {
  const listing = { kind: "dure.sessions.list", sessions: [] };

  it("adds the listing backend's release, read alongside the listing", async () => {
    const observed = [];
    const collect = withBackendRelease(async () => listing, {
      clientVersion: "0.2.86",
      observe: async ({ profile }) => {
        observed.push(profile.id);
        return { state: "reported", version: "0.2.63" };
      },
    });

    const report = await collect({ action: "list", backend: { profile: sshBackendProfile() } });

    expect(report.backendRelease).toEqual({
      profileId: "remote-build",
      state: "older",
      version: "0.2.63",
      clientVersion: "0.2.86",
    });
    expect(observed).toEqual(["remote-build"]);
  });

  it("asks this machine's backend for a Hmux listing and nobody without one", async () => {
    const observed = [];
    const observe = async ({ profile }) => {
      observed.push(profile.id);
      return { state: "reported", version: "0.2.86" };
    };
    const local = { profile: sshBackendProfile({ id: "local" }) };

    const plain = await withBackendRelease(async () => listing, {
      clientVersion: "0.2.86", localBackend: local, observe,
    })({ action: "list", backend: null });
    expect(plain.backendRelease).toMatchObject({ profileId: "local", state: "current" });

    const failed = await withBackendRelease(async () => listing, {
      clientVersion: "0.2.86", localBackend: local, observe,
    })({ action: "list", backend: { error: new Error("no profile") } });
    expect(failed.backendRelease).toBeUndefined();
    expect(observed).toEqual(["local"]);
  });

  it("does not ask when inspecting one session", async () => {
    const show = { kind: "dure.sessions.show", session: {} };
    const observed = [];
    const report = await withBackendRelease(async () => show, {
      clientVersion: "0.2.86",
      observe: async ({ profile }) => {
        observed.push(profile.id);
        return { state: "unreported" };
      },
    })({ action: "show", backend: { profile: sshBackendProfile() } });
    expect(report).toBe(show);
    expect(observed).toEqual([]);
  });
});

describe("backendReleaseDependency", () => {
  it("fails with one line per older backend and passes the others", async () => {
    const releases = { old: { state: "reported", version: "0.2.63" }, legacy: { state: "unreported" },
      current: { state: "reported", version: "0.2.86" }, down: { state: "unknown" } };
    const dependency = await backendReleaseDependency({
      clientVersion: "0.2.86",
      loadProfiles: () => Object.keys(releases).map((id) => sshBackendProfile({ id })),
      observe: async ({ profile }) => releases[profile.id],
    });

    expect(dependency).toMatchObject({ id: "backend-releases", ok: false, state: "outdated" });
    expect(dependency.details.map(({ profileId, state, summary }) => [profileId, state, summary])).toEqual([
      ["old", "older", "Backend old runs Dure 0.2.63; this client is 0.2.86."],
      ["legacy", "older",
        "Backend legacy runs a Dure release older than this client's (it does not report its version); this client is 0.2.86."],
      ["current", "current", null],
      ["down", "unknown", null],
    ]);
  });

  it("passes with no configured backend and says unknown when the catalog cannot be read", async () => {
    expect(await backendReleaseDependency({ clientVersion: "0.2.86", loadProfiles: () => [] }))
      .toMatchObject({ ok: true, state: "current", details: [] });
    const unreadable = await backendReleaseDependency({
      clientVersion: "0.2.86",
      loadProfiles: () => { throw Object.assign(new Error("unsafe"), { code: "backend_profiles_config_unsafe" }); },
    });
    expect(unreadable).toMatchObject({ ok: false, state: "unknown", details: [] });
  });
});

describe("the CLI", () => {
  function remoteBackend(root, fixture) {
    const remote = installRemoteBackendFixture(root, [hmuxSession()], fixture);
    return {
      PATH: `${remote.bin}:${process.env.PATH}`,
      DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
      DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
    };
  }

  function listing(root, fixture, args) {
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    return runSessionCli(root, hmux, ["ls", ...args], remoteBackend(root, fixture));
  }

  it("dure ls says when the backend runs an older release, and nothing once they match", () => {
    const older = listing(temporaryRoot(), {
      results: { "backend.release": { schemaVersion: 1, version: "0.0.1" } },
    }, ["--backend", "remote-build"]);
    expect(older.status, older.stderr).toBe(0);
    expect(older.stdout.trim().split("\n").at(-1)).toBe(
      `Backend remote-build runs Dure 0.0.1; this client is ${CLIENT}. Update it: ${BACKEND_UPDATE_GUIDE}`,
    );

    const matched = listing(temporaryRoot(), {
      results: { "backend.release": { schemaVersion: 1, version: CLIENT } },
    }, ["--backend", "remote-build"]);
    expect(matched.status, matched.stderr).toBe(0);
    expect(matched.stdout).not.toContain("Update it:");
  });

  it("dure ls --all-backends reports a backend that predates the release report", () => {
    const root = temporaryRoot();
    const fixture = { errors: { "backend.release": {
      code: "backend_operation_unsupported", message: "unsupported operation",
    } } };
    const text = listing(root, fixture, ["--all-backends"]);
    expect(text.status, text.stderr).toBe(0);
    expect(text.stdout).toContain(
      "Backend remote-build runs a Dure release older than this client's (it does not report its version); " +
        `this client is ${CLIENT}. Update it: ${BACKEND_UPDATE_GUIDE}`,
    );

    const json = JSON.parse(listing(root, fixture, ["--all-backends", "--json"]).stdout);
    expect(json.backends).toEqual([expect.objectContaining({
      backendProfileId: "remote-build",
      release: { profileId: "remote-build", state: "older", version: null, clientVersion: CLIENT },
    })]);
  });

  it("dure doctor checks every configured backend's release", () => {
    const root = temporaryRoot();
    const environment = remoteBackend(root, {
      results: { "backend.release": { schemaVersion: 1, version: "0.0.1" } },
    });
    const doctor = (args) => spawnSync(process.execPath, [CLI, "doctor", ...args], {
      encoding: "utf8",
      env: { ...process.env, ...environment, HOME: root, DURE_HOME: root },
    });

    const report = JSON.parse(doctor(["--json"]).stdout);
    expect(report.dependencies.find((dependency) => dependency.id === "backend-releases")).toMatchObject({
      ok: false,
      state: "outdated",
      details: [{ profileId: "remote-build", state: "older", version: "0.0.1", clientVersion: CLIENT }],
    });
    const text = doctor([]).stdout;
    expect(text).toContain(`backend releases — Update each older backend: ${BACKEND_UPDATE_GUIDE}`);
    expect(text).toContain(`    Backend remote-build runs Dure 0.0.1; this client is ${CLIENT}.`);
  });

  it("parseFailingLoops keeps valid entries and drops malformed or unsafe code places", () => {
    expect(parseFailingLoops([
      { loop: "pull_requests", place: "control-plane/src/pull_requests.rs:42", sinceMs: 1_700_000_000_000 },
      { loop: "pull_requests", place: "control-plane/src/pull_requests.rs:99", sinceMs: 1_700_000_000_001 },
      { loop: "schedules", place: "/Users/alice/secret/file.rs:10", sinceMs: -1 },
      { loop: "first_prompt", place: "../escape.rs:5", sinceMs: 1_700_000_000_002 },
      { loop: "idle", place: "./local.rs:5", sinceMs: 1_700_000_000_003 },
      { loop: "Invalid Name", place: "a.rs:1", sinceMs: 10 },
      null,
    ])).toEqual([
      { loop: "pull_requests", place: "control-plane/src/pull_requests.rs:42", sinceMs: 1_700_000_000_000 },
      { loop: "schedules", place: null, sinceMs: null },
      { loop: "first_prompt", place: null, sinceMs: 1_700_000_000_002 },
      { loop: "idle", place: null, sinceMs: 1_700_000_000_003 },
    ]);
  });

  it("backendLoopsDependency reports failing background loops and formats doctor lines", async () => {
    const dependency = await backendLoopsDependency({
      loadProfiles: () => [sshBackendProfile({ id: "local" }), sshBackendProfile({ id: "build-box" })],
      observeTroubles: async ({ profile }) => ({
        waits: null,
        openFilesLow: null,
        logOff: false,
        failingLoops: profile.id === "local"
          ? [{ loop: "pull_requests", place: "control-plane/src/pull_requests.rs:42", sinceMs: 1_700_000_000_000 }]
          : [],
      }),
    });

    expect(dependency).toMatchObject({
      id: "backend-loops",
      ok: false,
      state: "degraded",
      guidance: "Report the error in Dure or with `dure feedback`.",
      details: [{
        profileId: "local",
        summary: "local: pull_requests (control-plane/src/pull_requests.rs:42)",
      }],
    });
    const lines = environmentDoctorLines({ dependencies: [dependency] });
    expect(lines).toEqual([
      `\x1b[31m✗\x1b[0m backend background loops — ${dependency.guidance}`,
      "    local: pull_requests (control-plane/src/pull_requests.rs:42)",
    ]);

    const healthy = await backendLoopsDependency({
      loadProfiles: () => [sshBackendProfile({ id: "local" })],
      observeTroubles: async () => ({ waits: null, openFilesLow: null, logOff: false }),
    });
    expect(healthy).toMatchObject({ id: "backend-loops", ok: true, state: "current", details: [] });

    const unreadable = await backendLoopsDependency({
      loadProfiles: () => { throw Object.assign(new Error("unsafe"), { code: "backend_profiles_config_unsafe" }); },
    });
    expect(unreadable).toMatchObject({ id: "backend-loops", ok: false, state: "unknown", details: [] });
  });

  it("dure doctor lists failing backend background loops end to end", () => {
    const root = temporaryRoot();
    const environment = remoteBackend(root, {
      results: {
        "backend.release": {
          schemaVersion: 1,
          version: CLIENT,
          failingLoops: [{ loop: "pull_requests", place: "control-plane/src/pull_requests.rs:42", sinceMs: 1_700_000_000_000 }],
        },
      },
    });
    const env = { ...process.env, ...environment, HOME: root, DURE_HOME: root };
    delete env.DURE_ORCHESTRATION_HOME;
    const doctor = (args) => spawnSync(process.execPath, [CLI, "doctor", ...args], {
      encoding: "utf8",
      env,
    });

    const jsonRun = doctor(["--json"]);
    expect(jsonRun.status, jsonRun.stderr).toBe(0);
    const report = JSON.parse(jsonRun.stdout);
    expect(report.dependencies.find((dependency) => dependency.id === "backend-loops")).toMatchObject({
      ok: false,
      state: "degraded",
      details: [{
        profileId: "remote-build",
        failingLoops: [{ loop: "pull_requests", place: "control-plane/src/pull_requests.rs:42", sinceMs: 1_700_000_000_000 }],
        summary: "remote-build: pull_requests (control-plane/src/pull_requests.rs:42)",
      }],
    });
    const textRun = doctor([]);
    expect(textRun.status, textRun.stderr).toBe(0);
    expect(textRun.stdout).toContain("backend background loops —");
    expect(textRun.stdout).toContain("    remote-build: pull_requests (control-plane/src/pull_requests.rs:42)");
  });
});
