import { describe, expect, it } from "vitest";
import {
  closeSelectedPanes,
  formatPaneCloseSelection,
  paneCloseSelectionExitCode,
} from "../cli/lib/client-pane-close-selection.mjs";
import {
  clientPresentationExitCode,
  formatClientPresentationReceipt,
  parseClientPresentationCommand,
  runClientPresentationCommand,
} from "../cli/lib/client-presentation-command.mjs";
import { formatSpaceQuery } from "../cli/lib/space-query.mjs";

const CAPABILITY = "pane.close_expected_binding_v1";
const descriptor = (capabilities = [CAPABILITY]) => ({
  port: 42,
  token: "client-control-token",
  channel: "stable",
  generation: "client-generation-1",
  buildId: "0.1.4+fixture",
  capabilities,
});

function binding(sessionId) {
  return {
    schemaVersion: 1,
    runtime: "hmux_session_v1",
    source: "local",
    hostId: "local",
    workspaceId: `workspace-${sessionId}`,
    sessionId,
  };
}

/** A `dure spaces show` pane whose bound session is in one projected state. */
function pane(id, sessionState, { runtimeState = "current" } = {}) {
  const paneBinding = sessionState === null ? null : binding(id.replace("term:", "session-"));
  return {
    id,
    type: "terminal",
    component: "terminal",
    title: null,
    agentId: null,
    binding: paneBinding,
    runtime: {
      state: runtimeState,
      binding: paneBinding,
      session:
        sessionState === "absent" || sessionState === null
          ? null
          : { ...paneBinding, liveness: { state: sessionState } },
    },
  };
}

function spaceReport(panes, { complete = true, id = "space-a" } = {}) {
  return {
    kind: "dure.spaces.show",
    complete,
    space: { id, name: "Tidy", panes },
  };
}

const MIXED_PANES = [
  pane("term:gone", "exited"),
  pane("term:live", "alive"),
  pane("term:unknown", "unknown"),
  pane("term:stale", "absent", { runtimeState: "stale" }),
  pane("term:unbound", null),
  pane("term:also-gone", "exited"),
];

function fakeApp(respond = () => ({ status: 200, body: { ok: true, closed: { mode: "persisted" } } })) {
  const requests = [];
  return {
    requests,
    fetchImpl: async (url, init) => {
      const request = { url, body: JSON.parse(init.body) };
      requests.push(request);
      const result = await respond(request);
      return new Response(JSON.stringify(result.body), {
        status: result.status,
        headers: { "Content-Type": "application/json" },
      });
    },
  };
}

function selectionCommand(confirm) {
  return parseClientPresentationCommand([
    "pane", "close", "--space-id", "space-a", "--exited", ...(confirm ? ["--yes"] : []),
  ]);
}

