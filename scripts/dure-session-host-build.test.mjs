import { describe, expect, it } from "vitest";
import {
  hostBuildColumn,
  hostBuildNotices,
  installedHostBuild,
  sessionHostBuild,
} from "../cli/lib/session-host-build.mjs";
import { withInstalledHostBuild } from "../cli/lib/session-query-collector.mjs";

const INSTALLED = "0.2.149+ee732dded90f";

function row(hostBuildVersion, { state = "alive", agents = [] } = {}) {
  return {
    hostBuild: sessionHostBuild(hostBuildVersion, INSTALLED),
    liveness: { state },
    clientProjection: { state: agents.length ? "current" : "absent", agents },
  };
}

describe("the build a session's Host runs", () => {
  it("names the installed build Hmux reports in its manifest", () => {
    expect(installedHostBuild({ schemaVersion: 2, buildInfo: { buildId: INSTALLED } })).toBe(INSTALLED);
    expect(installedHostBuild({ schemaVersion: 2, capabilities: [] })).toBeNull();
    expect(installedHostBuild({ buildInfo: { buildId: "../escape" } })).toBeNull();
    expect(installedHostBuild(undefined)).toBeNull();
  });

  it("says the release of a Host started before the update, and that it is older", () => {
    expect(sessionHostBuild("0.2.136+f384a6bb3981", INSTALLED)).toEqual({
      id: "0.2.136+f384a6bb3981",
      version: "0.2.136",
      installedId: INSTALLED,
      installedVersion: "0.2.149",
      state: "older",
    });
  });

  it.each([
    [INSTALLED, "current"],
    // A development build of an older release is older too.
    ["0.2.26+dev.ddf0c6f1a56cfd37.9eebbd748308", "older"],
    // After a rollback a Host can run a newer release than the installed one.
    ["0.2.150+0123456789ab", "other"],
    // The same release built twice is still another build.
    ["0.2.149+0123456789ab", "other"],
    ["build-v1", "other"],
  ])("reads %s as %s", (build, state) => {
    expect(sessionHostBuild(build, INSTALLED).state).toBe(state);
  });

  it("says unknown when the installed build is not known", () => {
    expect(sessionHostBuild("0.2.136+f384a6bb3981", null)).toMatchObject({
      version: "0.2.136", installedId: null, installedVersion: null, state: "unknown",
    });
  });

  it.each([undefined, null, "", "../0.2.136", "0.2.136 extra", "x".repeat(129)])(
    "names no build for a record that carries none: %j",
    (value) => {
      expect(sessionHostBuild(value, INSTALLED)).toBeNull();
    },
  );

  it("marks the HOST column only when the Host is not on the installed build", () => {
    expect(hostBuildColumn(row(INSTALLED))).toBe("0.2.149");
    expect(hostBuildColumn(row("0.2.136+f384a6bb3981"))).toBe("0.2.136 (older)");
    expect(hostBuildColumn(row("0.2.150+0123456789ab"))).toBe("0.2.150 (not installed)");
    expect(hostBuildColumn({ hostBuild: sessionHostBuild("0.2.136+f384a6bb3981", null) })).toBe("0.2.136");
    expect(hostBuildColumn({ hostBuild: null })).toBe("-");
  });
});

