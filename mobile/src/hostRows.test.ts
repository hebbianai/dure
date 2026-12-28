/**
 * A full Host's own hub's rows on home (#2247): keyed by its account, never
 * merged with another machine's, the phone's own SSH rows for that account
 * shown only while the hub is out of reach, and rows no computer placed in
 * the Host's own group.
 */
import { describe, expect, it } from "vitest";

import { accountHub } from "./accountSwitch";
import { removableAgentOf } from "./agentRemove";
import { agentSettingActions } from "./agentSettings";
import {
  allSessionRows,
  buildUnifiedListing,
  currentRowKey,
  heldAgentKey,
  hubKnowing,
  mergeLayouts,
  routesForRow,
  sessionOrigin,
  type ListingInput,
  type UnifiedRow,
  type HubSessions,
  pasteRoutes,
} from "./allSessions";
import type { CensusRow } from "./census";
import { type HeldAccounts, heldRowKey, type Holder } from "./hostAccounts";
import { homeRows, openRequests } from "./homeProjection";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import type { HubLayout, HubProbeSession } from "./ipc";
import { attachFailureFor, withAttachResult } from "./sessionInfo";
import { agentOnScreen } from "./seenResults";
import type { RemoteSession } from "./sessions";

const HOST: Holder = { hubId: "SHA256:host", label: "Build box" };
const ACCOUNT = { user: "dev", host_key_fingerprints: ["SHA256:key"] };

function remote(sessionId: string): RemoteSession {
  return {
    session_id: sessionId,
    session_name: null,
    workspace_id: "workspace_1",
    session_class: "standalone",
    lifecycle: "ready",
    provider_id: "claude-code",
    runner_principal: "user",
    runner_instance: "i",
    channel_epoch: "e",
    host_instance_id: "h",
    terminal_epoch: "t",
    capabilities: [],
    ready: true,
  };
}

function session(sessionId: string, overrides: Partial<HubProbeSession> = {}): HubProbeSession {
  return {
    ...remote(sessionId),
    launch_program: null,
    box_id: "this-laptop",
    box_label: "",
    ...overrides,
  };
}

/** The Host's own hub, answering or not. */
function host(reachable: boolean, sessions: HubProbeSession[]): HubSessions {
  return { hubId: HOST.hubId, hubLabel: HOST.label, reachable, sessions, account: ACCOUNT };
}

/** A computer this phone paired with. */
function laptop(sessions: HubProbeSession[]): HubSessions {
  return { hubId: "SHA256:laptop", hubLabel: "Laptop", reachable: true, sessions };
}

/** This phone's own SSH server, logged in to as the Host's account. */
function server(sessionId: string, reachable = true): CensusRow {
  return { serverId: "server-dev", serverLabel: "dev@build", reachable, session: remote(sessionId) };
}

/** The box this phone's computer calls the Host by. */
const BOX = "ssh:build-box";
const held: HeldAccounts = {
  hubs: new Map([[HOST.hubId, HOST]]),
  servers: new Map([["server-dev", HOST]]),
  boxes: new Map([["SHA256:laptop", new Map([[BOX, HOST]])]]),
};
const noLayout: HubLayout = { placements: {}, desktop_order: [] };

function offers(agentId: string) {
  return { agentId, removable: true, agentSettings: ["notifications_muted"], account: { label: agentId } } as const;
}

function expectMenu(input: ListingInput, row: UnifiedRow, hubId: string, agentId: string) {
  const routes = routesForRow(input, row.key);
  expect(removableAgentOf(routes, row)).toMatchObject({ hubId, agentId, title: row.title });
  expect(agentSettingActions(routes)).toMatchObject([{ hubId, agentId }]);
  expect(accountHub(routes)).toMatchObject({ hub: { hubId }, session: { presentation: { agentId } } });
}

