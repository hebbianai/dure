/**
 * Home: the Work list (#3089), checked for what it draws from what the
 * computers send, and for what it refuses to say.
 *
 * Some numbers this phone has no source for — an age a census row never
 * carried, a count of approvals waiting — would read as measured. Those
 * absences are the point of several of these tests.
 */

import { AGENT_STATUS_MARK, agentStatusMarkData } from "@/lib/agents/agentStatusMark";
import type { PendingApproval } from "@/lib/agents/approvalRequest";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { RecentSource } from "@/lib/team/recentConversations";
import { recentKey } from "@/lib/team/recentConversations";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CensusRow } from "./census";
import { ipc, type HubLayout, type HubProbe, type HubProbeSession } from "./ipc";
import { createSessionCensus } from "./sessionCensus";
import { createHomeListing } from "./homeListing";
import { hubListing } from "./hubs";
import type { RemoteSession } from "./sessions";
import { type CensusActions, type CensusModel, renderHomeScreen } from "./censusView";
import { readAppStore } from "./appStore";
import { t } from "./i18n";
import { turnClock } from "./computerClock";
import { followWorkingMinutes } from "./workingTurn";
import { placeId } from "./personalPlaces";
import { NEW_CARD_HOLD_MS } from "./requestPress";

const NOW = 1_700_000_000_000;
const MINUTE = 60_000;

function remote(sessionId: string, overrides: Partial<RemoteSession> = {}): RemoteSession {
  return {
    session_id: sessionId,
    session_name: sessionId,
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
    ...overrides,
  };
}

function censusRow(
  sessionId: string,
  overrides: Partial<RemoteSession> = {},
  reachable = true,
): CensusRow {
  return {
    serverId: "srv-1",
    serverLabel: "Gate1",
    reachable,
    session: remote(sessionId, overrides),
  };
}

function hubSession(sessionId: string, overrides: Partial<HubProbeSession> = {}): HubProbeSession {
  return {
    ...remote(sessionId),
    launch_program: null,
    box_id: "this-laptop",
    box_label: "맥북",
    ...overrides,
  };
}

/** An agent its computer names, in the state it reports, last active
 * `minutesAgo`. */
function agent(
  id: string,
  displayState: string,
  minutesAgo?: number,
  overrides: Partial<HubProbeSession> = {},
): HubProbeSession {
  return hubSession(id, {
    ...overrides,
    presentation: {
      agentId: `agent-${id}`,
      kind: "agent",
      displayState: displayState as never,
      projectName: "Dure",
      ...(minutesAgo === undefined ? {} : { activityAt: NOW - minutesAgo * MINUTE }),
      ...overrides.presentation,
    },
  });
}

function layout(placements: HubLayout["placements"], order: string[]): HubLayout {
  return { placements, desktop_order: order };
}

const noActions: CensusActions = {
  open: () => {},
  pair: () => {},
  settings: () => {},
  refresh: () => {},
  hold: () => {},
};

function model(overrides: Partial<CensusModel> = {}): CensusModel {
  return {
    census: [],
    hubs: [],
    layout: layout({}, []),
    failures: [],
    busy: false,
    emptyMessage: t("실행 중인 세션이 없습니다"),
    ...overrides,
  };
}

/** One computer, "맥북", answering with `sessions`. */
function onLaptop(sessions: HubProbeSession[], reachable = true): Partial<CensusModel> {
  return { hubs: [{ hubId: "h1", hubLabel: "맥북", reachable, sessions }] };
}

/** What an agent said to the person, by its id, as its computer keeps it. */
function said(
  id: string,
  text: string,
  minutesAgo: number,
  patch: Partial<TeamRecentConversation> = {},
): TeamRecentConversation {
  return {
    conversation: `cnv-${id}`,
    kind: "dm",
    with: [{ principal: `prn-${id}`, kind: "agent", agentId: `agent-${id}`, name: id }],
    newest: { seq: 4, atMs: NOW - minutesAgo * MINUTE, author: `prn-${id}`, text, files: 0 },
    unread: 0,
    lastReadSeq: 4,
    ...patch,
  };
}

function inbox(rows: TeamRecentConversation[]): RecentSource[] {
  return [{ id: "h1", label: "맥북", reachable: true, readAtMs: NOW, rows }];
}

/** What agents on the server "build-01" said, as the computer "맥북" reaches it. */
function onServer(rows: TeamRecentConversation[]): RecentSource {
  return { id: placeId("h1", "build-1"), label: "build-01", reachable: true, readAtMs: NOW, rows };
}

const ONE_DESKTOP = {
  census: [censusRow("s-1")],
  layout: layout({ "s-1": { desktop: "Workspace", project: "agent-ide", order: 0 } }, [
    "Workspace",
  ]),
};

const opens = (screen: HTMLElement) => [...screen.querySelectorAll<HTMLButtonElement>(".work-row__open")];
const names = (root: ParentNode) =>
  [...root.querySelectorAll(".work-row__name")].map((name) => name.textContent);
const rowOf = (screen: HTMLElement, sessionId: string) =>
  screen.querySelector(`[data-session-id="${sessionId}"]`)?.closest("li");

beforeEach(() => {
  vi.spyOn(Date, "now").mockReturnValue(NOW);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("home", () => {
  it("hides unanswered-server cards without removing sessions", () => {
    const screen = renderHomeScreen(model({
      ...ONE_DESKTOP,
      failures: [{ serverId: "offline", serverLabel: "Offline server", message: "연결하지 못했습니다", detail: "connection refused" }],
    }), noActions);
    expect(screen.querySelector(".failures")).toBeNull();
    expect(screen.textContent).not.toContain("Offline server");
    expect(screen.textContent).not.toContain("connection refused");
    expect(opens(screen)).toHaveLength(1);
  });

  /**
   * A census row carries no time and no pending approvals. Drawing either
   * would be the screen counting something nobody asked it to count.
   */
  it("prints no age and no pending count it was never given", () => {
    const screen = renderHomeScreen(model(ONE_DESKTOP), noActions);
    const text = screen.textContent ?? "";

    expect(screen.querySelector(".work-row__time")).toBeNull();
    for (const claim of ["대기", "8분", "waiting", "pending"]) {
      expect(text).not.toContain(claim);
    }
  });

  it("draws no wordmark, Space strip, gear or floating +", () => {
    const screen = renderHomeScreen(model(ONE_DESKTOP), noActions);
    for (const gone of [".home__header", ".tabs", ".tab", ".fab", ".home__view-options", ".talks", ".finished", ".needs-you"])
      expect(screen.querySelector(gone)).toBeNull();
    expect(screen.textContent).not.toContain("Workspace");
  });

  /**
   * The gesture that replaced the freshness button. It draws nothing until a
   * finger opens it, and the loader appears only for a census that is actually
   * running — a settled screen holding a `role="status"` loader would announce
   * a wait that is not happening.
   */
  it("keeps the pull strip shut and silent until a census runs", () => {
    const idle = renderHomeScreen(model(ONE_DESKTOP), noActions);
    expect(idle.querySelector(".home__pull")).not.toBeNull();
    expect(idle.querySelector(".home__pull .dure-loader")).toBeNull();

    const busy = renderHomeScreen(model({ ...ONE_DESKTOP, busy: true }), noActions);
    expect(busy.querySelector(".home__pull--busy .dure-loader")).not.toBeNull();
  });

  /**
   * VoiceOver claims one-finger drags for its own navigation, so a person
   * using it needs another way to ask again than the pull.
   */
  it("asks again without the pull, and not twice at once", () => {
    const refresh = vi.fn();
    const screen = renderHomeScreen(model(ONE_DESKTOP), { ...noActions, refresh });

    const again = screen.querySelector<HTMLButtonElement>(".home__refresh");
    expect(again?.textContent).toBe(t("다시 확인"));
    again?.click();
    expect(refresh).toHaveBeenCalledOnce();

    const busy = renderHomeScreen(model({ ...ONE_DESKTOP, busy: true }), noActions);
    expect(busy.querySelector<HTMLButtonElement>(".home__refresh")?.disabled).toBe(true);
  });

  it("puts the server keys that wait on the person above the rows, in their own list", () => {
    const screen = renderHomeScreen(
      model({
        hubs: [{
          hubId: "h1",
          hubLabel: "맥북",
          reachable: true,
          sessions: [agent("a", "working", 2)],
          keyAsks: [{
            host_id: "host-1",
            host_label: "Build box",
            name: "db.example",
            key_type: "ssh-ed25519",
            fingerprint: "SHA256:key",
            since: "2026-12-15T03:01:00Z",
            asked_by: "a",
            plain: true,
          }],
        }],
      }),
      noActions,
    );
    const lists = [...screen.querySelectorAll<HTMLElement>(".home__body ul.work-rows")];
    expect(lists.map((list) => list.dataset.list)).toEqual(["keys", "rest"]);
    expect(lists[0].querySelector(".key-ask")).not.toBeNull();
  });
});

describe("rows", () => {
  const OFFLINE = onLaptop([hubSession("s-9")], false);

  it("keeps an unreachable computer's row listed but shut, without an error card", () => {
    const open = vi.fn();
    const screen = renderHomeScreen(model(OFFLINE), { ...noActions, open });

    const row = opens(screen)[0];
    expect(row?.disabled).toBe(true);
    expect(screen.querySelector(".failures")).toBeNull();
    row?.click();
    expect(open).not.toHaveBeenCalled();
  });

  it.each([OFFLINE, { census: [censusRow("s-1", {}, false)] }])(
    "does not open a menu from an unreachable row's long press",
    (offline) => {
      vi.useFakeTimers();
      const hold = vi.fn();
      const screen = renderHomeScreen(model(offline), { ...noActions, hold });
      opens(screen)[0]?.dispatchEvent(new Event("pointerdown"));
      vi.advanceTimersByTime(600);
      expect(hold).not.toHaveBeenCalled();
    },
  );

  it("opens the row's menu from a long press on a row that answers", () => {
    vi.useFakeTimers();
    const hold = vi.fn();
    const screen = renderHomeScreen(model(onLaptop([agent("a", "working", 2)])), { ...noActions, hold });
    document.body.append(screen);
    try {
      const row = opens(screen)[0]!;
      // jsdom has no pointer to capture.
      row.setPointerCapture = () => {};
      row.dispatchEvent(new Event("pointerdown"));
      vi.advanceTimersByTime(600);
      expect(hold).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "a" }), expect.anything());
    } finally {
      screen.remove();
    }
  });

  it("keeps unreachable SSH rows visible but shut", () => {
    const screen = renderHomeScreen(
      model({ census: [censusRow("s-1", {}, false), censusRow("s-2", {}, false)] }),
      noActions,
    );

    // The rows are on screen — that is the whole point of remembering them.
    expect(names(screen).sort()).toEqual(["s-1", "s-2"]);
    for (const open of opens(screen)) expect(open.disabled).toBe(true);
    expect(screen.textContent).not.toContain("닿을 수 없습니다");
  });

  it("shuts only the unreachable row among rows that answer", () => {
    const open = vi.fn();
    const screen = renderHomeScreen(
      model({ census: [censusRow("s-1"), censusRow("s-2", {}, false)] }),
      { ...noActions, open },
    );

    const live = screen.querySelector<HTMLButtonElement>('[data-session-id="s-1"]');
    const dead = screen.querySelector<HTMLButtonElement>('[data-session-id="s-2"]');
    expect(live?.disabled).toBe(false);
    expect(dead?.disabled).toBe(true);
    dead?.click();
    expect(open).not.toHaveBeenCalled();
    live?.click();
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ kind: "ssh", serverLabel: "Gate1" }));
  });

  /**
   * Greying a row out without a reason reads as a dead session or a stuck
   * app. A session that is not ready yet keeps its real state on its mark
   * and its lifecycle word leads its line.
   */
  it("says why a session that cannot be attached yet is shut, with its real state", () => {
    const screen = renderHomeScreen(
      model(onLaptop([hubSession("s-9", { ready: false, lifecycle: "starting" })])),
      noActions,
    );
    const row = rowOf(screen, "s-9");
    expect(row?.querySelector<HTMLButtonElement>(".work-row__open")?.disabled).toBe(true);
    expect(row?.querySelector(".work-row__state")?.textContent).toContain("starting");
    expect(row?.querySelector(".session-row__badge")?.getAttribute("aria-label")).toBe(t("common.connecting"));
  });

  /**
   * The row's job is to say which agent is sitting there. Borrowing Claude's
   * mark for a Codex session would make it name the wrong one.
   */
  it("does not lend the Claude mark to another provider", () => {
    const claude = renderHomeScreen(model(ONE_DESKTOP), noActions);
    const codex = renderHomeScreen(
      model({ ...ONE_DESKTOP, census: [censusRow("s-1", { provider_id: "codex-cli" })] }),
      noActions,
    );

    expect(claude.querySelector(".work-row__lead .session-row__provider")).not.toBeNull();
    expect(codex.querySelector(".session-row__provider--claude")).toBeNull();
    expect(codex.querySelector(".session-row__provider--codex")).not.toBeNull();
  });

  /**
   * A muted agent is quiet on purpose. Without a sign the quiet reads as
   * idle, so the row carries the desktop's bell-off, from its computer's own
   * word for it and only then.
   */
  it("marks an agent its computer says is muted, and no other", () => {
    const home = (presentation: HubProbeSession["presentation"]) =>
      renderHomeScreen(model(onLaptop([{ ...hubSession("s-9"), presentation }])), noActions);

    const sign = home({ kind: "agent", notificationsMuted: true })
      .querySelector(".work-row__state > .session-row__muted:first-child");
    expect(sign?.getAttribute("role")).toBe("img");
    expect(sign?.getAttribute("aria-label")).toBe(t("agentSetting.notifications.mutedMarker"));
    expect(home({ kind: "agent" }).querySelector(".session-row__muted")).toBeNull();
    expect(home(null).querySelector(".session-row__muted")).toBeNull();
  });

  /**
   * #1329: an agent kept on its account wears the menu's lock before its
   * held line instead of "(kept on this account)", which a phone row always
   * cut. Another organization stays words: it says why there is no move.
   */
  it("marks a held agent's pin with the lock, and keeps an organization's reason in words", () => {
    const held = (heldReason: string) =>
      renderHomeScreen(
        model(onLaptop([{
          ...hubSession("s-9"),
          presentation: {
            kind: "agent",
            displayState: "error",
            continuesAtMs: NOW + 600_000,
            heldReason,
            heldAccount: "Work",
          } as HubProbeSession["presentation"],
        }])),
        noActions,
      );

    const pinned = held("pinned").querySelector(".work-row__state > .session-row__field:first-child");
    const lock = pinned?.firstElementChild;
    expect(lock?.classList.contains("session-row__pinned")).toBe(true);
    expect(lock?.getAttribute("role")).toBe("img");
    expect(lock?.getAttribute("aria-label")).toBe(t("agentSetting.recoveryPin.marker"));
    expect(pinned?.textContent).toMatch(/^Waiting until .+ on Work$/);

    const organization = held("other_organization");
    expect(organization.querySelector(".session-row__pinned")).toBeNull();
    expect(organization.querySelector(".work-row__state > .session-row__field")?.textContent).toMatch(
      /^Waiting until .+ on Work \(no other account in its organization\)$/,
    );
  });

  it("shows the loader in the mark of the row this phone is opening", () => {
    const screen = renderHomeScreen(
      model({ ...onLaptop([agent("a", "working", 2), agent("b", "waiting", 3)]), opening: "a" }),
      noActions,
    );
    expect(rowOf(screen, "a")?.querySelector(".work-row__lead .dure-loader")).not.toBeNull();
    expect(rowOf(screen, "b")?.querySelector(".dure-loader")).toBeNull();
  });
});