describe("client pane close --exited", () => {
  it("parses a selection that previews unless --yes is given", () => {
    expect(selectionCommand(false)).toEqual({
      help: false,
      domain: "pane",
      action: "close",
      selection: "exited",
      spaceIdentity: { spaceId: "space-a", desktopId: "space-a" },
      confirm: false,
    });
    expect(selectionCommand(true)).toMatchObject({ selection: "exited", confirm: true });
    expect(() => parseClientPresentationCommand(["pane", "close", "term:a", "--space-id", "space-a", "--exited"]))
      .toThrow(/omit the pane ID/);
    expect(() => parseClientPresentationCommand(["pane", "close", "--exited", "--yes"]))
      .toThrow(/--exited requires --space-id/);
    expect(() => parseClientPresentationCommand(["pane", "close", "--space-id", "a", "--exited", "--exited"]))
      .toThrow(/only be specified once/);
  });

  it("lists only panes whose session the projection reports exited and closes nothing", async () => {
    const app = fakeApp();
    const report = await closeSelectedPanes({
      ...selectionCommand(false),
      descriptor: descriptor([]),
      collectSpace: async (spaceId) => spaceReport(MIXED_PANES, { id: spaceId }),
      fetchImpl: app.fetchImpl,
    });

    expect(report).toMatchObject({
      kind: "dure.client_pane.close_selection",
      dryRun: true,
      space: { id: "space-a", name: "Tidy" },
      complete: true,
      closed: [],
      failed: [],
      notAttempted: [],
    });
    expect(report.selected).toEqual([
      { panelId: "term:gone", type: "terminal", title: null, binding: binding("session-gone") },
      { panelId: "term:also-gone", type: "terminal", title: null, binding: binding("session-also-gone") },
    ]);
    expect(app.requests).toEqual([]);
    expect(paneCloseSelectionExitCode(report)).toBe(0);
    expect(formatPaneCloseSelection(report).split("\n")).toEqual([
      "2 panes in Space Tidy (space-a) have an exited session. Nothing was closed (dry run).",
      "PANE\tTYPE\tTITLE\tSESSION",
      "term:gone\tterminal\t-\tworkspace-session-gone/session-gone",
      "term:also-gone\tterminal\t-\tworkspace-session-also-gone/session-also-gone",
      "To close them: dure client pane close --space-id space-a --exited --yes",
    ]);
  });

  it("closes each selected pane through the close transaction, naming the binding it selected", async () => {
    const app = fakeApp();
    const report = await closeSelectedPanes({
      ...selectionCommand(true),
      descriptor: descriptor(),
      collectSpace: async () => spaceReport(MIXED_PANES),
      fetchImpl: app.fetchImpl,
    });

    expect(app.requests).toEqual(
      ["gone", "also-gone"].map((name) => ({
        url: "http://127.0.0.1:42/pane/close",
        body: {
          targetPanelId: `term:${name}`,
          spaceId: "space-a",
          desktopId: "space-a",
          expectedBinding: binding(`session-${name}`),
          confirm: true,
        },
      })),
    );
    expect(report).toMatchObject({
      dryRun: false,
      closed: [
        { panelId: "term:gone", mode: "persisted" },
        { panelId: "term:also-gone", mode: "persisted" },
      ],
      failed: [],
    });
    expect(clientPresentationExitCode(report)).toBe(0);
    expect(formatClientPresentationReceipt(report)).toBe(
      "✓ closed 2 panes with an exited session in Space Tidy (space-a): term:gone, term:also-gone",
    );
  });

  it("keeps closing after a pane the app refuses and reports the refusal", async () => {
    const app = fakeApp(({ body }) =>
      body.targetPanelId === "term:gone"
        ? { status: 409, body: { ok: false, error: { code: "pane_changed", message: "pane term:gone changed" } } }
        : { status: 200, body: { ok: true, closed: { mode: "live" } } },
    );
    const report = await closeSelectedPanes({
      ...selectionCommand(true),
      descriptor: descriptor(),
      collectSpace: async () => spaceReport(MIXED_PANES),
      fetchImpl: app.fetchImpl,
    });

    expect(app.requests).toHaveLength(2);
    expect(report).toMatchObject({
      closed: [{ panelId: "term:also-gone", mode: "live" }],
      failed: [{ panelId: "term:gone", error: { code: "pane_changed", message: "pane term:gone changed" } }],
      notAttempted: [],
    });
    expect(paneCloseSelectionExitCode(report)).toBe(1);
    expect(formatPaneCloseSelection(report)).toContain("✗ term:gone: pane_changed: pane term:gone changed");
  });

  it("stops sending closes once the app stops answering", async () => {
    let calls = 0;
    const fetchImpl = async () => {
      calls += 1;
      if (calls === 1) {
        return new Response(JSON.stringify({ ok: true, closed: { mode: "live" } }), { status: 200 });
      }
      throw Object.assign(new Error("connect ECONNREFUSED"), { cause: { code: "ECONNREFUSED" } });
    };
    const report = await closeSelectedPanes({
      ...selectionCommand(true),
      descriptor: descriptor(),
      collectSpace: async () =>
        spaceReport([pane("term:a", "exited"), pane("term:b", "exited"), pane("term:c", "exited")]),
      fetchImpl,
    });

    expect(calls).toBe(2);
    expect(report).toMatchObject({
      closed: [{ panelId: "term:a" }],
      failed: [{ panelId: "term:b", error: { code: "client_request_failed" } }],
      notAttempted: ["term:c"],
    });
    expect(paneCloseSelectionExitCode(report)).toBe(1);
    expect(formatPaneCloseSelection(report)).toContain(
      "Not attempted after the app stopped answering: term:c.",
    );
  });

  it("fails as a whole when the app cannot be reached before anything closed", async () => {
    await expect(
      closeSelectedPanes({
        ...selectionCommand(true),
        descriptor: null,
        collectSpace: async () => spaceReport([pane("term:a", "exited")]),
      }),
    ).rejects.toMatchObject({ code: "client_unavailable" });
  });

  it("refuses to close through an app that cannot check the selected binding", async () => {
    let collected = false;
    await expect(
      runClientPresentationCommand(["pane", "close", "--space-id", "space-a", "--exited", "--yes"], {
        descriptor: descriptor(["pane.move_v1"]),
        collectSpace: async () => {
          collected = true;
          return spaceReport(MIXED_PANES);
        },
      }),
    ).rejects.toMatchObject({ code: "client_capability_missing", message: expect.stringContaining(CAPABILITY) });
    expect(collected).toBe(false);
  });

  it("previews through an older app, since listing needs no new capability", async () => {
    const report = await runClientPresentationCommand(
      ["pane", "close", "--space-id", "space-a", "--exited"],
      { descriptor: descriptor([]), collectSpace: async () => spaceReport(MIXED_PANES) },
    );
    expect(report).toMatchObject({
      dryRun: true,
      client: { channel: "stable", generation: "client-generation-1", buildId: "0.1.4+fixture" },
      selected: [{ panelId: "term:gone" }, { panelId: "term:also-gone" }],
    });
  });

  it("reports the Space query's refusal and a name used in place of the exact ID", async () => {
    await expect(
      closeSelectedPanes({
        ...selectionCommand(false),
        collectSpace: async () => ({ kind: "dure.spaces.error", error: { code: "dure_space_not_found" } }),
      }),
    ).rejects.toMatchObject({ code: "dure_space_not_found" });
    await expect(
      closeSelectedPanes({
        ...selectionCommand(false),
        collectSpace: async () => spaceReport(MIXED_PANES, { id: "space-resolved-by-name" }),
      }),
    ).rejects.toMatchObject({ code: "client_space_not_found" });
  });

  it("says when nothing qualifies and when the snapshot was partial", async () => {
    const report = await closeSelectedPanes({
      ...selectionCommand(true),
      descriptor: descriptor(),
      collectSpace: async () => spaceReport([pane("term:live", "alive")], { complete: false }),
      fetchImpl: () => {
        throw new Error("no close expected");
      },
    });
    expect(report).toMatchObject({ selected: [], closed: [], complete: false });
    expect(paneCloseSelectionExitCode(report)).toBe(0);
    expect(formatPaneCloseSelection(report).split("\n")).toEqual([
      "No pane in Space Tidy (space-a) has an exited session.",
      "Some panes or sessions could not be read; only panes whose exit the Host confirmed are selected.",
    ]);
  });
});