describe("a full Host's own hub's rows", () => {
  it("keeps each Host's menu actions with its own agent in either listing order", () => {
    const computer = (id: string): HubSessions => ({
      ...host(true, [session("s-1", { session_name: id, presentation: offers(`agent-${id}`) })]),
      hubId: id, hubLabel: id, account: { user: id, host_key_fingerprints: [`SHA256:${id}`] },
    });
    const a = computer("alpha"), b = computer("beta");
    for (const hubs of [[a, b], [b, a]]) {
      const input = { census: [], hubs, layout: noLayout };
      const rows = buildUnifiedListing(input).groups.flatMap((group) => group.rows);
      expect(rows.map((row) => row.title).sort()).toEqual(["alpha", "beta"]);
      for (const row of rows) expectMenu(input, row, row.title, `agent-${row.title}`);
    }
  });

  /** A Host's hub that names a session id a computer lists is no computer:
   *  the two are two rows, and the Host's word touches only its own. */
  it("never merge with another machine's rows of the same session id", () => {
    const input = {
      census: [],
      hubs: [
        laptop([session("s-1", { session_name: "Laptop's agent" })]),
        host(true, [session("s-1", { session_name: "Host's agent" })]),
      ],
      layout: { placements: { "s-1": { desktop: "Work", project: "", order: 0 } }, desktop_order: ["Work"] },
    };
    const listing = buildUnifiedListing(input);
    const rows = listing.groups.flatMap((group) => group.rows);
    const listed = rows.map((row) => [row.title, row.source.kind === "hub" && row.source.hubId]);
    expect(listed).toHaveLength(2);
    expect(listed).toEqual(
      expect.arrayContaining([
        ["Laptop's agent", "SHA256:laptop"],
        ["Host's agent", HOST.hubId],
      ]),
    );
    expect(new Set(rows.map((row) => row.key)).size).toBe(2);
    for (const row of rows) {
      expect(routesForRow(input, row.key).map(({ hub }) => hub.hubId)).toEqual([row.source.kind === "hub" && row.source.hubId]);
    }
  });

  /** While the Host's hub answers, its rows are that account's: the phone's
   *  own server brings the same session, and the hub's row shows. While it
   *  is out of reach the server's row shows, under the same key and in the
   *  same group, so nothing moves or doubles. */
  it("show the phone's own SSH row for that account only while the hub is out of reach", () => {
    const listed = (reachable: boolean) =>
      buildUnifiedListing({
        census: [server("s-1")],
        hubs: [host(reachable, [session("s-1")])],
        held,
        layout: noLayout,
      }).groups;
    const answering = listed(true);
    const away = listed(false);
    expect(answering.map((group) => group.label)).toEqual([HOST.label]);
    expect(answering[0].rows).toHaveLength(1);
    expect(answering[0].rows[0].source.kind).toBe("hub");
    expect(away.map((group) => group.label)).toEqual([HOST.label]);
    expect(away[0].rows[0].source.kind).toBe("ssh");
    expect(away[0].rows[0].key).toBe(answering[0].rows[0].key);
  });

  /** A computer's sidebar places a Host's session by its id, also while that
   *  computer is off. Only a row no computer ever placed goes in the Host's
   *  group, after every computer's group, by the Host's name. */
  it("keep a computer's place, and otherwise sit in the Host's group after the computers'", () => {
    const placed: HubLayout = {
      placements: { "s-placed": { desktop: "Work", project: "dure", order: 0 } },
      desktop_order: ["Work"],
    };
    const other: HubSessions = {
      ...host(true, [session("s-other")]),
      hubId: "SHA256:another",
      hubLabel: "Another box",
    };
    const input = {
      census: [],
      hubs: [host(true, [session("s-placed"), session("s-new")]), other],
      held,
      // The computer listed it on this account before it went off.
      arranged: new Map([[heldRowKey(HOST, "s-placed"), { from: "SHA256:laptop" }]]),
    };
    const layout = mergeLayouts({ "SHA256:laptop": placed }, input);
    const groups = buildUnifiedListing({ ...input, layout }).groups;
    expect(groups.map((group) => [group.label, group.rows.map((row) => row.sessionId)])).toEqual([
      ["Work", ["s-placed"]],
      ["Another box", ["s-other"]],
      [HOST.label, ["s-new"]],
    ]);
    expect(groups[0].rows[0].hostGroup).toBeUndefined();
    expect(groups[2].rows[0].hostGroup).toEqual(HOST);
  });

  /** The row's machine is the Host however it came, and its group the Host's,
   *  apart from any computer's group of the same name. */
  it("are on the Host on home, whichever way they came", () => {
    for (const reachable of [true, false]) {
      const { rows } = homeRows(
        {
          census: [server("s-1")],
          hubs: [host(reachable, [session("s-1")])],
          held,
          layout: { placements: {}, desktop_order: [HOST.label] },
        },
      );
      expect(rows).toHaveLength(1);
      expect([rows[0].hostId, rows[0].hostLabel, rows[0].desktopName]).toEqual([
        HOST.hubId,
        HOST.label,
        HOST.label,
      ]);
      expect(rows[0].desktopId).not.toBe(HOST.label);
    }
  });

  /** What a Host's hub says of a session applies to its own row alone. */
  it("lend nothing of their own to another machine's row", () => {
    const { rows } = homeRows(
      {
        census: [],
        hubs: [
          laptop([session("s-1")]),
          host(true, [session("s-1", { presentation: { displayState: "blocked" } })]),
        ],
        layout: noLayout,
      },
    );
    const laptopRow = rows.find((row) => row.row.source.kind === "hub" && !row.row.source.holder);
    expect(laptopRow?.displayState).toBeUndefined();
  });

  /** Only a computer's app answers what a computer knows: a Host's hub is
   *  never asked for a session's repository or settings. */
  it("are never the hub a computer's question goes to", () => {
    const hubs = [host(true, [session("s-1")]), laptop([session("s-1")])];
    expect(hubKnowing(routesForRow({ census: [], hubs }, "s-1"))).toBe("SHA256:laptop");
    expect(hubKnowing(routesForRow({ census: [], hubs }, heldRowKey(HOST, "s-1")))).toBeUndefined();
  });

  /** Away, a Host's hub knows only what it said last: a fresh SSH read of the
   *  same session wins even when neither opens. */
  it("give way to a fresh SSH row while the hub is away, even when neither opens", () => {
    const exited: CensusRow = {
      ...server("s-1"),
      session: { ...remote("s-1"), lifecycle: "exited", ready: false },
    };
    const rows = buildUnifiedListing({
      census: [exited],
      hubs: [host(false, [session("s-1")])],
      held,
      layout: noLayout,
    }).groups.flatMap((group) => group.rows);
    expect(rows.map((row) => [row.source.kind, row.state])).toEqual([["ssh", "done"]]);
  });

  /** While the hub answers with its sessions, the account's SSH rows are
   *  hidden, also one it no longer lists that an older read still has. A hub
   *  that answers with none leaves them showing. */
  it("hide the account's SSH rows while the hub answers with its sessions", () => {
    const listed = (hostSessions: HubProbeSession[]) =>
      buildUnifiedListing({
        census: [server("s-old")],
        hubs: [host(true, hostSessions)],
        held,
        layout: noLayout,
      })
        .groups.flatMap((group) => group.rows)
        .map((row) => [row.source.kind, row.sessionId]);
    expect(listed([session("s-1")])).toEqual([["hub", "s-1"]]);
    expect(listed([])).toEqual([["ssh", "s-old"]]);
  });

  /** With no computer's sidebar, a Host's own group doesn't stand for one:
   *  every row is listed, as on home. */
  it("leave every row listed when no computer placed any", () => {
    const rows = allSessionRows({
      census: [{ ...server("s-plain"), serverId: "server-other", serverLabel: "other" }],
      hubs: [host(true, [session("h-1")]), laptop([session("l-1")])],
      held,
      layout: noLayout,
    });
    expect(rows.map((row) => row.sessionId).sort()).toEqual(["h-1", "l-1", "s-plain"]);
  });

  /** A picture pasted into a Host's screen goes to that Host's own hub, at
   *  its own row of the session; a computer that lists the session comes
   *  first, as for any screen. */
  it("take a picture pasted into their screen at the Host's own row", () => {
    const hostSession = session("s-1", { paste_images: true, box_id: "this-laptop", workspace_id: "w-host" });
    const screen = { kind: "hub" as const, id: HOST.hubId };
    expect(
      pasteRoutes({ hubs: [host(true, [hostSession])], session: hostSession, terminalEpoch: "t-1", screen }),
    ).toEqual([
      {
        via: "hub",
        hubId: HOST.hubId,
        at: { boxId: "this-laptop", workspaceId: "w-host", terminalEpoch: "t-1" },
      },
    ]);
    expect(
      pasteRoutes({
        hubs: [host(true, [hostSession]), laptop([session("s-1")])],
        session: hostSession,
        terminalEpoch: "t-1",
        screen,
      }),
    ).toEqual([{ via: "hub", hubId: "SHA256:laptop" }]);
  });
});