describe("the Work list", () => {
  /** Each list of rows under the body, as its name and its rows' names. */
  const lists = (screen: HTMLElement) =>
    [...screen.querySelectorAll<HTMLElement>(".home__body ul.work-rows")].map((list) => [
      list.dataset.list,
      ...names(list),
    ]);
  /** The headings as they read, each with whether it is open. */
  const headings = (screen: HTMLElement) =>
    [...screen.querySelectorAll<HTMLElement>(".home__body .work-fold")].map((heading) => [
      heading.textContent,
      heading.getAttribute("aria-expanded"),
    ]);
  const inProject = (project: string, pinned = false) => ({
    presentation: { projectName: project, ...(pinned ? { pinned: true } : {}) },
  });

  afterEach(() => localStorage.clear());

  it("keeps the selected conversation in Finished, folded by default even as the only group", () => {
    const key = recentKey("h1", "cnv-done");
    const openTalk = vi.fn();
    const draw = (search?: { query: string }) => renderHomeScreen(model({
      ...onLaptop([agent("done", "waiting", 1, { presentation: { settledAtMs: NOW - 1440 * MINUTE } })]),
      current: { talk: key }, said: inbox([said("done", "Published", 1440)]), search,
    }), { ...noActions, openTalk }, NOW);
    const screen = draw();
    const heading = screen.querySelector<HTMLButtonElement>('[data-group="finished"]');
    expect(heading?.getAttribute("aria-expanded")).toBe("false");
    expect(heading?.textContent).toContain(t("work.list.finished.label"));
    expect(heading?.textContent).toContain("1");
    expect(screen.querySelector<HTMLElement>('[data-list="finished"]')?.hidden).toBe(true);
    expect(opens(draw({ query: "Published" }))[0]?.getAttribute("aria-current")).toBe("true");
    heading?.click();
    expect(heading?.getAttribute("aria-expanded")).toBe("true");
    expect(headings(draw())).toEqual([[t("work.list.finished.label"), "true"]]);
    expect(openTalk).not.toHaveBeenCalled();
    expect(opens(screen)[0].getAttribute("aria-current")).toBe("true");
    opens(screen)[0].click();
    expect(openTalk).toHaveBeenCalledWith(expect.objectContaining({ key }));
  });

  it("schedules just the next change for 300 rows, with no deadline for rows that cannot fold", () => {
    const ids = Array.from({ length: 300 }, (_, i) => String(i));
    const settled = vi.fn((): number | undefined => NOW - 1439 * MINUTE);
    const finishAt = vi.fn();
    const draw = (now: number) => renderHomeScreen(model({
      ...onLaptop(ids.map((id) => {
        const session = agent(id, "waiting", 0);
        Object.defineProperty(session.presentation, "settledAtMs", { enumerable: true, get: settled });
        return session;
      })),
      said: inbox(ids.map((id) => said(id, "Published", 1439))),
    }), { ...noActions, finishAt }, now);
    const screen = draw(NOW);
    expect(opens(screen)).toHaveLength(300);
    expect(finishAt.mock.calls).toEqual([[NOW + MINUTE]]);
    expect(settled).toHaveBeenCalledTimes(300);
    const folded = draw(NOW + MINUTE);
    expect(headings(folded)[0][0]).toContain("300");
    expect(opens(folded)).toHaveLength(0);
    expect(finishAt).toHaveBeenLastCalledWith(undefined);
    settled.mockReturnValue(undefined);
    draw(NOW);
    expect(finishAt).toHaveBeenLastCalledWith(undefined);
  });

  it("puts what waits on top, then the pins, each project by name and the rows of none, under their headings", () => {
    const screen = renderHomeScreen(
      model(onLaptop([
        agent("a", "waiting", 5, inProject("web-app")),
        agent("pin", "working", 30, inProject("web-app", true)),
        agent("b", "working", 1, inProject("data-pipeline")),
        agent("asks", "input", 9, inProject("web-app", true)),
        agent("loose", "working", 2, inProject("")),
      ])),
      noActions,
    );
    expect(lists(screen)).toEqual([
      // A pinned one that waits stands with what waits.
      ["top", "asks"],
      ["pinned", "pin"],
      ["project:data-pipeline", "b"],
      ["project:web-app", "a"],
      ["other", "loose"],
    ]);
    expect(headings(screen)).toEqual([
      [t("spaces.pane.pinned"), "true"],
      ["data-pipeline", "true"],
      ["web-app", "true"],
      [t("work.row.other"), "true"],
    ]);
    // Each heading stands right over its rows; what waits has none.
    const top = screen.querySelector('ul[data-list="top"]');
    expect(top?.previousElementSibling?.matches(".work-fold")).toBe(false);
    for (const heading of screen.querySelectorAll<HTMLElement>(".work-fold"))
      expect((heading.nextElementSibling as HTMLElement).dataset.list).toBe(heading.dataset.group);
  });

  it("draws no heading while one project holds every row and nothing is pinned", () => {
    const screen = renderHomeScreen(
      model(onLaptop([agent("a", "working", 1), agent("asks", "input", 3)])),
      noActions,
    );
    expect(screen.querySelector(".work-fold")).toBeNull();
    expect(lists(screen)).toEqual([["rest", "asks", "a"]]);
  });

  it("folds a group at its heading, says how many it holds, and keeps it folded", () => {
    const census = model(onLaptop([
      agent("a", "working", 5, inProject("web-app")),
      agent("b", "working", 1, inProject("web-app")),
      agent("c", "working", 2, inProject("docs")),
    ]));
    const screen = renderHomeScreen(census, noActions);
    const heading = (from: HTMLElement) => from.querySelector<HTMLElement>('.work-fold[data-group="project:web-app"]')!;
    const rows = (from: HTMLElement) => from.querySelector<HTMLElement>('ul[data-list="project:web-app"]')!;
    expect(rows(screen).hidden).toBe(false);
    heading(screen).click();
    expect(rows(screen).hidden).toBe(true);
    expect(headings(screen)).toEqual([
      ["docs", "true"],
      ["web-app2", "false"],
    ]);
    // Drawn again, as when the app opens again.
    const again = renderHomeScreen(census, noActions);
    expect(rows(again).hidden).toBe(true);
    expect(headings(again)).toEqual([
      ["docs", "true"],
      ["web-app2", "false"],
    ]);
    heading(again).click();
    expect(rows(again).hidden).toBe(false);
    expect(headings(renderHomeScreen(census, noActions))).toEqual([
      ["docs", "true"],
      ["web-app", "true"],
    ]);
  });

  it("stands a lead's worker under it, in by a step", () => {
    const screen = renderHomeScreen(
      model(onLaptop([
        agent("worker", "working", 1, { presentation: { managerAgentId: "agent-lead" } }),
        agent("lead", "working", 30),
        agent("solo", "working", 2),
      ])),
      noActions,
    );
    expect(lists(screen)).toEqual([["rest", "lead", "worker", "solo"]]);
    expect([...screen.querySelectorAll(".work-row--under .work-row__name")].map((name) => name.textContent)).toEqual([
      "worker",
    ]);
  });

  it("puts what waits for the person first, then the newest words", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("quiet", "waiting", 1), agent("spoke", "waiting", 50), agent("asks", "input", 90)]),
        said: inbox([said("spoke", "Done with the tests.", 20)]),
      }),
      noActions,
    );
    expect(names(screen)).toEqual(["asks", "spoke", "quiet"]);
    expect(rowOf(screen, "asks")?.classList.contains("work-row--waits")).toBe(true);
    expect(rowOf(screen, "spoke")?.classList.contains("work-row--waits")).toBe(false);
  });

  it("names the current account, never a pending switch or a guess for a missing observation", () => {
    const screen = renderHomeScreen(model(onLaptop([
      agent("a", "waiting", 1, { presentation: { pinned: true, account: { label: "Team", pending: { label: "Next" } } } }),
      agent("b", "waiting", 2, { presentation: { account: {} } }),
      agent("c", "waiting", 3),
    ])), noActions);
    const label = (name: string) => rowOf(screen, name)?.querySelector(".work-row__account")?.textContent;
    expect(label("a")).toBe("Team");
    expect(rowOf(screen, "a")?.querySelector(".work-row__head .work-row__account")).toBeNull();
    expect(rowOf(screen, "a")?.querySelector(".work-row__facts")?.textContent).toBe(
      t(AGENT_STATUS_MARK.waiting.labelKey) + "Team",
    );
    expect(label("b")).toBe(t("account.default"));
    expect(label("c")).toBeUndefined();
  });

  it("names the row's agent, when its newest words came, and the words on one line", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("a", "waiting", 90)]),
        said: inbox([said("a", "Two ways\n  to fix it.", 20)]),
      }),
      noActions,
    );
    const row = rowOf(screen, "a")!;
    expect(row.querySelector(".work-row__name")?.textContent).toBe("a");
    expect(row.querySelector(".work-row__time")?.textContent).toBe(t("work.time.minutes", { n: 20 }));
    expect(row.querySelector(".work-row__words")?.textContent).toBe("Two ways to fix it.");
  });

  it("names the server on a server's rows, and only when on this computer's", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("a", "waiting", 90)]),
        said: [...inbox([said("a", "Here.", 3)]), onServer([said("far", "There.", 2)])],
      }),
      noActions,
    );
    const time = (name: string) =>
      [...screen.querySelectorAll(".work-row, .work-approval")]
        .find((row) => row.querySelector(".work-row__name")?.textContent === name)
        ?.querySelector(".work-row__time")?.textContent;
    expect(time("far")).toBe(`build-01 · ${t("work.time.minutes", { n: 2 })}`);
    expect(time("a")).toBe(t("work.time.minutes", { n: 3 }));
    const where = [...screen.querySelectorAll(".work-row__where")].map((name) => name.textContent);
    expect(where).toEqual(["build-01"]);
    // Its parts stand beside the agent's name, so the server's is the one cut.
    expect(screen.querySelector(".work-row__where")?.parentElement?.classList).toContain("work-row__time--server");
  });

  it("says once that a row of a name another computer shares is a server's", () => {
    const far = said("a", "There.", 2, {
      conversation: "cnv-far",
      with: [{ principal: "prn-far", kind: "agent", agentId: "agent-far", name: "a" }],
    });
    const screen = renderHomeScreen(
      model({ ...onLaptop([agent("a", "waiting", 90)]), said: [...inbox([said("a", "Here.", 3)]), onServer([far])] }),
      noActions,
    );
    const rows = [...screen.querySelectorAll(".work-row")];
    expect(rows).toHaveLength(2);
    const runsOn = (row: Element) => row.querySelector(".session-row__field")?.textContent;
    const where = (row: Element) => row.querySelector(".work-row__where")?.textContent;
    const server = rows.filter((row) => where(row) !== undefined);
    const own = rows.filter((row) => where(row) === undefined);
    expect(server.map(where)).toEqual(["build-01"]);
    expect(server.map(runsOn)).toEqual([undefined]);
    expect(own.map(runsOn)).toEqual([t("agents.row.runsOn", { location: "맥북" })]);
  });

  it("says a conversation's agent works now in place of its newest words, unless a message waits", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("busy", "working", 30), agent("asks", "working", 40), agent("rests", "waiting", 50)]),
        said: inbox([said("busy", "On it.", 5), said("asks", "A or B?", 6, { unread: 1, lastReadSeq: 3 }), said("rests", "Done.", 7)]),
      }),
      noActions,
    );
    const words = (id: string) => rowOf(screen, id)?.querySelector(".work-row__words")?.textContent;
    expect(words("busy")).toBe(t(AGENT_STATUS_MARK.working.labelKey));
    expect(words("asks")).toBe("A or B?");
    expect(words("rests")).toBe("Done.");
  });

  it("never calls unconfirmed progress working beside an account or an unread message", () => {
    const presentation = { account: { label: "Team" }, progressUnconfirmed: true as const };
    const screen = renderHomeScreen(model({
      ...onLaptop([agent("seen", "working", 20, { presentation }), agent("new", "working", 10, { presentation })]),
      said: inbox([said("seen", "Read", 2), said("new", "Check it", 1, { unread: 1, lastReadSeq: 3 })]),
    }), noActions, NOW);
    for (const id of ["seen", "new"]) {
      const text = rowOf(screen, id)?.textContent;
      expect(text).toContain("Team");
      expect(text).toContain("Progress unconfirmed");
      expect(text).not.toContain("Working");
    }
    expect(rowOf(screen, "new")?.textContent).toContain("Check it");
  });

  const computer = { id: "h1", box_label: "Laptop", endpoint: "qa", relay_offered: false };
  const answer = (now_unix_ms: unknown, sessions = [agent("busy", "working", 20, {
    presentation: { workingSinceMs: NOW - 2 * MINUTE },
  })]) => ({
    ...computer, now_unix_ms, sessions, layout: null, unreachable: [], device_label: "Phone",
    layout_note: null, direct_pairing: null, direct_pairing_error: null,
  }) as HubProbe;

  it.each([-10, 10])("reads the computer clock with a phone offset of %i minutes and no time without it", (offset) => {
    const phone = NOW + offset * MINUTE;
    vi.mocked(Date.now).mockReturnValue(phone);
    const words = (time: unknown) => {
      const hubs = [hubListing(computer, answer(time))];
      const screen = renderHomeScreen(model({ hubs }), noActions, phone);
      return rowOf(screen, "busy")?.querySelector(".work-row__words")?.textContent;
    };
    expect(words(NOW)).toBe("Working · 2 min");
    expect(words(NOW - 2 * MINUTE)).toBe("Working");
    for (const odd of [undefined, null, "42", -1, 0, 1.5, Number.NaN, Infinity, 8_640_000_000_000_001])
      expect(words(odd)).toBe("Working");
  });

  it.each(["search", "menu", "info", "sheet", "background"])("freezes bound rows during %s until their own new answer", async (pause) => {
    vi.useFakeTimers({ now: NOW });
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    const root = document.createElement("div");
    document.body.append(root);
    const other = { ...computer, id: "h2" };
    type State = ReturnType<Parameters<typeof createSessionCensus>[0]["current"]>;
    let state: State = { hubs: [computer, other], hubSessions: {}, hubLayouts: {}, hubErrors: {},
      serverListings: {}, hostChecks: {}, censusBusy: false };
    let reading = true;
    const home = createHomeListing(() => ({ ...state, servers: [] }), vi.fn());
    const draw = () => {
      const search = !reading && pause === "search" ? { query: "" } : undefined;
      root.replaceChildren(renderHomeScreen(model({ ...home.current(), search }), noActions));
      home.bind(root, vi.fn());
    };
    const publish = vi.fn((patch: Partial<State>) => { state = { ...state, ...patch }; draw(); });
    const census = createSessionCensus({
      root, current: () => state, home: () => reading, homeInFront: () => reading, epoch: () => 0,
      publish, detached: vi.fn(), reconcile: vi.fn(),
    });
    const open = vi.spyOn(ipc, "hubOpen").mockImplementation(async id => answer(NOW, id === "h2" ? [] : undefined));
    const words = () => rowOf(root, "busy")?.querySelector(".work-row__words")?.textContent;
    try {
      await census.hubs();
      expect(words()).toBe("Working · 2 min");
      draw();
      const before = vi.getTimerCount();
      draw();
      expect(vi.getTimerCount()).toBe(before);
      home.bind(document.createElement("div"), vi.fn());
      expect(vi.getTimerCount()).toBe(before - 1);
      draw();
      expect(vi.getTimerCount()).toBe(before);
      if (pause === "background") {
        visibility.mockReturnValue("hidden");
        document.dispatchEvent(new Event("visibilitychange"));
      } else {
        reading = false;
        draw();
        census.sync();
      }
      await vi.advanceTimersByTimeAsync(5 * MINUTE);
      expect(words()).toBe("Working · 2 min");
      if (pause === "search") {
        const input = root.querySelector<HTMLInputElement>(".work-search__input")!;
        input.value = "busy";
        input.dispatchEvent(new Event("input"));
        expect(words()).toBe("Working · 2 min");
      }
      let reply!: (probe: HubProbe) => void;
      open.mockImplementation(id => id === "h1" ? new Promise(resolve => { reply = resolve; }) : Promise.resolve(answer(NOW + 5 * MINUTE, [])));
      reading = true;
      visibility.mockReturnValue("visible");
      if (pause === "background") document.dispatchEvent(new Event("visibilitychange"));
      else { draw(); census.sync(); }
      await vi.advanceTimersByTimeAsync(1);
      expect(words()).toBe("Working · 2 min");
      publish.mockClear();
      reply(answer(NOW + 5 * MINUTE));
      await vi.advanceTimersByTimeAsync(1);
      expect(words()).toBe("Working · 7 min");
      expect(publish).not.toHaveBeenCalled();
      open.mockResolvedValue(answer(NOW + 6 * MINUTE, [agent("busy", "waiting", 1)]));
      await vi.advanceTimersByTimeAsync(2_000);
      expect(state.hubSessions.h1.sessions[0].presentation?.displayState).toBe("waiting");
      expect(root.querySelector(".working-turn")).toBeNull();
      home.dispose();
      census.dispose();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      census.dispose();
      home.dispose();
      root.remove();
      open.mockRestore();
      visibility.mockRestore();
      vi.useRealTimers();
    }
  });

  it("gives a manual compaction the working dot and short label", () => {
    const screen = renderHomeScreen(model({
      hubs: [{ hubId: "h1", hubLabel: "Laptop", reachable: true, turnClock: turnClock(NOW), sessions: [
        agent("manual", "waiting", 30, { presentation: { compactingSinceMs: NOW } }),
      ] }],
    }), noActions, NOW);
    const row = rowOf(screen, "manual");
    expect(row?.querySelector(".work-row__words")?.textContent).toBe("Compacting");
    const mark = row?.querySelector(".agent-status-dot");
    for (const [name, value] of Object.entries(agentStatusMarkData("working"))) expect(mark?.getAttribute(name)).toBe(value);
  });

  it("shows just this compaction’s time in a working row", () => {
    const screen = renderHomeScreen(model({
      hubs: [{ hubId: "h1", hubLabel: "Laptop", reachable: true, turnClock: turnClock(NOW), sessions: [
        agent("busy", "working", 30, { presentation: { workingSinceMs: NOW - 10 * MINUTE, compactingSinceMs: NOW - 2 * MINUTE } }),
      ] }],
      said: inbox([said("busy", "Done.", 5)]),
    }), noActions, NOW);
    expect(rowOf(screen, "busy")?.querySelector(".work-row__words")?.textContent).toBe("Compacting · 2 min");
  });

  it("times no output from the computer alone, with wrapping words and the working dot", () => {
    vi.useFakeTimers({ now: NOW + 10 * MINUTE });
    const presentation = { quietSinceMs: NOW - 83 * MINUTE };
    const session = agent("tests", "working", 1, { presentation });
    const hub = hubListing(computer, answer(NOW, [session]));
    const draw = (reachable: boolean) => renderHomeScreen(model({ hubs: [{ ...hub, reachable }] }), noActions, NOW);
    const screen = draw(true);
    const stop = followWorkingMinutes(screen);
    try {
      const row = rowOf(screen, "tests")!;
      const words = row.querySelector(".work-row__words--working .working-turn--quiet");
      expect(words?.textContent).toBe("No output · 1 hr 23 min");
      expect(row.textContent).not.toContain("processor");
      expect(row.querySelector(".work-row__unread, [role=alert]")).toBeNull();
      for (const [name, value] of Object.entries(agentStatusMarkData("working"))) {
        expect(row.querySelector(".agent-status-dot")?.getAttribute(name)).toBe(value);
      }
      vi.advanceTimersByTime(MINUTE);
      expect(words?.textContent).toBe("No output · 1 hr 24 min");
      expect(draw(false).textContent).not.toContain("No output");
      for (const next of [agent("tests", "working"), agent("tests", "waiting", 1, { presentation })]) {
        expect(renderHomeScreen(model(onLaptop([next])), noActions, NOW).textContent).not.toContain("No output");
      }
    } finally {
      stop();
      vi.useRealTimers();
    }
  });

  it("shows compaction then a heavy command before no output, then unconfirmed progress", () => {
    const quiet = { quietSinceMs: NOW - 83 * MINUTE, progressUnconfirmed: true as const };
    const heavy = { ...quiet, heavyTurnWait: { ahead: 1, sinceMs: NOW - MINUTE } };
    const sessions = [
      agent("compacting", "working", 1, { presentation: { ...heavy, compactingSinceMs: NOW - 2 * MINUTE } }),
      agent("heavy", "working", 2, { presentation: heavy }),
      agent("quiet", "working", 3, { presentation: quiet }),
    ];
    const screen = renderHomeScreen(model({ hubs: [hubListing(computer, answer(NOW, sessions))] }), noActions, NOW);
    const words = (id: string) => rowOf(screen, id)?.querySelector(".working-turn")?.textContent;
    expect(words("compacting")).toBe("Compacting · 2 min");
    expect(words("heavy")).toBe("Waits for 1 other heavy command, 1\u00A0min so far");
    expect(words("quiet")).toBe("No output · 1 hr 23 min");
  });

  it("shows a heavy-command turn wait line with live elapsed minutes and safe program name (#4860)", () => {
    vi.useFakeTimers({ now: NOW });
    const clock = turnClock(NOW);
    const base = {
      hubs: [{ hubId: "h1", hubLabel: "Laptop", reachable: true, turnClock: clock, sessions: [
        agent("builder", "working", 30, {
          presentation: {
            workingSinceMs: NOW - 10 * MINUTE,
            heavyTurnWait: { program: "cargo", ahead: 1, sinceMs: NOW - 59_500 },
          },
        }),
        agent("unsafe", "waiting", 30, {
          presentation: {
            heavyTurnWait: { program: "TOKEN=secret", ahead: 2, sinceMs: NOW - 2 * MINUTE },
          },
        }),
        agent("recovering", "waiting", 30, {
          presentation: {
            continuesAtMs: NOW + 10 * MINUTE,
            heavyTurnWait: { program: "cargo", ahead: 1, sinceMs: NOW - 2 * MINUTE },
          },
        }),
      ] }],
      said: inbox([
        said("builder", "Running tests.", 5),
        said("unsafe", "Queued.", 5),
        said("recovering", "Limit hit.", 5),
      ]),
    };
    const screen = renderHomeScreen(model(base), noActions, NOW);
    let stop: (() => void) | undefined;
    try {
      expect(rowOf(screen, "builder")?.querySelector(".work-row__words")?.textContent).toBe(
        "Waits for 1 other heavy command · cargo",
      );
      expect(rowOf(screen, "unsafe")?.querySelector(".work-row__words")?.textContent).toBe(
        "Waits for 2 other heavy commands, 2\u00A0min so far",
      );
      const mark = rowOf(screen, "unsafe")?.querySelector(".agent-status-dot");
      for (const [name, value] of Object.entries(agentStatusMarkData("working"))) {
        expect(mark?.getAttribute(name)).toBe(value);
      }
      // A waiting agent queued on a heavy command counts as Working in Search,
      // while one waiting on automatic recovery continuation does not.
      const workingOnly = renderHomeScreen(
        model({ ...base, search: { query: "", scope: { kind: "working" } } }),
        noActions,
        NOW,
      );
      expect(names(workingOnly)).toEqual(["builder", "unsafe"]);
      stop = followWorkingMinutes(screen);
      vi.advanceTimersByTime(500);
      expect(rowOf(screen, "builder")?.querySelector(".work-row__words")?.textContent).toBe(
        "Waits for 1 other heavy command, 1\u00A0min so far · cargo",
      );
    } finally {
      stop?.();
      vi.useRealTimers();
    }
  });

  it("shares one timer across working rows and resumes only on a fresh answer", () => {
    vi.useFakeTimers({ now: NOW });
    const clock = turnClock(NOW);
    const screen = renderHomeScreen(model({
      hubs: [{ hubId: "h1", hubLabel: "Laptop", reachable: true, turnClock: clock, sessions: [
        agent("busy", "working", 30, { presentation: { workingSinceMs: NOW - 59_500, programReport: "Private" } }),
        agent("quiet", "working", 30, { presentation: { workingSinceMs: NOW - 10 * MINUTE, progressUnconfirmed: true } }),
        agent("old", "working", 30),
        agent("ended", "waiting", 1, { presentation: { workingSinceMs: NOW - 40 * MINUTE } }),
      ] }],
      said: inbox(["busy", "quiet", "old", "ended"].map(id => said(id, "Done.", 5))),
    }), noActions, NOW);
    const words = (id: string) => rowOf(screen, id)?.querySelector(".work-row__words")?.textContent;
    const before = vi.getTimerCount();
    let stop: (() => void) | undefined;
    try {
      expect(words("quiet")).toBe("Progress unconfirmed · 10 min");
      expect(words("old")).toBe("Working");
      expect(words("ended")).toBe("Done.");
      expect(screen.textContent).not.toContain("Private");
      stop = followWorkingMinutes(screen);
      expect(vi.getTimerCount()).toBe(before + 1);
      vi.advanceTimersByTime(499);
      expect(words("busy")).toBe("Working");
      vi.advanceTimersByTime(1);
      expect(words("busy")).toBe("Working · 1 min");
      clock.pause();
      expect(vi.getTimerCount()).toBe(before);
      vi.advanceTimersByTime(5 * MINUTE);
      expect(words("busy")).toBe("Working · 1 min");
      clock.answer(Date.now());
      expect(words("busy")).toBe("Working · 6 min");
      expect(words("quiet")).toBe("Progress unconfirmed · 15 min");
      expect(vi.getTimerCount()).toBe(before + 1);
      stop();
      expect(vi.getTimerCount()).toBe(before);
    } finally {
      stop?.();
      vi.useRealTimers();
    }
  });

  it("says what a row without words does, or what it waits for, or nothing", () => {
    const screen = renderHomeScreen(
      model(onLaptop([
        agent("busy", "working", 1, { presentation: { detail: "worktree/search-index", detailSource: "location" } }),
        agent("asks", "input", 2),
        agent("still", "waiting", 3),
      ])),
      noActions,
    );
    expect(rowOf(screen, "busy")?.querySelector(".work-row__words")?.textContent).toBe("worktree/search-index");
    expect(rowOf(screen, "asks")?.querySelector(".work-row__words")?.textContent).toBe(t("home.needsYou.input"));
    expect(rowOf(screen, "still")?.querySelector(".work-row__words")).toBeNull();
  });

  it("says how many files the newest words brought when they brought no words", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("a", "waiting", 9)]),
        said: inbox([said("a", "", 2, { newest: { seq: 4, atMs: NOW - 2 * MINUTE, author: "prn-a", text: " ", files: 2 } })]),
      }),
      noActions,
    );
    expect(rowOf(screen, "a")?.querySelector(".work-row__words")?.textContent).toBe(
      t("home.talks.files.other", { n: 2 }),
    );
  });

  it("marks what was not read: a dot for one message, the count past one, and a question", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("one", "waiting", 9), agent("three", "waiting", 9), agent("asks", "waiting", 9)]),
        said: inbox([
          said("one", "Ready.", 3, { unread: 1, lastReadSeq: 3 }),
          said("three", "Three notes.", 2, { unread: 3, lastReadSeq: 1 }),
          said("asks", "Which one?", 1, { asking: 1 }),
        ]),
      }),
      noActions,
    );
    const mark = (id: string) => rowOf(screen, id)?.querySelector<HTMLElement>(".work-row__unread");
    expect(mark("one")?.textContent).toBe("");
    expect(mark("one")?.classList.contains("work-row__unread--count")).toBe(false);
    expect(mark("one")?.getAttribute("aria-label")).toBe(t("home.talks.unread.one"));
    expect(mark("three")?.textContent).toBe("3");
    expect(mark("three")?.classList.contains("work-row__unread--count")).toBe(true);
    expect(mark("three")?.getAttribute("aria-label")).toBe(t("home.talks.unread.other", { n: 3 }));
    expect(mark("asks")?.getAttribute("aria-label")).toBe(t("home.talks.asks"));
  });

  it("lets a row wait while nobody knows whether its agent has the person's message, and says so (#4301)", () => {
    const mine = (id: string, patch: Partial<TeamRecentConversation> = {}) =>
      said(id, "Do it.", 2, { newest: { seq: 4, atMs: NOW - 2 * MINUTE, author: "prn-reader", text: "Do it.", files: 0 }, ...patch });
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("newer", "waiting", 9), agent("lost", "waiting", 9), agent("waits", "waiting", 9)]),
        said: inbox([said("newer", "Ready.", 1), mine("lost", { messagesUnconfirmed: true }), mine("waits")]),
      }),
      noActions,
    );
    const mark = (id: string) => rowOf(screen, id)?.querySelector<HTMLElement>(".work-row__unread");
    const words = (id: string) => rowOf(screen, id)?.querySelector(".work-row__words")?.textContent;
    expect(mark("lost")?.getAttribute("aria-label")).toBe(t("work.waiting"));
    expect(words("lost")).toBe(t("work.conversations.deliveryUnconfirmed"));
    // A computer that doesn't say so leaves the row as it was.
    expect(mark("waits")).toBeFalsy();
    expect(words("waits")).toBe("Do it.");
    // It stands before newer words, as everything that waits for the person does.
    const order = [...screen.querySelectorAll("[data-session-id]")].map((row) => row.getAttribute("data-session-id"));
    expect(order.indexOf("lost")).toBeLessThan(order.indexOf("newer"));
    expect(order.indexOf("newer")).toBeLessThan(order.indexOf("waits"));
  });

  it("puts the conversation the person just started with New on top", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([]),
        said: inbox([said("older", "Started.", 30), said("newer", "Ready.", 2)]),
        firstTalk: recentKey("h1", "cnv-older"),
      }),
      noActions,
    );
    const rows = [...screen.querySelectorAll<HTMLElement>('ul[data-list="rest"] .work-row__name')];
    expect(rows.map((row) => row.textContent)).toEqual(["older", "newer"]);
  });

  it("opens a row's conversation where it has one, and its agent otherwise", () => {
    const openTalk = vi.fn();
    const open = vi.fn();
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("talks", "waiting", 9), agent("quiet", "working", 1)]),
        said: inbox([said("talks", "Ready.", 3)]),
      }),
      { ...noActions, open, openTalk },
    );
    rowOf(screen, "talks")?.querySelector<HTMLButtonElement>(".work-row__open")?.click();
    expect(openTalk).toHaveBeenCalledWith(expect.objectContaining({ key: recentKey("h1", "cnv-talks") }));
    rowOf(screen, "quiet")?.querySelector<HTMLButtonElement>(".work-row__open")?.click();
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ kind: "hub", hubId: "h1" }));
    expect(open.mock.calls[0][0].session.session_id).toBe("quiet");
  });

  it("keeps a row for a conversation whose agent no computer lists", () => {
    const screen = renderHomeScreen(
      model({ ...onLaptop([]), said: inbox([said("gone", "I was removed.", 4)]) }),
      noActions,
    );
    expect(names(screen)).toEqual(["gone"]);
    expect(screen.querySelector(".work-row__lead .session-row__provider")).toBeNull();
  });

  it("shows open the conversation the list stands over", () => {
    const sessions = [agent("a", "working", 1), agent("b", "waiting", 3)];
    const bySession = renderHomeScreen(
      model({ ...onLaptop(sessions), current: { hubId: "h1", sessionId: "a" } }),
      noActions,
    );
    expect(rowOf(bySession, "a")?.classList.contains("work-row--current")).toBe(true);
    expect(rowOf(bySession, "a")?.querySelector(".work-row__open")?.getAttribute("aria-current")).toBe("true");
    expect(rowOf(bySession, "b")?.classList.contains("work-row--current")).toBe(false);
    expect(bySession.querySelectorAll("[aria-current]")).toHaveLength(1);

    const byTalk = renderHomeScreen(
      model({
        ...onLaptop(sessions),
        said: inbox([said("b", "Ready.", 2)]),
        current: { talk: recentKey("h1", "cnv-b") },
      }),
      noActions,
    );
    expect(rowOf(byTalk, "b")?.classList.contains("work-row--current")).toBe(true);
    expect(rowOf(byTalk, "a")?.classList.contains("work-row--current")).toBe(false);
  });

  /**
   * Ended agents, and the workers a lead manages, are no rows of the
   * desktop's Work list; Search still finds them.
   */
  it("leaves ended agents to Search", () => {
    const sessions = [
      agent("live", "working", 1),
      agent("gone", "exited", 5, { ready: false, lifecycle: "exited" }),
      agent("quit", "exited", 9),
    ];
    const list = renderHomeScreen(model(onLaptop(sessions)), noActions);
    expect(names(list)).toEqual(["live"]);
    const search = renderHomeScreen(model({ ...onLaptop(sessions), search: { query: "" } }), noActions);
    expect(names(search)).toEqual(["live", "gone", "quit"]);
  });

  /**
   * An ended agent's row opens its last conversation where its computer
   * reads it (#844); on a computer that predates that, it stays shut.
   */
  it("opens an ended agent on its last conversation where its computer reads it", () => {
    const open = vi.fn();
    const ended = (offers: boolean) =>
      renderHomeScreen(
        model({
          ...onLaptop([agent("gone", "exited", 5, { ready: false, lifecycle: "exited", last_conversation: offers })]),
          search: { query: "" },
        }),
        { ...noActions, open },
      ).querySelector<HTMLButtonElement>('[data-session-id="gone"]');

    const offered = ended(true);
    expect(offered?.disabled).toBe(false);
    offered?.click();
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ session: expect.objectContaining({ session_id: "gone" }) }));
    expect(ended(false)?.disabled).toBe(true);
  });

  /** Spaces are gone from the phone: a computer's sidebar decides no row. */
  it("lists a row its computer seats in no Space", () => {
    const screen = renderHomeScreen(
      model({ ...onLaptop([hubSession("s-9")]), layout: layout({}, ["Workspace"]) }),
      noActions,
    );
    expect(screen.querySelector(".home__empty")).toBeNull();
    expect(names(screen)).toEqual(["s-9"]);
  });
});

