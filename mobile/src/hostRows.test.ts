/**
 * A full Host's own hub's rows on home (#2247): keyed by its account, never
 * merged with another machine's, the phone's own SSH rows for that account
 * shown only while the hub is out of reach, and rows no computer placed in
 * the Host's own group.
 */
import { describe, expect, it } from "vitest";

import {
  allSessionRows,
  buildUnifiedListing,
  hubKnowing,
  type HubSessions,
  pasteRoutes,
} from "./allSessions";
import type { CensusRow } from "./census";
import type { Holder } from "./hostAccounts";
import { homeRows, recentlyFinished } from "./homeProjection";
import type { HubLayout, HubProbeSession } from "./ipc";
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

const held = new Map([["server-dev", HOST]]);
const noLayout: HubLayout = { placements: {}, desktop_order: [] };

describe("a full Host's own hub's rows", () => {
  /** A Host's hub that names a session id a computer lists is no computer:
   *  the two are two rows, and the Host's word touches only its own. */
  it("never merge with another machine's rows of the same session id", () => {
    const listing = buildUnifiedListing({
      census: [],
      hubs: [
        laptop([session("s-1", { session_name: "Laptop's agent" })]),
        host(true, [session("s-1", { session_name: "Host's agent" })]),
      ],
      layout: { placements: { "s-1": { desktop: "Work", project: "", order: 0 } }, desktop_order: ["Work"] },
    });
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
    const groups = buildUnifiedListing({
      census: [],
      hubs: [host(true, [session("s-placed"), session("s-new")]), other],
      layout: placed,
    }).groups;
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
        Date.now(),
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
      Date.now(),
    );
    const laptopRow = rows.find((row) => row.row.source.kind === "hub" && !row.row.source.holder);
    expect(laptopRow?.displayState).toBeUndefined();
  });

  /** Only a computer's app answers what a computer knows: a Host's hub is
   *  never asked for a session's repository or settings. */
  it("are never the hub a computer's question goes to", () => {
    const hubs = [host(true, [session("s-1")]), laptop([session("s-1")])];
    expect(hubKnowing(hubs, "s-1")).toBe("SHA256:laptop");
    expect(hubKnowing([host(true, [session("s-1")])], "s-1")).toBeUndefined();
  });

  /** A switch to the phone's own SSH rows and back keeps a dismissed result
   *  dismissed: the Host's cards come from its own hub alone, under one key. */
  it("keep a dismissed result dismissed across a switch to SSH and back", () => {
    const now = Date.now();
    const finished = session("s-1", {
      conversation: true,
      presentation: { displayState: "waiting", activityAt: now - 60_000, kind: "agent" },
    });
    const cards = (reachable: boolean, seen: ReadonlyMap<string, number> = new Map()) =>
      recentlyFinished(
        homeRows(
          { census: [server("s-1")], hubs: [host(reachable, [finished])], held, layout: noLayout },
          now,
        ).rows,
        now,
        seen,
      );

    const [card] = cards(true);
    expect(card?.source).toMatchObject({ kind: "hub", hubId: HOST.hubId });
    // The person dismisses it, as `SeenResultsRecord.dismiss` records it.
    const seen = new Map([[card.key, now]]);
    expect(cards(true, seen)).toEqual([]);
    // The hub stops answering: the SSH row shows, and makes no card.
    expect(cards(false, seen)).toEqual([]);
    // The hub answers again: the same card, still dismissed.
    expect(cards(true).map((back) => back.key)).toEqual([card.key]);
    expect(cards(true, seen)).toEqual([]);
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