/** A computer's rows for a Host this phone is paired with itself: what the
 *  computer says of its boxes only ever hides its own row. */
describe("a computer's rows on a full Host's account", () => {
  const onBox = (sessionId: string, overrides: Partial<HubProbeSession> = {}) =>
    session(sessionId, { box_id: BOX, box_label: "build", ...overrides });
  const layout: HubLayout = {
    placements: { "s-1": { desktop: "Work", project: "dure", order: 0 } },
    desktop_order: ["Work"],
  };
  const withSidebar = (hubs: HubSessions[], census: CensusRow[] = [], seats = layout) => {
    const sources = { census, hubs, held };
    return { ...sources, layout: mergeLayouts({ "SHA256:laptop": seats }, sources) };
  };
  const listed = (hubs: HubSessions[], census: CensusRow[] = [], seats = layout) =>
    homeRows(withSidebar(hubs, census, seats)).rows.map((view) => ({
      from: view.row.source.kind === "hub" ? view.row.source.hubId : view.row.source.serverId,
      key: view.row.key,
      in: view.desktopName,
      on: view.hostLabel,
    }));

  it("moves a refusal with its row when the Host answers late and clears it through either route", () => {
    const computer = laptop([onBox("s-1", { presentation: offers("worker") })]);
    const initial = { census: [], hubs: [computer], held, layout: noLayout };
    const opened = homeRows(initial).rows[0].row;
    const target = removableAgentOf(routesForRow(initial, opened.key), opened);
    const failures = withAttachResult([], initial, sessionOrigin(opened.source), "s-1", { detail: "Busy", atUnixMs: 1 });
    const local = { ...laptop([session("s-1")]), hubId: "other" };
    const current = { ...initial, hubs: [computer, host(true, [session("s-1")]), local] };
    const rows = homeRows(current).rows.map(({ row }) => row);
    const own = rows.find((row) => row.source.holder)!;
    expect(target?.source && currentRowKey(current, target.source, target.sessionId)).toBe(own.key);
    expect(attachFailureFor(failures, current, own)?.detail).toBe("Busy");
    expect(attachFailureFor(failures, current, rows.find((row) => !row.source.holder)!)).toBeUndefined();
    expect(withAttachResult(failures, current, sessionOrigin(own.source), "s-1")).toEqual([]);
  });

  it("does not borrow another box's actions before the Hosts have answered", () => {
    const first = onBox("s-1", { session_name: "First" });
    const second = onBox("s-1", { box_id: "ssh:other", session_name: "Second", presentation: offers("second") });
    const input = { census: [], hubs: [laptop([first, second])], held, layout: noLayout };
    const row = homeRows(input).rows[0].row;
    expect(row.title).toBe("First");
    const routes = routesForRow(input, row.key, sessionOrigin(row.source));
    expect(removableAgentOf(routes, row)).toBeUndefined();
    expect(agentSettingActions(routes)).toEqual([]);
    expect(accountHub(routes)).toBeUndefined();
    expect(hubKnowing(routes)).toBeUndefined();

    const changed = { ...input, hubs: [laptop([{ ...first, ready: false, lifecycle: "exited" }, second])] };
    const active = homeRows(changed).rows[0].row;
    const current = routesForRow(changed, active.key, sessionOrigin(active.source));
    expect(active.title).toBe("Second");
    expect(removableAgentOf(current, active)).toMatchObject({ title: "Second", agentId: "second" });
  });

  it("keeps both menus when one computer lists two servers with the same session ID", () => {
    const other = { hubId: "SHA256:other", label: "Other" };
    const accounts = {
      ...held,
      hubs: new Map([...held.hubs, [other.hubId, other]]),
      boxes: new Map([["SHA256:laptop", new Map([[BOX, HOST], ["ssh:other", other]])]]),
    };
    const a = onBox("s-1", { presentation: offers("a") });
    const b = onBox("s-1", { box_id: "ssh:other", presentation: offers("b") });
    for (const sessions of [[a, b], [b, a]]) {
      const computer = laptop(sessions);
      const first = host(true, [session("s-1", { session_name: "a" })]);
      const second = { ...host(true, [session("s-1", { session_name: "b" })]), hubId: other.hubId };
      const sources = { census: [], hubs: [computer, first, second], held: accounts };
      const layouts = { [computer.hubId]: layout };
      const input = { ...sources, layout: mergeLayouts(layouts, sources) };
      const restarting = { ...sources, hubs: [first], arranged: arrangementsOf(sources) };
      expect(mergeLayouts(layouts, restarting).placements).toEqual({});
      const rows = homeRows(input).rows.map(({ row }) => row);
      expect(rows.map((row) => row.title).sort()).toEqual(["a", "b"]);
      for (const row of rows) {
        const routes = routesForRow(input, row.key);
        expect(removableAgentOf(routes, row)).toMatchObject({ hubId: computer.hubId, agentId: row.title, source: sessionOrigin(row.source) });
        expect(agentSettingActions(routes)).toMatchObject([{ hubId: computer.hubId, agentId: row.title }]);
        expect(accountHub(routes)).toBeUndefined();
        expect(row.hostGroup).toBeDefined();
        const direct = row.title === "a" ? first : second;
        const also = { ...input, hubs: input.hubs.map((hub) => hub === direct
          ? { ...hub, sessions: [session("s-1", { presentation: offers(row.title) })] } : hub) };
        expect(accountHub(routesForRow(also, row.key))?.hub.hubId).toBe(direct.hubId);
      }
    }
  });

  it("keeps an offline computer's seat when a different computer supplied the pin", () => {
    const first = laptop([onBox("s-1", { presentation: { pinned: true } })]);
    const second = { ...laptop([onBox("s-1")]), hubId: "second" };
    const account = { ...held, boxes: new Map([...held.boxes, ["second", new Map([[BOX, HOST]])]]) };
    const own = host(true, [session("s-1")]);
    const source = { census: [], hubs: [first, second, own], held: account };
    const saved = { second: { ...layout, placements: { "s-1": { ...layout.placements["s-1"], branch: "topic" } } } };
    const restarted = { ...source, hubs: [own], arranged: arrangementsOf(source) };
    expect(mergeLayouts(saved, restarted).placements[heldRowKey(HOST, "s-1")])
      .toMatchObject({ desktop: "Work", branch: "topic" });
    const other = { ...laptop([session("s-1")]), hubId: "other" };
    expect(mergeLayouts(saved, { ...restarted, hubs: [own, other] }).placements).toEqual({});
    const unrelated = { ...server("s-1"), serverId: "unrelated" };
    expect(mergeLayouts(saved, { ...restarted, census: [unrelated] }).placements).toEqual({});
  });

  it("keeps each computer's sidebar placement when their servers share a session ID", () => {
    const other = { hubId: "other", label: "Other" };
    const boxes = new Map([["a", new Map([[BOX, HOST]])], ["b", new Map([[BOX, other]])]]);
    const own = [host(true, [session("s-1")]), { ...host(true, [session("s-1")]), hubId: other.hubId }];
    const computer = (hubId: string) => ({ ...laptop([onBox("s-1")]), hubId });
    const sidebar = (name: string) => ({
      desktop_order: [name], placements: { "s-1": { desktop: name, project: name, branch: name, order: 0 } },
    });
    const layouts = { a: sidebar("First"), b: sidebar("Second") };
    for (const ids of [["a", "b"], ["b", "a"]]) {
      const sources = { census: [], hubs: [...ids.map(computer), ...own], held: { ...held, boxes } };
      const { rows } = homeRows({ ...sources, layout: mergeLayouts(layouts, sources) });
      expect(rows.map(({ hostId, desktopName, projectName, branch }) => [hostId, desktopName, projectName, branch]))
        .toEqual([[HOST.hubId, "First", "First", "First"], [other.hubId, "Second", "Second", "Second"]]);
    }
  });

  /** One row whichever hub brings it: the Host's while its hub answers, the
   *  computer's in the same place and under the same key while it does not,
   *  and the Host's again on its first answer. */
  it("give way to the Host's hub while it answers, and stand in for it in place", () => {
    const computer = laptop([onBox("s-1")]);
    const answering = listed([computer, host(true, [session("s-1")])]);
    const away = listed([computer, host(false, [session("s-1")])]);
    expect(answering).toHaveLength(1);
    expect(answering[0]).toMatchObject({ from: HOST.hubId, in: "Work", on: HOST.label });
    expect(away).toEqual([{ ...answering[0], from: "SHA256:laptop" }]);
    expect(listed([computer, host(true, [session("s-1")])])).toEqual(answering);
  });

  /** A Host that never answered in this run listed nothing: the computer's
   *  row is exactly the one a phone without the Host shows. So is the row of
   *  a hub whose own list failed, which answers with no session, and one the
   *  Host's hub does not list. */
  it("stay as they are whenever the Host's hub does not answer with them", () => {
    const computer = laptop([onBox("s-1")]);
    const alone = listed([computer]);
    expect(alone).toEqual([{ from: "SHA256:laptop", key: "s-1", in: "Work", on: "build" }]);
    const readFailed = host(true, []);
    const others = host(true, [session("s-other")]);
    const chatsAlone = host(true, [session("agent-9", { agent_chat: true })]);
    for (const answered of [readFailed, others, chatsAlone])
      expect(listed([computer, answered])).toContainEqual(alone[0]);
  });

  /** The same session id on another box, on a box this phone can't place, or
   *  from an older computer that names no box is no row of the Host's. */
  it("are told by the box, never by the session id alone", () => {
    for (const box_id of ["ssh:another", "this-laptop"]) {
      const rows = listed([laptop([session("s-1", { box_id })]), host(true, [session("s-1")])]);
      expect(rows.map((row) => row.from).sort()).toEqual([HOST.hubId, "SHA256:laptop"]);
    }
  });

  /** The Host's own row takes a computer's place only where that computer
   *  listed the session on this account: a Host that names another machine's
   *  session gets no place among that one's rows. */
  it("take a place only for a session the computer listed there", () => {
    const placed = (hubs: HubSessions[]) =>
      listed(hubs).filter((row) => row.from === HOST.hubId).map((row) => row.in);
    const own = host(true, [session("s-1")]);
    expect(placed([laptop([onBox("s-1")]), own])).toEqual(["Work"]);
    expect(placed([laptop([session("s-1")]), own])).toEqual([HOST.label]);
    expect(placed([laptop([onBox("s-1", { box_id: "ssh:another" })]), own])).toEqual([HOST.label]);
    expect(placed([own])).toEqual([HOST.label]);
  });

  /** A chat agent's row is on the computer: where it runs says whose it is. */
  it("include a chat agent that runs on the Host", () => {
    const chat = (runs_on?: string) => session("agent-1", { agent_chat: true, runs_on });
    const own = host(true, [session("agent-1", { agent_chat: true })]);
    const seats = { placements: { "agent-1": layout.placements["s-1"] }, desktop_order: ["Work"] };
    expect(listed([laptop([chat(BOX)]), own], [], seats).map((row) => row.from)).toEqual([HOST.hubId]);
    expect(listed([laptop([chat()]), own], [], seats)).toHaveLength(2);
  });

  /** Every row stands, placed or not (#3089). One no computer placed sits in
   *  its Host's group only where the Host lists it too, and once. */
  it("bring a row no computer placed home, in the Host's group where the Host lists it", () => {
    const unplaced: HubLayout = { placements: {}, desktop_order: ["Work"] };
    const computer = laptop([onBox("s-new")]);
    const alone = listed([computer], [], unplaced);
    expect(alone).toHaveLength(1);
    expect(alone[0].from).toBe("SHA256:laptop");
    expect(alone[0].in).toBeUndefined();
    const away = listed([computer, host(false, [session("s-new")])], [], unplaced);
    expect(away).toMatchObject([{ from: "SHA256:laptop", in: HOST.label, on: HOST.label }]);
    expect(away).toHaveLength(1);
  });

  /** One row, from whichever side can say what the agent does, the Host
   *  first, and never the one that hides an approval or a question the other
   *  sees. If neither can say, the Host's. */
  it("take their state from whoever can say it, and never hide a wait for the person", () => {
    type State = "working" | "waiting" | "blocked" | "input" | "unknown" | undefined;
    const said = (displayState: State) => (displayState ? { presentation: { displayState } } : {});
    const shown = (own: Partial<HubProbeSession>, computers: State, reachable = true) => {
      const hubs = [laptop([onBox("s-1", said(computers))]), host(reachable, [session("s-1", own)])];
      const { rows } = homeRows({ census: [], hubs, held, layout });
      expect(rows).toHaveLength(1);
      const { source, key } = rows[0].row;
      expect(key).toBe(heldRowKey(HOST, "s-1"));
      const from = source.kind === "hub" && source.hubId === HOST.hubId ? "host" : "computer";
      return [from, rows[0].displayState, openRequests(rows).length];
    };
    // The Host first, where it can say.
    expect(shown(said("working"), "waiting")).toEqual(["host", "working", 0]);
    expect(shown(said("working"), undefined)).toEqual(["host", "working", 0]);
    expect(shown(said(undefined), "working")).toEqual(["computer", "working", 0]);
    expect(shown(said(undefined), undefined)).toEqual(["host", undefined, 0]);
    // A wait for the person on either side is the one that shows.
    for (const wait of ["blocked", "input"] as const) {
      expect(shown(said(wait), "working")).toEqual(["host", wait, 1]);
      expect(shown(said("working"), wait)).toEqual(["computer", wait, 1]);
      expect(shown(said(undefined), wait)).toEqual(["computer", wait, 1]);
      expect(shown(said(wait), wait)).toEqual(["host", wait, 1]);
      expect(shown(said("working"), wait, false)).toEqual(["computer", wait, 1]);
    }
    // An ended session waits for nobody, whatever the computer still has. A
    // chat agent's row is always ready, and says it by its state.
    const ended = { lifecycle: "exited", ready: false };
    expect(shown(ended, "blocked")[0]).toBe("host");
    expect(shown({ presentation: { displayState: "exited" } }, "blocked")[0]).toBe("host");
    // A computer that can't observe the agent says nothing of it.
    expect(shown(said(undefined), "unknown")[0]).toBe("host");
  });

  /** Two computers list the Host, and only one sees the approval: that one's
   *  row shows, whichever answered first, hub answering or away. */
  it("show the approval that only one of two computers sees", () => {
    const at = (hubId: string, displayState?: "working" | "blocked"): HubSessions => ({
      ...laptop([onBox("s-1", displayState ? { presentation: { displayState } } : {})]),
      hubId,
    });
    const boxes = new Map(["SHA256:a", "SHA256:b"].map((id) => [id, new Map([[BOX, HOST]])] as const));
    for (const other of ["working", undefined] as const)
      for (const own of ["working", undefined] as const)
        for (const reachable of [true, false])
          for (const turn of [0, 1]) {
            const computers = [at("SHA256:a", other), at("SHA256:b", "blocked")];
            const hubs = [
              ...(turn ? computers.reverse() : computers),
              host(reachable, [session("s-1", own ? { presentation: { displayState: own } } : {})]),
            ];
            const { rows } = homeRows({ census: [], hubs, held: { ...held, boxes }, layout });
            expect(rows).toHaveLength(1);
            expect(rows[0].row.source).toMatchObject({ hubId: "SHA256:b" });
            expect(openRequests(rows)).toHaveLength(1);
          }
  });

  /** Pins, projects and seats are the person's, from a computer's sidebar:
   *  a row keeps them whichever hub brings it, also with that computer off. */
  it("keep the pin and the project the computer gave them", () => {
    const presentation = { displayState: "working", pinned: true, projectId: "p-7", projectName: "Dure" } as const;
    const computer = laptop([onBox("s-1", { presentation })]);
    const placed = (hubs: HubSessions[]) => {
      const { rows } = homeRows({ census: [], hubs, held, layout });
      return rows.map(({ pinned, projectId, projectName }) => ({ pinned, projectId, projectName }));
    };
    const own = session("s-1", { presentation: { displayState: "working", projectId: "other" } });
    const expected = [{ pinned: true, projectId: "p-7", projectName: "Dure" }];
    expect(placed([computer, host(true, [own])])).toEqual(expected);
    expect(placed([computer, host(false, [own])])).toEqual(expected);
    expect(placed([{ ...computer, reachable: false }, host(true, [own])])).toEqual(expected);
  });

  /** The computer goes silent and the app starts again: it lists nothing of
   *  the computer, and the Host's row stays where the person put it. */
  it("stay in place over a launch with the computer off", () => {
    const storage = new Map<string, string>();
    const memory = {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => void storage.set(key, value),
    };
    const presentation = { displayState: "working", pinned: true, pinOrder: 0, projectId: "p-7" } as const;
    const said = (session: Partial<HubProbeSession>) =>
      arrangementsOf({ census: [], hubs: [laptop([onBox("s-1", session)])], held });
    const paired = [{ id: "SHA256:laptop" }, { id: HOST.hubId }];
    createHostArrangements(memory).keep(said({ presentation }), paired);
    const started = (sessionId: string) =>
      homeRows(
        {
          census: [],
          hubs: [host(true, [session(sessionId)])],
          held,
          layout: { placements: {}, desktop_order: [] },
          arranged: createHostArrangements(memory).current(),
        },
      ).rows[0];
    expect(started("s-1")).toMatchObject({ pinned: true, pinOrder: 0, projectId: "p-7" });
    expect(started("s-2").pinned).toBeUndefined();
    // The same session id elsewhere is another agent: nothing is lent it.
    const { rows } = homeRows(
      { census: [], hubs: [laptop([session("s-1")])], held, layout, arranged: createHostArrangements(memory).current() },
    );
    expect(rows[0].pinned).toBeUndefined();
    // Unpinned on the computer, it is unpinned here from then on.
    const record = createHostArrangements(memory);
    record.keep(said({ presentation: { displayState: "working", projectId: "p-7" } }), paired);
    expect(started("s-1")).toMatchObject({ projectId: "p-7" });
    expect(started("s-1").pinned).toBeUndefined();
    expect(started("s-1").pinOrder).toBeUndefined();
    const [stored] = storage.keys();
    storage.set(stored, '[["k",7],3,["m",{"pinned":true}],["l",{"from":"a","pinned":"yes"}]]');
    expect([...record.current()]).toEqual([["l", { from: "a" }]]);
    // Forget this phone empties the storage: nothing of it is written back.
    storage.clear();
    expect([...record.current()]).toEqual([]);
    record.keep(said({ presentation: { displayState: "working" } }), paired);
    expect([...record.current().values()]).toEqual([{ from: "SHA256:laptop" }]);
  });

  /** What a computer lent goes with it: unpaired, or with the seat taken away
   *  there. Another computer's word is not touched by that. */
  it("give back a pin whose computer is unpaired or no longer seats the row", () => {
    const storage = new Map<string, string>();
    const record = createHostArrangements({
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => void storage.set(key, value),
    });
    const pinned = { presentation: { pinned: true } } as const;
    const now = (hubs: HubSessions[]) =>
      arrangementsOf({ census: [], hubs, held, arranged: record.current() });
    const keep = (hubs: HubSessions[], paired: string[]) => {
      record.keep(now(hubs), paired.map((id) => ({ id })));
      return [...record.current().values()];
    };
    const both = ["SHA256:laptop", "SHA256:studio"];
    expect(keep([laptop([onBox("s-1", pinned)])], both)).toEqual([{ from: "SHA256:laptop", pinned: true }]);
    // Silent, it stands; another computer that lists the row unseated says nothing of it.
    expect(keep([], both)).toHaveLength(1);
    const studio = { ...laptop([onBox("s-1")]), hubId: "SHA256:studio" };
    const onBoth: HeldAccounts = { ...held, boxes: new Map([...held.boxes, ["SHA256:studio", new Map([[BOX, HOST]])]]) };
    const kept = arrangementsOf({ census: [], hubs: [studio], held: onBoth, arranged: record.current() });
    expect([...kept.values()]).toEqual([{ from: "SHA256:laptop", pinned: true }]);
    // Its own computer lists it without one: the match stands, the pin goes.
    expect(keep([laptop([onBox("s-1")])], both)).toEqual([{ from: "SHA256:laptop" }]);
    keep([laptop([onBox("s-1", pinned)])], both);
    expect(keep([], ["SHA256:studio"])).toEqual([]);
  });

  /** Two computers give a row different pins and titles: the first by hub id,
   *  as their seats are merged, whichever answered first. */
  it("are arranged and named alike whichever of two computers answered first", () => {
    const at = (hubId: string, pinned: boolean, title: string): HubSessions => ({
      ...laptop([onBox("s-1", { session_name: title, presentation: { pinned, titleGiven: true } })]),
      hubId,
    });
    const boxes = new Map(["SHA256:a", "SHA256:b"].map((id) => [id, new Map([[BOX, HOST]])] as const));
    const [a, b] = [at("SHA256:a", true, "A's"), at("SHA256:b", false, "B's")];
    for (const hubs of [[a, b], [b, a]]) {
      const { rows } = homeRows(
        { census: [], hubs: [...hubs, host(true, [session("s-1")])], held: { ...held, boxes }, layout },
      );
      expect(rows.map((view) => [view.pinned, view.row.title])).toEqual([[true, "A's"]]);
    }
  });

  /** Two computers list the Host, and one, an older one, doesn't say whose the
   *  box is. Home lists one session of two computers once, as ever. */
  it("stay one row with a second computer that names no box", () => {
    const older: HubSessions = { ...laptop([onBox("s-1")]), hubId: "SHA256:older" };
    const chats = (hubId: string, runs_on?: string): HubSessions => ({
      ...laptop([session("agent-1", { agent_chat: true, runs_on })]),
      hubId,
    });
    const seats = { placements: { ...layout.placements, "agent-1": layout.placements["s-1"] }, desktop_order: ["Work"] };
    for (const reachable of [true, false]) {
      const own = host(reachable, [session("s-1"), session("agent-1", { agent_chat: true })]);
      const hubs = [laptop([onBox("s-1")]), older, chats("SHA256:older-2"), own];
      expect(listed(hubs, [], seats).filter((row) => row.key.includes("s-1"))).toHaveLength(1);
      // One that doesn't say where its chat agent runs, and one that does
      // and could not read that box yet.
      for (const second of [chats("SHA256:older"), chats("SHA256:unread", BOX)]) {
        const agents = [chats("SHA256:laptop", BOX), second, own];
        expect(listed(agents, [], seats).filter((row) => row.key.includes("agent-1"))).toHaveLength(1);
      }
    }
    // One that says the box is somebody else's, or has the session itself,
    // has a row of its own.
    const others = [
      { ...older, boxes: [{ box_id: BOX, user: "root", host_key_fingerprints: ["SHA256:key"] }] },
      { ...older, sessions: [session("s-1")] },
    ];
    for (const other of others)
      expect(listed([laptop([onBox("s-1")]), other, host(false, [session("s-1")])])).toHaveLength(2);
  });

  /** The phone's own server lists the session too, and no Host's hub has
   *  answered in this run: one row still, directly over SSH as ever. */
  it("are the row this phone's own server lists", () => {
    const rows = listed([laptop([onBox("s-1")])], [server("s-1")]);
    expect(rows.map((row) => row.from)).toEqual(["server-dev"]);
  });

  it("keeps menu actions on an SSH row when only the older computer offers them", () => {
    const computer = laptop([onBox("s-1", { presentation: { agentId: "agent", agentSettings: ["unknown"] } })]);
    const older = { ...laptop([onBox("s-1", { presentation: offers("agent") })]), hubId: "SHA256:older" };
    for (const hubs of [[computer, older], [older, computer]]) {
      const input = withSidebar(hubs, [server("s-1")]);
      const rows = buildUnifiedListing(input).groups.flatMap((group) => group.rows);
      expect(rows).toHaveLength(1);
      expect(rows[0].source.kind).toBe("ssh");
      expectMenu(input, rows[0], older.hubId, "agent");
    }
  });

  /** A rename on a computer never reaches the Host, which knows the name the
   *  agent was started with: the one row keeps the person's, hub answering,
   *  away and back, also from a computer that went silent. */
  it("keep the title a person gave on a computer", () => {
    const named = (hubs: HubSessions[]) =>
      buildUnifiedListing(withSidebar(hubs)).groups[0].rows[0].title;
    const renamed = onBox("s-1", { session_name: "Renamed here", presentation: { titleGiven: true } });
    const own = (reachable: boolean) => host(reachable, [session("s-1", { session_name: "Started as" })]);
    for (const reachable of [true, false, true]) {
      expect(named([laptop([renamed]), own(reachable)])).toBe("Renamed here");
      expect(named([own(reachable), laptop([renamed])])).toBe("Renamed here");
    }
    expect(named([{ ...laptop([renamed]), reachable: false }, own(true)])).toBe("Renamed here");
    // A second computer with a made-up title doesn't come between.
    const other = { ...laptop([onBox("s-1", { session_name: "Made up" })]), hubId: "SHA256:another" };
    expect(named([other, own(true), laptop([renamed])])).toBe("Renamed here");
  });

  /** The Host's name first, hub answering, away and back: a computer's title
   *  may be made up from the conversation. It names what the Host does not. */
  it("keep the Host's name, and take the computer's where the Host has none", () => {
    const named = (reachable: boolean, own: string | null) =>
      buildUnifiedListing(withSidebar([
        laptop([onBox("s-1", { session_name: "Laptop's" })]),
        host(reachable, [session("s-1", { session_name: own })]),
      ])).groups[0].rows[0].title;
    for (const reachable of [true, false, true]) {
      expect(named(reachable, "Host's")).toBe("Host's");
      expect(named(reachable, null)).toBe("Laptop's");
    }
  });

  /** A name on another machine's session of the same id names nothing here. */
  it("take no name from a session that is not theirs", () => {
    const title = (box: Partial<HubProbeSession>) =>
      buildUnifiedListing({
        census: [],
        hubs: [laptop([session("s-1", { session_name: "Another's", ...box })]), host(true, [session("s-1")])],
        held,
        layout: { placements: {}, desktop_order: [] },
      }).groups[0].rows[0].title;
    const given = { presentation: { titleGiven: true } } as const;
    expect(title({ box_id: "ssh:another", ...given })).toBe("s-1");
    expect(title({ box_id: BOX })).toBe("Another's");
    const elsewhere = laptop([onBox("s-1", { box_id: "ssh:another", presentation: { pinned: true } })]);
    expect([...arrangementsOf({ census: [], hubs: [elsewhere], held })]).toEqual([]);
  });

  /** With neither opening, what the computer says now comes before what the
   *  Host's hub said last. */
  it("come before the Host's last word while its hub is away", () => {
    const ended = laptop([onBox("s-1", { lifecycle: "exited", ready: false })]);
    expect(listed([host(false, [session("s-1")]), ended]).map((row) => row.from)).toEqual(["SHA256:laptop"]);
  });

  /** A Host set up again: the old pairing is still on the phone, and each
   *  session is one row, from the hub that answers. */
  it("are one row when the account is paired twice", () => {
    const again: HubSessions = { ...host(true, [session("s-1")]), hubId: "SHA256:host-again" };
    const twice: HeldAccounts = { ...held, hubs: new Map([...held.hubs, ["SHA256:host-again", HOST]]) };
    const { rows } = homeRows(
      { census: [], hubs: [laptop([onBox("s-1")]), host(false, [session("s-1")]), again], held: twice, layout },
    );
    expect(rows.map((view) => view.row.source.kind === "hub" && view.row.source.hubId)).toEqual([
      "SHA256:host-again",
    ]);
  });
});

/** An agent on a full Host's account is one agent to what the person saw,
 * whichever hub its screen came from (`seenResults.ts`). */
describe("an agent's screen on a full Host's account", () => {
  const now = Date.now();
  const chat = (activityAt: number, overrides: Partial<HubProbeSession> = {}) =>
    session("agent-1", {
      agent_chat: true,
      presentation: {
        displayState: "waiting",
        kind: "agent",
        activityAt,
        read: { terminalEpoch: "count-1", turns: 3 },
      },
      ...overrides,
    });

  it("is seen as one agent, whichever hub that came from", () => {
    const model = {
      census: [],
      hubs: [laptop([chat(now - 80_000, { runs_on: BOX })]), host(true, [chat(now - 60_000)])],
      held,
    };
    const keys = ["SHA256:laptop", HOST.hubId].map((id) =>
      agentOnScreen(
        {
          kind: "agent-chat",
          source: { kind: "hub", id, boxId: "this-laptop" },
          session: { session_id: "agent-1", workspace_id: "" },
        },
        (hubId, sessionId) => heldAgentKey(model, hubId, sessionId),
      ),
    );
    expect(keys[0]).toBeDefined();
    expect(keys[1]).toBe(keys[0]);
  });
});