describe("an approval in its row", () => {
  const approval: PendingApproval = {
    attentionId: "attention-7",
    request: {
      toolName: "Bash",
      summary: "cargo test -p dure",
      choices: ["approve", "approve_always", "deny"],
      dialogName: "approve Bash: cargo test -p dure",
      whole: true,
    },
  };
  const asks = (overrides: Partial<HubProbeSession> = {}) =>
    agent("asks", "blocked", 4, { ...overrides, presentation: { approval, ...overrides.presentation } });
  const draw = (session: HubProbeSession) => {
    const actions = {
      ...noActions,
      open: vi.fn(),
      openTerminal: vi.fn(),
      answerApproval: vi.fn(),
    };
    const screen = renderHomeScreen(model(onLaptop([session, agent("busy", "working", 1)])), actions);
    const row = screen.querySelector<HTMLElement>('[data-needs-you="asks"]')!;
    const button = (label: string) =>
      [...row.querySelectorAll<HTMLButtonElement>("button")].find((each) => each.textContent === label)!;
    const labels = () => [...row.querySelectorAll("button")].map((each) => each.textContent);
    return { screen, row, button, labels, ...actions };
  };

  it("answers in place, Deny and Allow once, where the computer takes the answer from the phone", () => {
    vi.useFakeTimers();
    const { screen, row, button, labels, answerApproval, open } = draw(asks({ approval_answer: true }));
    // First in the list, as what waits for the person.
    expect(screen.querySelector(".home__body li")).toBe(row);
    expect(row.querySelector(".work-approval__agent")?.textContent).toBe("asks");
    expect(row.querySelector(".work-approval__tag")?.textContent).toBe(t("agents.status.approvalRequired"));
    expect(row.querySelector(".work-row__time")?.textContent).toBe(t("work.time.minutes", { n: 4 }));
    expect(row.querySelector(".needs-you__ask")?.textContent).toBe(t("chat.approval.title", { tool: "Bash" }));
    expect(row.querySelector(".needs-you__summary")?.textContent).toBe("cargo test -p dure");
    expect(row.querySelector(".needs-you__elsewhere")).toBeNull();
    expect(labels()).toEqual([t("home.needsYou.open"), t("home.needsYou.deny"), t("home.needsYou.approve")]);
    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
    button(t("home.needsYou.approve")).click();
    button(t("home.needsYou.deny")).click();
    expect(answerApproval.mock.calls.map(([card, choice]) => [card.view.row.sessionId, choice])).toEqual([
      ["asks", "approve"],
      ["asks", "deny"],
    ]);
    button(t("home.needsYou.open")).click();
    expect(open.mock.calls[0][0].session.session_id).toBe("asks");
  });

  /** #3078: without `approval_answer` the phone answers nothing, and says why. */
  it("opens the terminal with the reason where the computer takes no answer from the phone", () => {
    const { row, button, labels, openTerminal, open, answerApproval } = draw(asks());
    expect(row.querySelector(".needs-you__elsewhere")?.textContent).toBe(t("chat.approval.inTerminal"));
    expect(labels()).toEqual([t("chat.openTerminal")]);
    button(t("chat.openTerminal")).click();
    expect(openTerminal.mock.calls.map(([source]) => source.session.session_id)).toEqual(["asks"]);
    expect(open).not.toHaveBeenCalled();
    expect(answerApproval).not.toHaveBeenCalled();
  });

  it("opens a chat-owned agent's chat, with no terminal to send the person to", () => {
    const { row, labels } = draw(asks({ agent_chat: true, session_class: "chat_owned" }));
    expect(row.querySelector(".needs-you__elsewhere")).toBeNull();
    expect(labels()).toEqual([t("home.needsYou.open")]);
  });

  it("leaves once its answer reached the computer", () => {
    const session = asks({ approval_answer: true });
    const screen = renderHomeScreen(model(onLaptop([session])), noActions);
    const key = screen.querySelector<HTMLElement>("[data-request]")?.dataset.request;
    const answered = renderHomeScreen(
      model({ ...onLaptop([session]), approvalAnswers: { [key!]: { attentionId: "attention-7", state: "sent" } } }),
      noActions,
    );
    expect(answered.querySelector(".work-approval")).toBeNull();
    expect(names(answered)).toEqual(["asks"]);
  });
});