// The SESSION column of dure spaces show and of the close's dry run names
// each Session and workspace by the beginning that read, attach and send take
// (#2924), more characters where two share 8; the column stays in place.
describe("the panes' Sessions by their beginnings", () => {
  const part = (head) => head.padEnd(32, "0");
  const bound = (head, workspace) => ({ ...binding(`session-${part(head)}`), workspaceId: `workspace-${part(workspace)}` });
  const hexPane = (head, workspace) => {
    const paneBinding = bound(head, workspace);
    return { ...pane(`term:${head}`, "exited"), binding: paneBinding,
      runtime: { state: "current", binding: paneBinding, session: { ...paneBinding, liveness: { state: "exited" } } } };
  };
  const panes = [hexPane("970661a0", "5e5e5e01"), hexPane("970661a0ff", "5e5e5e01")];

  it("shows them in dure spaces show", () => {
    expect(formatSpaceQuery(spaceReport(panes)).split("\n").map((line) => line.split("\t").at(-1)))
      .toEqual(["SESSION", "5e5e5e01/970661a00", "5e5e5e01/970661a0f"]);
  });

  it("shows them in the close's dry run", () => {
    const selected = panes.map(({ id, type, title, binding: paneBinding }) => ({ panelId: id, type, title, binding: paneBinding }));
    const report = { selection: "exited", dryRun: true, space: { id: "space-a", name: "Tidy" }, complete: true,
      selected, closed: [], failed: [], notAttempted: [] };
    expect(formatPaneCloseSelection(report).split("\n").slice(1, 4).map((line) => line.split("\t").at(-1)))
      .toEqual(["SESSION", "5e5e5e01/970661a00", "5e5e5e01/970661a0f"]);
  });
});