describe("the notice for live sessions off the installed build", () => {
  it("counts only live sessions, and says nothing when every live one is current", () => {
    expect(hostBuildNotices([row(INSTALLED), row("0.2.136+f384a6bb3981", { state: "exited" })])).toEqual([]);
    expect(hostBuildNotices([])).toEqual([]);
  });

  it("names the installed release and how to preview a move", () => {
    const notices = hostBuildNotices([
      row(INSTALLED),
      row("0.2.136+f384a6bb3981"),
      row("0.2.142+b265a9e0733b"),
    ]);
    expect(notices).toEqual([
      "2 live sessions run a Host other than the installed Dure 0.2.149 (HOST). " +
        "A Host keeps the build it started with, and its bugs, until its session moves to a new Host. " +
        "Preview moving an agent, between its turns where its backend can, " +
          "and add --confirm-restart to do what the preview says: " +
          "dure hmux rehost --name <project/agent>",
    ]);
  });

  it("names the one Agent the only such session runs", () => {
    const [notice] = hostBuildNotices([
      row("0.2.136+f384a6bb3981", { agents: [{ id: "agent-1", name: "worker", displayName: "Worker", project: "dure" }] }),
    ]);
    expect(notice).toMatch(/^1 live session runs a Host other than the installed Dure 0\.2\.149 /);
    expect(notice).toMatch(/what the preview says: dure hmux rehost --name dure\/Worker$/);
  });

  it("quotes a name a shell would split", () => {
    const [notice] = hostBuildNotices([
      row("0.2.136+f384a6bb3981", { agents: [{ id: "agent-1", displayName: "Weekly review", project: "dure" }] }),
    ]);
    expect(notice).toMatch(/what the preview says: dure hmux rehost --name 'dure\/Weekly review'$/);
  });

  it("names the Agent as a selector resolves it, trimmed", () => {
    const [notice] = hostBuildNotices([
      row("0.2.136+f384a6bb3981", { agents: [{ id: "agent-1", name: "worker", displayName: " Worker ", project: "dure" }] }),
    ]);
    expect(notice).toMatch(/dure hmux rehost --name dure\/Worker$/);
  });

  it("keeps the placeholder when the Agent has no project to name it by", () => {
    const [notice] = hostBuildNotices([
      row("0.2.136+f384a6bb3981", { agents: [{ id: "agent-1", name: "chat-worker" }] }),
    ]);
    expect(notice).toMatch(/dure hmux rehost --name <project\/agent>$/);
  });
});

describe("withInstalledHostBuild", () => {
  const LOCAL = { kind: "local_hmux", appDaemonRequired: false };
  const listing = (source, ...builds) => ({
    kind: "dure.sessions.list",
    source,
    sessions: builds.map((build) => ({ hostBuild: sessionHostBuild(build) })),
  });

  it("compares every row of a Hmux listing and an inspection with the installed build", async () => {
    const reads = [];
    const read = async (options) => {
      reads.push(options);
      return INSTALLED;
    };
    const list = await withInstalledHostBuild(
      async () => listing(LOCAL, "0.2.136+f384a6bb3981", INSTALLED, undefined),
      { read },
    )({ action: "list", hmuxCommand: "/bin/hmux", deadlineMs: 900 });
    const show = await withInstalledHostBuild(async () => ({
      kind: "dure.sessions.show",
      source: LOCAL,
      session: { hostBuild: sessionHostBuild("0.2.136+f384a6bb3981") },
    }), { read })({ action: "show" });

    expect(list.sessions.map((session) => session.hostBuild?.state ?? null)).toEqual(["older", "current", null]);
    expect(show.session.hostBuild).toMatchObject({ installedVersion: "0.2.149", state: "older" });
    expect(reads).toEqual([
      { hmuxCommand: "/bin/hmux", deadlineMs: 900, signal: undefined },
      { hmuxCommand: "hmux", deadlineMs: 2_500, signal: undefined },
    ]);
  });

  const unread = async () => {
    throw new Error("must not read this machine's Hmux");
  };

  it("reads nothing for a listing through a backend, whose installed build it cannot know", async () => {
    const report = await withInstalledHostBuild(
      async () => listing({ kind: "backend_profile", profileId: "remote" }, "0.2.136+f384a6bb3981"),
      { read: unread },
    )({ action: "list", backend: { profile: { id: "remote" } } });

    expect(report.sessions[0].hostBuild.state).toBe("unknown");
  });

  it("runs nothing more for a refused query", async () => {
    const error = { kind: "dure.sessions.error", source: LOCAL, error: { code: "dure_session_query_invalid" } };
    expect(await withInstalledHostBuild(async () => error, { read: unread })({})).toBe(error);
  });

  it("leaves rows unknown when Hmux cannot say", async () => {
    const report = await withInstalledHostBuild(async () => listing(LOCAL, "0.2.136+f384a6bb3981"), {
      read: async () => null,
    })({ action: "list" });
    expect(report.sessions[0].hostBuild.state).toBe("unknown");
  });
});