describe("an agent that exited unexpectedly", () => {
  it("stands in Search alone, waiting on no one, and leads to its session's details instead of attaching", () => {
    const info = vi.fn();
    const open = vi.fn();
    const gone = agent("gone", "exited", 3, {
      ready: false,
      terminal_epoch: "epoch-gone",
      failure: { code: "provider_exited", terminal_epoch: "epoch-gone", occurred_unix_ms: String(NOW) },
    });
    // Its session ended: the list leaves it out, as the desktop's does.
    expect(rowOf(renderHomeScreen(model(onLaptop([gone])), noActions), "gone")).toBeUndefined();
    const screen = renderHomeScreen(
      model({ ...onLaptop([gone]), search: { query: "" } }),
      { ...noActions, info, open },
    );
    const row = rowOf(screen, "gone")!;
    expect(row.classList.contains("work-row--waits")).toBe(false);
    expect(row.querySelector(".work-row__unread")).toBeNull();
    expect(row.querySelector(".work-row__words")?.textContent).toBe(t("home.needsYou.unexpectedExit"));
    row.querySelector<HTMLButtonElement>(".work-row__open")?.click();
    expect(info).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "gone" }));
    expect(open).not.toHaveBeenCalled();
  });
});

describe("a row whose agent stopped (#4550)", () => {
  const words = (screen: HTMLElement, id: string) => rowOf(screen, id)?.querySelector(".work-row__words")?.textContent;
  const failed = (id: string, more: Partial<HubProbeSession["presentation"]> = {}) => {
    const row = agent(id, "error", 3);
    return { ...row, presentation: { ...row.presentation, ...more } as HubProbeSession["presentation"] };
  };
  const draw = (sessions: HubProbeSession[], talks: Parameters<typeof inbox>[0], reachable = true) =>
    renderHomeScreen(model({ ...onLaptop(sessions, reachable), said: inbox(talks) }), noActions);

  it("says why in place of its newest message, also while that is unread", () => {
    const screen = draw(
      [failed("failed"), failed("unread"), failed("limited", { limitResetsAtMs: NOW + 60 * MINUTE }), failed("past", { limitResetsAtMs: NOW - MINUTE })],
      ["failed", "unread", "limited", "past"].map((id) => said(id, "Halfway there.", 4, id === "unread" ? { unread: 2 } : {})),
    );
    for (const id of ["failed", "unread", "past"]) expect(words(screen, id)).toBe(t("agents.chat.lifecycle.turn_failed"));
    expect(words(screen, "limited")).toMatch(/^Limit reached · resets at /);
    expect(words(screen, "limited")).not.toContain("Halfway");
    expect(rowOf(screen, "unread")?.querySelector(".work-row__unread")?.textContent).toBe("2");
    for (const id of ["failed", "unread", "limited"]) expect(rowOf(screen, id)?.classList.contains("work-row--waits")).toBe(true);
  });

  it("says a dialog in the terminal as an older computer sends it, with no limit (#4708)", () => {
    const row = agent("dialog", "input", 3);
    const dialog = { ...row, presentation: { ...row.presentation, terminalDialog: true } as HubProbeSession["presentation"] };
    const screen = draw([dialog], [said("dialog", "Halfway there.", 4)]);
    expect(words(screen, "dialog")).toContain("Halfway there.");
    expect(rowOf(screen, "dialog")?.textContent).not.toContain("Limit reached");
    expect(rowOf(screen, "dialog")?.classList.contains("work-row--waits")).toBe(true);
  });

  it("keeps an open question of the agent's, whose answer moves it on", () => {
    expect(words(draw([failed("asks")], [said("asks", "Which one?", 4, { asking: 1 })]), "asks")).toBe("Which one?");
  });

  it("says that it goes on by itself, waits on nobody, and gives way to unread words", () => {
    const screen = draw(
      [
        failed("retries", { continuesAtMs: NOW + 60 * MINUTE }),
        // As a computer's open app sends it.
        failed("seen", { displayState: "waiting", continuesAtMs: NOW + 60 * MINUTE }),
        failed("moves", { displayState: "connecting", switchingAccount: true }),
        failed("due", { displayState: "waiting", continuesAtMs: NOW - MINUTE }),
        failed("new", { continuesAtMs: NOW + 60 * MINUTE }),
      ],
      [...["retries", "seen", "moves", "due"].map((id) => said(id, "Halfway there.", 4)), said("new", "Read this.", 4, { unread: 1 })],
    );
    for (const id of ["retries", "seen"]) {
      expect(words(screen, id)).toMatch(/^Continues at /);
      expect(words(screen, id)).not.toContain("Halfway");
    }
    expect(words(screen, "moves")).toBe(t("home.row.switchingAccount"));
    expect(words(screen, "due")).toContain("Halfway there.");
    expect(rowOf(screen, "retries")?.classList.contains("work-row--waits")).toBe(false);
    expect(words(screen, "new")).toContain("Read this.");
  });

  it("says that delivery was not confirmed before a failed turn, which a screen reader still hears (#4301)", () => {
    const lost = (id: string) =>
      said(id, "Run lint.", 4, {
        newest: { seq: 4, atMs: NOW - 4 * MINUTE, author: "prn-reader", text: "Run lint.", files: 0 },
        messagesUnconfirmed: true,
      });
    const screen = draw([failed("lost"), failed("limited", { limitResetsAtMs: NOW + 60 * MINUTE })], [lost("lost"), lost("limited")]);
    const spoken = (id: string) => rowOf(screen, id)?.querySelector(".work-row__spoken")?.textContent;
    expect(words(screen, "lost")).toBe(t("work.conversations.deliveryUnconfirmed"));
    expect(spoken("lost")).toBe(`, ${t("agents.chat.lifecycle.turn_failed")}`);
    // Its limit and when that resets stay before it.
    expect(words(screen, "limited")).toMatch(/^Limit reached · resets at /);
    expect(rowOf(screen, "limited")?.querySelector(".work-row__words")?.lastChild?.textContent).toBe(t("work.conversations.deliveryUnconfirmed"));
    expect(spoken("limited")).toBeUndefined();
  });

  it("says of a turn whose message nobody confirmed that, and not that it failed (#4817)", () => {
    const rows = [failed("mine"), failed("other")];
    const words = t("work.conversations.deliveryUnconfirmed");
    const unsure = { sequence: 4, copy: "work.conversations.deliveryUnconfirmed", detail: null, unconfirmed: true as const, recoveries: [] };
    const newest = { seq: 4, atMs: NOW - 4 * MINUTE, author: "prn-reader", text: "Run lint.", files: 0 };
    const screen = renderHomeScreen(
      model({
        ...onLaptop(rows),
        said: inbox([said("mine", "Run lint.", 4, { newest, messagesUnconfirmed: true }), said("other", "Halfway there.", 4)]),
        chatFailures: Object.fromEntries(rows.map((row) => [row.session_id, unsure])),
      }),
      noActions,
    );
    for (const id of ["mine", "other"]) {
      expect(rowOf(screen, id)?.textContent).toContain(words);
      expect(rowOf(screen, id)?.textContent).not.toContain(t("agents.chat.lifecycle.turn_failed"));
    }
  });

  it("says that an agent cut off by a passing fault goes on, or waits for its provider, and on nobody (#4529)", () => {
    const cut = (id: string, more: Partial<HubProbeSession["presentation"]>) =>
      failed(id, { displayState: "waiting", recoveryFault: { cause: "connection_lost" }, ...more });
    const ids = ["timed", "unreached", "due"];
    const screen = draw(
      [cut("timed", { continuesAtMs: NOW + MINUTE }), cut("unreached", {}), cut("due", { continuesAtMs: NOW - MINUTE })],
      ids.map((id) => said(id, "Halfway there.", 4)),
    );
    expect(words(screen, "timed")).toMatch(/^Continues at /);
    for (const id of ["unreached", "due"]) expect(words(screen, id)).toBe(t("agents.row.waitsForProvider"));
    for (const id of ids) expect(rowOf(screen, id)?.classList.contains("work-row--waits")).toBe(false);
  });

  it("keeps an ended agent's last words, and says a failure through a rest and beside an account", () => {
    const ended = { ready: false, lifecycle: "exited" };
    const screen = draw(
      [
        { ...failed("ended"), ...ended },
        { ...failed("rests", { restingSinceMs: NOW - 60 * MINUTE }), ...ended },
        failed("named", { account: { id: "acc-team", label: "Team" } } as never),
      ],
      ["ended", "rests", "named"].map((id) => said(id, "The report is ready.", 4)),
    );
    // One that ended stands under Finished.
    screen.querySelector<HTMLButtonElement>('[data-group="finished"]')!.click();
    expect(words(screen, "ended")).toBe("The report is ready.");
    expect(words(screen, "rests")).toContain(t("agents.chat.lifecycle.turn_failed"));
    expect(words(screen, "rests")).not.toContain("The report");
    expect(words(screen, "named")).toBe(t("agents.chat.lifecycle.turn_failed"));
  });

  it("says Limit reached for an atLimit stop without a reset time, and keeps one reset time when present (#4724)", () => {
    const ended = { ready: false, lifecycle: "exited" };
    const screen = draw(
      [
        failed("limit-only", { atLimit: true }),
        failed("limit-past", { atLimit: true, limitResetsAtMs: NOW - MINUTE }),
        failed("limit-timed", { atLimit: true, limitResetsAtMs: NOW + 60 * MINUTE }),
        failed("limit-continues", { atLimit: true, continuesAtMs: NOW + 60 * MINUTE }),
        { ...failed("limit-rests", { atLimit: true, restingSinceMs: NOW - 60 * MINUTE }), ...ended },
      ],
      ["limit-only", "limit-past", "limit-timed", "limit-continues", "limit-rests"].map((id) =>
        said(id, "Halfway there.", 4),
      ),
    );
    expect(words(screen, "limit-only")).toBe(t("agents.status.limitReached"));
    expect(words(screen, "limit-past")).toBe(t("agents.status.limitReached"));
    expect(words(screen, "limit-timed")).toMatch(/^Limit reached · resets at /);
    expect(words(screen, "limit-timed")).not.toContain("Halfway");
    expect(words(screen, "limit-continues")).toMatch(/^Continues at /);
    expect(rowOf(screen, "limit-continues")?.classList.contains("work-row--waits")).toBe(false);
    expect(words(screen, "limit-rests")).toContain(t("agents.status.limitReached"));
    expect(words(screen, "limit-rests")).not.toContain(t("agents.chat.lifecycle.turn_failed"));
  });

  it("clears once the agent works again, and never calls one it can't reach failed", () => {
    expect(words(draw([agent("back", "working", 1)], [said("back", "Halfway there.", 4)]), "back")).toBe(t(AGENT_STATUS_MARK.working.labelKey));
    const away = draw([failed("away")], [said("away", "Halfway there.", 4)], false);
    expect(away.textContent).not.toContain(t("agents.chat.lifecycle.turn_failed"));
  });
});

describe("a row whose agent isn't running (#3407)", () => {
  /** The person's own words: the list names everyone in a conversation but
   * its reader, so they are the words none of those it names wrote. */
  const mine = (id: string, text: string, minutesAgo: number) =>
    said(id, text, minutesAgo, {
      newest: { seq: 4, atMs: NOW - minutesAgo * MINUTE, author: "prn-reader", text, files: 0 },
    });
  const exit = (id: string, code = "provider_exited") => ({
    ready: false,
    terminal_epoch: `epoch-${id}`,
    failure: { code, terminal_epoch: `epoch-${id}`, occurred_unix_ms: String(NOW) },
  });
  const words = (screen: HTMLElement, id: string) => rowOf(screen, id)?.querySelector(".work-row__words")?.textContent;
  /** A conversation's row by its agent's name: one whose computer can't be
   * reached stands apart from its agent's, which that computer names no id for. */
  const named = (screen: HTMLElement, name: string) =>
    [...screen.querySelectorAll(".work-row")].find(
      (row) => row.querySelector(".work-row__name")?.textContent === name && row.querySelector(".work-row__words"),
    );
  const wordsNamed = (screen: HTMLElement, name: string) => named(screen, name)?.querySelector(".work-row__words")?.textContent;
  /** Opens Finished, where a row whose agent ended stands once nothing waits. */
  const unfold = (screen: HTMLElement) => {
    screen.querySelector<HTMLButtonElement>('[data-group="finished"]')!.click();
    return screen;
  };
  afterEach(() => localStorage.clear());
  /** What a screen reader hears beside its name, where its words stay. */
  const spoken = (row: Element | null | undefined) => row?.querySelector(".work-row__spoken")?.textContent;

  it("drops the waiting line and the exit mark when the person withdraws the message", () => {
    const screen = unfold(renderHomeScreen(
      model({
        ...onLaptop([agent("crashed", "exited", 9, exit("crashed"))]),
        said: inbox([{ ...mine("crashed", "Ship it?", 4), messagesWithdrawn: true }]),
      }),
      noActions,
    ));
    expect(words(screen, "crashed")).toBe("Ship it?");
    expect(spoken(rowOf(screen, "crashed"))).toBe(`, ${t("home.needsYou.unexpectedExit")}`);
    expect(rowOf(screen, "crashed")?.classList.contains("work-row--waits")).toBe(false);
  });

  it("says only that it isn't running once its agent received the message, and an exit still waits (#4436)", () => {
    const received = (id: string) => ({ ...mine(id, "Ship it?", 4), messagesReceived: true as const });
    const screen = unfold(renderHomeScreen(
      model({
        ...onLaptop([agent("ended", "exited", 9, { ready: false }), agent("crashed", "exited", 9, exit("crashed"))]),
        said: inbox([received("ended"), received("crashed")]),
      }),
      noActions,
    ));
    expect(words(screen, "ended")).toBe(t("work.row.notRunning"));
    expect(words(screen, "crashed")).toBe(t("home.needsYou.unexpectedExit"));
    expect(rowOf(screen, "crashed")?.classList.contains("work-row--waits")).toBe(true);
  });

  it("says so in place of the person's message, and how it ended, as the desktop's row does", () => {
    const asleep = agent("resting", "exited", 9, { ready: false });
    const rests = (row: ReturnType<typeof agent>) => ({ ...row, presentation: { ...row.presentation, restingSinceMs: NOW - MINUTE } });
    const resting = rests(asleep);
    const screen = unfold(renderHomeScreen(
      model({
        ...onLaptop([
          agent("stopped", "exited", 9, { ready: false }),
          resting,
          agent("crashed", "exited", 9, exit("crashed")),
          agent("signin", "exited", 9, exit("signin", "provider_exited_at_sign_in")),
          // Dure put it to rest before that, and its exit wins.
          rests(agent("done", "exited", 9, { ...exit("done"), lifecycle: "exited" })),
          agent("works", "working", 1),
          // Its last state still read working when its provider exited.
          agent("midturn", "working", 1, { ...exit("midturn"), ready: true }),
        ]),
        said: inbox([
          mine("stopped", "Rebase it, please.", 5),
          mine("resting", "Publish it.", 5),
          mine("crashed", "Can you rerun the build?", 4),
          mine("signin", "Try again.", 3),
          said("done", "The export is done.", 6),
          mine("works", "Go on.", 2),
          mine("midturn", "Also update the docs.", 1),
        ]),
      }),
      noActions,
    ));
    expect(words(screen, "stopped")).toBe(t("work.row.notRunningMessageWaits"));
    // One that rests has yet to wake for it (#3928).
    expect(words(screen, "resting")).toBe(t("work.row.restingMessageWaits"));
    expect(rowOf(screen, "resting")?.querySelector(".session-row__badge")).toBeNull();
    expect(words(screen, "resting")).not.toContain("Publish it.");
    expect(words(screen, "crashed")).toBe(t("work.row.unexpectedExitMessageWaits"));
    // Stopped at its sign-in screen: signing in again is what it needs.
    expect(words(screen, "signin")).toBe(t("work.row.notRunningMessageWaits"));
    // Its own last words stay, the summary the person comes back for.
    expect(words(screen, "done")).toBe("The export is done.");
    expect(spoken(rowOf(screen, "done"))).toBe(`, ${t("home.needsYou.unexpectedExit")}`);
    expect(words(screen, "works")).toBe(t(AGENT_STATUS_MARK.working.labelKey));
    expect(spoken(rowOf(screen, "works"))).toBeUndefined();
    // The Host's record of the exit wins over the state it last read.
    expect(words(screen, "midturn")).toBe(t("work.row.unexpectedExitMessageWaits"));
    // An exit cut off the person's message: it waits for them, as the
    // desktop's row does (#3407), so its mark wears no state, the working one
    // least of all.
    for (const id of ["crashed", "signin", "midturn"])
      expect(rowOf(screen, id)?.classList.contains("work-row--waits")).toBe(true);
    expect(rowOf(screen, "midturn")?.querySelector(".agent-status-dot")).toBeNull();
    // Where its own words came last, nothing the person asked was lost: the
    // plain ended look. A stop leaves the person's message waiting for the
    // agent, not the agent for the person.
    const mark = rowOf(screen, "done")?.querySelector(".agent-status-dot");
    for (const [name, value] of Object.entries(agentStatusMarkData("exited"))) expect(mark?.getAttribute(name)).toBe(value);
    for (const id of ["stopped", "done"])
      expect(rowOf(screen, id)?.classList.contains("work-row--waits")).toBe(false);
  });

  it("says that delivery was not confirmed in place of the person's message and of its wait, running or not (#4301)", () => {
    const lost = (id: string) => ({ ...mine(id, "Run lint.", 4), messagesUnconfirmed: true as const });
    const asleep = agent("resting", "exited", 9, { ready: false });
    const resting = { ...asleep, presentation: { ...asleep.presentation, restingSinceMs: NOW - MINUTE } };
    const screen = renderHomeScreen(
      model({
        ...onLaptop([
          agent("stopped", "exited", 9, { ready: false }),
          resting,
          agent("crashed", "exited", 9, exit("crashed")),
          agent("works", "working", 1),
          agent("waiting", "exited", 9, { ready: false }),
        ]),
        said: inbox([lost("stopped"), lost("resting"), lost("crashed"), lost("works"), mine("waiting", "Run lint.", 4)]),
      }),
      noActions,
    );
    for (const id of ["stopped", "resting", "crashed", "works"]) {
      // One that rests says so before it, as before its other words (#3928).
      const line = rowOf(screen, id)?.querySelector(".work-row__words");
      expect(id === "resting" ? line?.lastChild?.textContent : line?.textContent).toBe(t("work.conversations.deliveryUnconfirmed"));
      expect(line?.textContent).not.toContain("Run lint.");
      // A stopped agent takes nothing until someone resumes it: its row says so
      // and calls nobody. One that exited by itself calls for that.
      const waits = id !== "stopped";
      // Its words get their two lines either way.
      expect(rowOf(screen, id)?.classList.contains("work-row--unconfirmed")).toBe(true);
      expect(rowOf(screen, id)?.classList.contains("work-row--waits")).toBe(waits);
      expect(rowOf(screen, id)?.querySelector(".work-row__unread")?.getAttribute("aria-label")).toBe(waits ? t("work.waiting") : undefined);
    }
    // A screen reader still hears that its agent isn't running, beside its name.
    expect(spoken(rowOf(screen, "stopped"))).toBe(`, ${t("work.row.notRunning")}`);
    expect(spoken(rowOf(screen, "crashed"))).toBe(`, ${t("home.needsYou.unexpectedExit")}`);
    expect(spoken(rowOf(screen, "works"))).toBeUndefined();
    // A message that only waits says so as before.
    expect(words(screen, "waiting")).toBe(t("work.row.notRunningMessageWaits"));
    expect(rowOf(screen, "waiting")?.classList.contains("work-row--unconfirmed")).toBe(false);
  });

  it("says that its agent's last turn was stopped, in place of the newest words (#4436)", () => {
    const atMs = NOW - 5 * MINUTE;
    const screen = renderHomeScreen(
      model({
        ...onLaptop([
          agent("stopped", "waiting", 9, { presentation: { stoppedAtMs: atMs } }),
          agent("rests", "exited", 9, { presentation: { stoppedAtMs: atMs, restingSinceMs: atMs } }),
        ]),
        said: inbox(["stopped", "rests"].map((id) => ({ ...mine(id, "Ship it?", 5), messagesReceived: true }))),
      }),
      noActions,
      NOW,
    );
    // Also at rest it says only that, as the desktop's row does.
    for (const id of ["stopped", "rests"]) expect(words(screen, id)).toBe(t("work.row.stopped"));
  });

  it("keeps one row for a terminal agent and its conversation when the computer goes offline", () => {
    const session = agent("build", "working", 1);
    const messages = inbox([said("build", "Ready to ship?", 1, { unread: 1, lastReadSeq: 3 })]);
    const openTalk = vi.fn();
    const draw = (reachable: boolean) => renderHomeScreen(
      model({ ...onLaptop([session], reachable), said: messages.map((source) => ({ ...source, reachable })) }),
      { ...noActions, openTalk },
    );
    expect(names(draw(true))).toEqual(["build"]);
    const offline = draw(false);
    expect(names(offline)).toEqual(["build"]);
    expect(rowOf(offline, "build")?.querySelector(".work-row__words")?.textContent).toBe("Ready to ship?");
    opens(offline)[0].click();
    expect(openTalk).toHaveBeenCalledWith(expect.objectContaining({ row: messages[0].rows[0] }));
  });

  it("keeps an offline resting agent out of Finished and keeps silent ended sessions hidden", () => {
    const atMs = NOW - 5 * MINUTE;
    const resting = agent("rests", "exited", 9, { ready: false, lifecycle: "exited", presentation: { restingSinceMs: atMs } });
    const unconfirmed = agent("unsent", "exited", 9, { ready: false, lifecycle: "exited", presentation: { restingSinceMs: atMs } });
    const silentEnded = agent("gone", "exited", 9, { ready: false, lifecycle: "exited" });
    const screen = renderHomeScreen(
      model({
        ...onLaptop([resting, unconfirmed, silentEnded], false),
        said: inbox([
          said("rests", "Done.", 5),
          { ...mine("unsent", "Ship it?", 4), messagesUnconfirmed: true },
        ]).map((source) => ({ ...source, reachable: false })),
      }),
      noActions,
      NOW,
    );
    expect(names(screen)).toEqual(["unsent", "rests"]);
    expect(screen.querySelector('[data-group="finished"]')).toBeNull();
    expect(wordsNamed(screen, "rests")).toBe(t("work.row.unreachable"));
    expect(rowOf(screen, "rests")?.querySelector(".session-row__badge")).toBeNull();
    expect(rowOf(screen, "unsent")?.querySelector(".work-row__unread")?.getAttribute("aria-label")).toBe(t("work.waiting"));
  });

  it("says it can't reach its computer, unless the agent's words wait for the person", () => {
    const screen = renderHomeScreen(
      model({
        ...onLaptop([agent("asked", "waiting", 9), agent("rests", "waiting", 9), agent("asks", "waiting", 9)], false),
        said: inbox([
          mine("asked", "Ship it?", 4),
          said("rests", "Done.", 5),
          said("asks", "A or B?", 6, { unread: 1, lastReadSeq: 3 }),
        ]).map((source) => ({ ...source, reachable: false })),
      }),
      noActions,
    );
    expect(wordsNamed(screen, "asked")).toBe(t("work.row.unreachableMessageWaits"));
    expect(wordsNamed(screen, "rests")).toBe(t("work.row.unreachable"));
    expect(wordsNamed(screen, "asks")).toBe("A or B?");
    expect(spoken(named(screen, "asks"))).toBe(`, ${t("work.row.unreachable")}`);
    // A computer that answers says nothing of it, nor does one that reports no
    // state for its agent.
    const reached = renderHomeScreen(
      model({
        ...onLaptop([agent("asked", "waiting", 9), agent("silent", "unknown", 9)]),
        said: inbox([mine("asked", "Ship it?", 4), mine("silent", "Still there?", 3)]),
      }),
      noActions,
    );
    expect(words(reached, "asked")).toBe("Ship it?");
    // Its state leads its words, as before: not known is not unreachable.
    expect(words(reached, "silent")).toBe(`${t("agents.status.unknown")}Still there?`);
  });
});

describe("Search", () => {
  const MAC = [
    agent("billing", "working", 1, { presentation: { projectName: "payments", pinned: true } }),
    agent("docs", "input", 3),
    agent("index", "waiting", 8),
  ];
  const STUDIO = [agent("migrate", "working", 2, { box_label: "Studio" })];
  const both = (search?: CensusModel["search"]) =>
    model({
      hubs: [
        { hubId: "h1", hubLabel: "맥북", reachable: true, sessions: MAC },
        { hubId: "h2", hubLabel: "Studio", reachable: true, sessions: STUDIO },
      ],
      said: inbox([said("index", "The search index is rebuilt.", 5)]),
      ...(search ? { search } : {}),
    });
  const chips = (screen: HTMLElement) =>
    [...screen.querySelectorAll<HTMLButtonElement>(".work-scope")].map((chip) => [
      chip.textContent,
      chip.getAttribute("aria-pressed"),
    ]);

  it("stands as one pill at the top, which opens it", () => {
    const search = vi.fn();
    const screen = renderHomeScreen(both(), { ...noActions, search });
    const pill = screen.querySelector<HTMLButtonElement>(".work-bar > button.work-search");
    expect(pill?.textContent).toBe(t("work.search"));
    expect(screen.querySelector(".work-scopes")).toBeNull();
    pill?.click();
    expect(search).toHaveBeenCalledWith({ query: "" });
  });

  it("offers All, Waiting, Working, Pinned and each computer, with the one taken pressed", () => {
    const search = vi.fn();
    const open = renderHomeScreen(both({ query: "" }), { ...noActions, search });
    expect(open.querySelector(".work-scopes")?.getAttribute("aria-label")).toBe(t("work.search.scopes"));
    expect(chips(open)).toEqual([
      [t("work.scope.all"), "true"],
      [t("work.scope.waiting", { n: 1 }), "false"],
      [t("work.scope.working", { n: 2 }), "false"],
      [t("spaces.pane.pinned"), "false"],
      ["맥북", "false"],
      ["Studio", "false"],
    ]);
    open.querySelectorAll<HTMLButtonElement>(".work-scope")[1].click();
    expect(search).toHaveBeenLastCalledWith({ query: "", scope: { kind: "waiting" } });

    const waiting = renderHomeScreen(both({ query: "", scope: { kind: "waiting" } }), noActions);
    expect(chips(waiting).map(([, pressed]) => pressed)).toEqual(["false", "true", "false", "false", "false", "false"]);
    expect(names(waiting)).toEqual(["docs"]);
    const studio = renderHomeScreen(both({ query: "", scope: { kind: "computer", label: "Studio" } }), noActions);
    expect(names(studio)).toEqual(["migrate"]);
    const pinned = renderHomeScreen(both({ query: "", scope: { kind: "pinned" } }), noActions);
    expect(names(pinned)).toEqual(["billing"]);
  });

  it("lists every row under a count until words are typed", () => {
    const screen = renderHomeScreen(both({ query: "" }), noActions);
    const heading = screen.querySelector(".work-results .group-heading");
    expect(heading?.firstElementChild?.textContent).toBe(t("work.search.rows"));
    expect(heading?.querySelector(".group-heading__count")?.textContent).toBe("4");
    expect(names(screen)).toHaveLength(4);
  });

  it("finds rows by name, words or project as they are typed, without drawing home anew", () => {
    const search = vi.fn();
    const typed = vi.fn();
    const screen = renderHomeScreen(both({ query: "" }), { ...noActions, search, typed });
    const input = screen.querySelector<HTMLInputElement>(".work-search__input")!;
    const type = (words: string) => {
      input.value = words;
      input.dispatchEvent(new Event("input"));
    };
    const heading = () => screen.querySelector(".work-results .group-heading")?.textContent;

    type("payments");
    expect(typed).toHaveBeenLastCalledWith({ query: "payments" });
    expect(names(screen)).toEqual(["billing"]);
    expect(heading()).toBe(t("work.search.matches.one"));
    type("REBUILT index");
    expect(names(screen)).toEqual(["index"]);
    type("i");
    expect(heading()).toBe(t("work.search.matches.other", { n: 3 }));
    type("nothing like it");
    expect(names(screen)).toEqual([]);
    expect(screen.querySelector(".work-search__none")?.textContent).toBe(t("work.search.none"));
    expect(search).not.toHaveBeenCalled();
    // The field is the same one: the keyboard stays up.
    expect(screen.querySelector(".work-search__input")).toBe(input);
  });

  it("limits the Work search field to 80 characters", () => {
    const screen = renderHomeScreen(both({ query: "" }), noActions);
    expect(screen.querySelector<HTMLInputElement>(".work-search__input")?.maxLength).toBe(80);
  });

  it("shows an empty search together with every computer it missed, without a zero-matches heading", () => {
    const missed = [
      { computer: "Workshop", why: "unreachable" },
      { computer: "Studio", why: "old" },
      { computer: "Office", why: "failed" },
    ] as const;
    const screen = renderHomeScreen({
      ...both({ query: "no such words" }),
      messages: { look: (_, show) => show({ hits: [], pending: false, more: false, missed }), stop: vi.fn() },
    }, noActions, NOW);
    const results = screen.querySelector(".work-results")!;
    expect(results.querySelector(".work-heading")).toBeNull();
    expect(results.querySelector(".work-search__none")?.textContent).toBe(t("work.conversations.noMatches"));
    expect([...results.querySelectorAll("[role=status]")].map((line) => line.textContent))
      .toEqual(missed.map(({ computer, why }) => t(`work.search.${why}`, { computer })));
  });

  it("uses the Conversations heading alongside Messages when message search is active", () => {
    const row = said("other", "Done", 1, {
      with: [{ principal: "other", kind: "agent", name: "review" }],
    });
    const hit = {
      talk: { key: recentKey("h1", row.conversation), row, source: inbox([row])[0] },
      message: { id: "m1", conversation: row.conversation, seq: 1, author: "other", body: "Fixed billing timeout.", mentions: [], clientId: "post", createdAtMs: NOW, replies: 0 },
    };
    const screen = renderHomeScreen({
      ...both({ query: "billing" }),
      messages: { look: (_, show) => show({ hits: [hit], pending: false, more: false, missed: [] }), stop: vi.fn() },
    }, noActions, NOW);
    const headings = [...screen.querySelectorAll(".work-results .group-heading")].map((h) => [
      h.firstElementChild?.textContent,
      h.querySelector(".group-heading__count")?.textContent,
    ]);
    expect(headings).toEqual([
      [t("work.search.rows"), "1"],
      [t("work.search.messages"), "1"],
    ]);
  });

  it("offers to narrow a search only while matching messages are visible in the scope", () => {
    const row = said("other", "Done", 1, {
      with: [{ principal: "other", kind: "agent", name: "review" }],
    });
    const hit = {
      talk: { key: recentKey("h1", row.conversation), row, source: inbox([row])[0] },
      message: { id: "m1", conversation: row.conversation, seq: 1, author: "other", body: "A timeout.", mentions: [], clientId: "post", createdAtMs: NOW, replies: 0 },
    };
    const results = (pinned: boolean) => renderHomeScreen({
      ...both({ query: "timeout", ...(pinned ? { scope: { kind: "pinned" as const } } : {}) }),
      messages: { look: (_, show) => show({ hits: [hit], pending: false, more: true, missed: [] }), stop: vi.fn() },
    }, noActions, NOW).querySelector(".work-results")!.textContent;
    expect(results(false)).toContain(t("work.search.more"));
    const empty = results(true);
    expect(empty).toContain(t("work.conversations.noMatches"));
    expect(empty).not.toContain(t("work.search.more"));
  });

  it("distinguishes matches with the same name, project and computer and opens each by its own sequence", () => {
    const openTalk = vi.fn();
    const hits = ["one", "two"].map((id, index) => {
      const row = said(id, "Done", 1, {
        with: [{ principal: id, kind: "agent", agentId: id, name: "review", project: "Atlas" }],
      });
      return {
        talk: { key: recentKey("h1", row.conversation), row, source: inbox([row])[0] },
        message: { id, conversation: row.conversation, seq: index + 1, author: id, body: "A timeout.", mentions: [], clientId: id, createdAtMs: NOW, replies: 0 },
      };
    });
    const screen = renderHomeScreen({
      ...both({ query: "timeout" }),
      messages: { look: (_, show) => show({ hits, pending: false, more: false, missed: [] }), stop: vi.fn() },
    }, { ...noActions, openTalk }, NOW);
    const buttons = [...screen.querySelectorAll<HTMLButtonElement>(".work-match")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0].textContent).not.toBe(buttons[1].textContent);
    for (const [index, button] of buttons.entries()) {
      expect(button.textContent).toContain("review");
      expect(button.textContent).toContain("Atlas");
      expect(button.querySelector("time")?.dateTime).toBe(new Date(NOW).toISOString());
      button.click();
      expect(openTalk).toHaveBeenLastCalledWith({ ...hits[index].talk, match: index + 1 });
    }
  });

  it("clears its words with the clear button, and closes with Cancel", () => {
    const search = vi.fn();
    const typed = vi.fn();
    const screen = renderHomeScreen(both({ query: "docs" }), { ...noActions, search, typed });
    const clear = screen.querySelector<HTMLButtonElement>(".work-search__clear")!;
    expect(screen.querySelector<HTMLInputElement>(".work-search__input")?.value).toBe("docs");
    expect(clear.hidden).toBe(false);
    clear.click();
    expect(typed).toHaveBeenLastCalledWith({ query: "" });
    expect(clear.hidden).toBe(true);
    expect(names(screen)).toHaveLength(4);
    screen.querySelector<HTMLButtonElement>(".work-search__cancel")?.click();
    expect(search).toHaveBeenCalledWith(undefined);
  });

  it("takes the foot away while it is open", () => {
    expect(renderHomeScreen(both(), noActions).querySelector(".work-foot")).not.toBeNull();
    expect(renderHomeScreen(both({ query: "" }), noActions).querySelector(".work-foot")).toBeNull();
  });
});

describe("the foot", () => {
  const foot = (overrides: Partial<CensusModel>) => {
    const screen = renderHomeScreen(model(overrides), noActions);
    return {
      words: screen.querySelector(".work-foot__computers")?.textContent,
      on: screen.querySelector(".work-foot__dot")?.classList.contains("work-foot__dot--on"),
    };
  };
  const dot = (overrides: Partial<CensusModel>) =>
    [...(renderHomeScreen(model(overrides), noActions).querySelector(".work-foot__dot")?.classList ?? [])];

  it("says how many of the paired computers are connected", () => {
    expect(foot({})).toEqual({ words: t("work.foot.noComputer"), on: false });
    expect(foot({ computers: { paired: 2, connected: 0 } })).toEqual({ words: t("work.foot.noComputer"), on: false });
    expect(foot({ computers: { paired: 2, connected: 1 } })).toEqual({
      words: t("work.foot.someComputers", { n: 1, of: 2 }),
      on: false,
    });
    expect(foot({ computers: { paired: 1, connected: 1 } })).toEqual({ words: t("work.foot.computers.one"), on: true });
    expect(foot({ computers: { paired: 3, connected: 3 } })).toEqual({
      words: t("work.foot.computers.other", { n: 3 }),
      on: true,
    });
  });

  it("is amber while some can't be reached, and names the only one", () => {
    const screen = renderHomeScreen(model({ computers: { paired: 3, connected: 2, away: "gpu-01" } }), noActions);
    expect(screen.querySelector(".work-foot__count")?.textContent).toBe(t("work.foot.cantReach", { name: "gpu-01" }));
    // The name and the words around it are runs of their own: the line breaks only between them.
    const whole = screen.querySelector(".work-foot__count .text-whole")?.textContent ?? "";
    expect(whole).toContain("gpu-01");
    const words = [...screen.querySelectorAll(".work-foot__count .work-foot__words")].map((each) => each.textContent);
    expect(words).toEqual([screen.querySelector(".work-foot__count")?.textContent?.replace(whole, "").trim()]);
    expect(dot({ computers: { paired: 3, connected: 2, away: "gpu-01" } })).toEqual(["work-foot__dot", "work-foot__dot--away"]);
    expect(dot({ computers: { paired: 3, connected: 1 } })).toEqual(["work-foot__dot", "work-foot__dot--away"]);
    expect(dot({ computers: { paired: 3, connected: 0 } })).toEqual(["work-foot__dot"]);
    expect(dot({ computers: { paired: 3, connected: 3 } })).toEqual(["work-foot__dot", "work-foot__dot--on"]);
  });

  it("counts the computers that listed their sessions when it is told none", () => {
    expect(
      foot({
        hubs: [
          { hubId: "h1", hubLabel: "맥북", reachable: true, sessions: [] },
          { hubId: "h2", hubLabel: "Studio", reachable: false, sessions: [] },
        ],
      }).words,
    ).toBe(t("work.foot.someComputers", { n: 1, of: 2 }));
  });

  it("opens Settings, the computers sheet from the computers entry, and New from +", () => {
    const settings = vi.fn();
    const computers = vi.fn();
    const startNew = vi.fn();
    const screen = renderHomeScreen(model(ONE_DESKTOP), { ...noActions, settings, computers, startNew });
    const settingsButton = screen.querySelector<HTMLButtonElement>(".work-foot__settings");
    expect(settingsButton?.getAttribute("aria-label")).toBe(t("설정"));
    settingsButton?.click();
    screen.querySelector<HTMLButtonElement>(".work-foot__computers")?.click();
    const plus = screen.querySelector<HTMLButtonElement>(".work-foot__add");
    expect(plus?.getAttribute("aria-label")).toBe(t("새로 만들기"));
    plus?.click();
    // Each does what it says, and only that.
    for (const action of [settings, computers, startNew]) expect(action).toHaveBeenCalledOnce();
  });
});

/**
 * Nothing to list — Figma 3096:86335.
 *
 * The mockup draws one sentence, "mac-studio.local에 연결됨.", and that sentence
 * asserts a computer answered and had nothing. This screen reaches several
 * empty states and only one of them is that, so these tests pin which one
 * gets the mockup's sentence and which ones keep their own.
 */
describe("empty home", () => {
  const CONNECTED = {
    hubs: [{ hubId: "h1", hubLabel: "mac-studio.local", reachable: true, sessions: [] }],
  };

  it("names the computer that answered, and what to do next", () => {
    const screen = renderHomeScreen(model(CONNECTED), noActions);
    const text = screen.querySelector(".home__empty")?.textContent ?? "";

    expect(screen.querySelector(".home__empty-title")?.textContent).toBe(t("세션 없음"));
    expect(text).toContain(t("{hub}에 연결됨.", { hub: "mac-studio.local" }));
    expect(text).toContain(t("+를 눌러 에이전트를 시작하세요."));
    // The mark, not the six-dot loader: this screen has finished asking.
    expect(screen.querySelector(".home__empty-mark")).not.toBeNull();
    expect(screen.querySelector(".home__empty .dure-loader")).toBeNull();
    expect(screen.querySelector(".home__empty button")).toBeNull();
    // The + it points at stands in the foot.
    expect(screen.querySelector(".work-foot__add")).not.toBeNull();
  });

  /**
   * A computer that has not answered is not one without sessions. "+" starts an
   * agent on a computer that answers, so it is offered only beside one.
   */
  it("says which computer it waits for while a paired one has not answered", () => {
    const waiting = (overrides: Partial<CensusModel>) =>
      renderHomeScreen(model(overrides), noActions).querySelector(".home__empty");
    const title = (block: Element | null) => block?.querySelector(".home__empty-title")?.textContent;

    const alone = waiting({ unread: { awaiting: ["studio"], outdated: [] } });
    expect(title(alone)).toBe(t("home.awaiting.one", { computer: "studio" }));
    expect(alone?.querySelector(".dure-loader")).not.toBeNull();
    expect(alone?.querySelector(".home__empty-body")?.textContent).toBe(t("home.awaiting.body"));

    const beside = waiting({ ...CONNECTED, unread: { awaiting: ["studio"], outdated: [] } });
    expect(title(beside)).toBe(t("home.awaiting.one", { computer: "studio" }));
    expect(beside?.textContent).toContain(t("{hub}에 연결됨.", { hub: "mac-studio.local" }));
    expect(beside?.textContent).toContain(t("+를 눌러 에이전트를 시작하세요."));

    expect(title(waiting({ unread: { awaiting: ["studio", "lab"], outdated: [] } }))).toBe(
      t("home.awaiting.many", { count: 2 }),
    );
  });

  /** A remembered layout lists no session that nothing answered for. */
  it("lists nothing a remembered layout seats while nobody answers", () => {
    const screen = renderHomeScreen(
      model({
        layout: layout(
          {
            "s-1": { desktop: "Workspace", project: "agent-ide", order: 0 },
            "s-2": { desktop: "Workspace", project: "agent-ide", order: 1 },
          },
          ["Workspace"],
        ),
      }),
      noActions,
    );

    expect(screen.querySelector(".work-row")).toBeNull();
    expect(screen.querySelector(".home__empty-title")?.textContent).toBe(t("세션 없음"));
    expect(screen.querySelector(".home__empty-body")?.textContent).toContain(t("실행 중인 세션이 없습니다"));
  });

  /**
   * A census that lost a server did not succeed, and "연결됨" over it would be
   * the screen claiming a success it did not have, even without a failure card.
   */
  it("does not claim a connection when a server did not answer", () => {
    const screen = renderHomeScreen(
      model({
        ...CONNECTED,
        failures: [{ serverId: "srv-1", serverLabel: "Gate1", message: "연결하지 못했습니다" }],
        emptyMessage: t("대답한 서버가 없습니다 — 아래 이유를 확인하세요"),
      }),
      noActions,
    );
    const text = screen.querySelector(".home__empty")?.textContent ?? "";

    expect(text).not.toContain("mac-studio.local");
    expect(text).toContain(t("연결하지 못했습니다"));
    expect(screen.querySelector(".failures")).toBeNull();
  });

  /**
   * Two computers answered. Naming one of them hides the other, so the census's
   * own sentence stands instead.
   */
  it("names no computer when two answered", () => {
    const screen = renderHomeScreen(
      model({
        hubs: [
          { hubId: "h1", hubLabel: "mac-studio.local", reachable: true, sessions: [] },
          { hubId: "h2", hubLabel: "gate1", reachable: true, sessions: [] },
        ],
      }),
      noActions,
    );

    expect(screen.querySelector(".home__empty")?.textContent).not.toContain("mac-studio.local");
  });

  it("is not drawn over Search, which says itself that nothing matches", () => {
    const screen = renderHomeScreen(model({ ...CONNECTED, search: { query: "x" } }), noActions);
    expect(screen.querySelector(".home__empty")).toBeNull();
    expect(screen.querySelector(".work-search__none")?.textContent).toBe(t("work.search.none"));
  });
});

describe("phone update line", () => {
  const TWO = {
    hubs: [
      { hubId: "h1", hubLabel: "Studio", reachable: true, sessions: [hubSession("s-1")], newerPhoneFeature: 2 },
      { hubId: "h2", hubLabel: "Laptop", reachable: true, sessions: [hubSession("s-2")] },
    ],
  };

  /** The store lists `version`, as the phone last read it. */
  const storeLists = (version: string) =>
    readAppStore({ fetch: async () => Response.json({ results: [{ version }] }) });

  beforeEach(async () => {
    localStorage.clear();
    await storeLists("99.0");
  });
  afterEach(() => localStorage.clear());

  const words = (screen: HTMLElement) =>
    [...screen.querySelectorAll(".phone-update")].map((line) => line.querySelector(".phone-update__words")?.textContent);

  it("holds the line until the store lists a newer phone than this one", async () => {
    localStorage.clear();
    expect(renderHomeScreen(model(TWO), noActions).querySelector(".phone-update")).toBeNull();
    await storeLists("0.0.1");
    expect(renderHomeScreen(model(TWO), noActions).querySelector(".phone-update")).toBeNull();
  });

  it("names the computer that has features this version can't show, above the rows", () => {
    const screen = renderHomeScreen(model(TWO), noActions);
    expect(words(screen)).toEqual([t("home.phoneUpdate.one", { computer: "Studio" })]);
    const line = screen.querySelector(".phone-update")!;
    expect(line.compareDocumentPosition(screen.querySelector(".work-rows")!) & Node.DOCUMENT_POSITION_FOLLOWING)
      .toBeTruthy();
  });

  it("says it once for every computer ahead, naming them", () => {
    const ahead = (count: number) => [
      ...TWO.hubs.map((hub) => ({ ...hub, newerPhoneFeature: 2 })),
      { hubId: "h3", hubLabel: "Mini", reachable: true, sessions: [], newerPhoneFeature: 2 },
    ].slice(0, count);
    const said = (count: number) => words(renderHomeScreen(model({ hubs: ahead(count) }), noActions));

    expect(said(2)).toEqual([t("home.phoneUpdate.two", { first: "Laptop", second: "Studio" })]);
    expect(said(3)).toEqual([t("home.phoneUpdate.many", { computer: "Laptop", others: 2 })]);
  });

  it("says nothing while every computer serves what this phone shows", () => {
    const screen = renderHomeScreen(
      model({ hubs: TWO.hubs.map(({ newerPhoneFeature: _, ...hub }) => hub) }),
      noActions,
    );
    expect(screen.querySelector(".phone-update")).toBeNull();
  });

  it("opens the store page from Update, and puts the line away from its close", () => {
    const opened: string[] = [];
    const dismissed: unknown[] = [];
    const screen = renderHomeScreen(model(TWO), {
      ...noActions,
      openLink: (url) => opened.push(url),
      dismissPhoneUpdate: (notice) => dismissed.push(notice),
    });

    screen.querySelector<HTMLButtonElement>(".phone-update__update")?.click();
    screen.querySelector<HTMLButtonElement>(".phone-update__close")?.click();

    expect(opened).toEqual(["https://apps.apple.com/app/id6813029287"]);
    expect(dismissed).toEqual([{ kind: "features", computers: [{ hubId: "h1", computer: "Studio", feature: 2 }] }]);
    expect(screen.querySelector(".phone-update__close")?.getAttribute("aria-label")).toBe(t("common.close"));
  });

  it("offers neither button without the actions behind them", () => {
    const line = renderHomeScreen(model(TWO), noActions).querySelector(".phone-update");
    expect(line?.querySelector("button")).toBeNull();
  });

  /**
   * With nothing listed, Home says the sessions appear once the phone is
   * updated. It offers "+" only beside a computer an agent could show from.
   */
  it("offers + on the empty screen only beside a computer this version reads", () => {
    const empty = (hubs: CensusModel["hubs"]) =>
      renderHomeScreen(
        model({ census: [], hubs, unread: { awaiting: [], outdated: [{ hubId: "h3", hubLabel: "Mini" }] } }),
        noActions,
      ).querySelector(".home__empty-body")?.textContent;
    const start = t("+를 눌러 에이전트를 시작하세요.");

    expect(empty([])).toBe(t("home.phoneUpdate.empty"));
    expect(empty([{ hubId: "h3", hubLabel: "Mini", reachable: false, sessions: [] }])).not.toContain(start);
    const beside = empty([{ hubId: "h1", hubLabel: "Studio", reachable: true, sessions: [] }]);
    expect(beside).toContain(t("home.phoneUpdate.empty"));
    expect(beside).toContain(start);
  });

  /**
   * Nothing of a computer whose list this version can't read shows, so the
   * line says why instead, before the store lists a newer phone, without a
   * close. Update waits for the store, as everywhere.
   */
  it("says which computers' sessions this version can't show, and stays", async () => {
    localStorage.clear();
    await storeLists("0.0.1");
    const opened: string[] = [];
    const unread = { awaiting: [], outdated: [{ hubId: "h3", hubLabel: "Mini" }] };
    const draw = () =>
      renderHomeScreen(model({ ...TWO, unread }), {
        ...noActions,
        openLink: (url) => opened.push(url),
        dismissPhoneUpdate: () => {
          throw new Error("this line stays");
        },
      });
    const before = draw();
    expect(words(before)).toEqual([t("home.phoneUpdate.unreadable.one", { computer: "Mini" })]);
    expect(before.querySelector(".phone-update__close")).toBeNull();

    localStorage.clear();
    await storeLists("99.0");
    const screen = draw();
    expect(words(screen)).toEqual([
      `${t("home.phoneUpdate.unreadable.one", { computer: "Mini" })} ${t("home.phoneUpdate.update")}`,
    ]);
    screen.querySelector<HTMLButtonElement>(".phone-update__update")?.click();
    expect(opened).toEqual(["https://apps.apple.com/app/id6813029287"]);
  });
});
