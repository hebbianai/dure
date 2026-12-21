import { describe, expect, it, vi } from "vitest";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { RecentSource } from "@/lib/team/recentConversations";
import type { HomeRow } from "./homeProjection";
import { agentWay, homeTalks, renderHomeTalks, TALKS_FOLD } from "./homeTalks";
import { t } from "./i18n";
import { placeId } from "./personalPlaces";
import { relativeTime } from "./relativeTime";

const NOW = new Date(2026, 11, 20, 14, 5).getTime();

const row = (name: string, atMs: number, more: Partial<TeamRecentConversation> = {}): TeamRecentConversation => ({
	conversation: `cnv-${name}`,
	kind: "dm",
	with: [{ principal: `prn-${name}`, kind: "agent", agentId: `agent-${name}`, name }],
	newest: { seq: 1, atMs, author: `prn-${name}`, text: `${name}\nsays`, files: 0 },
	unread: 0,
	asking: 0,
	lastReadSeq: 1,
	...more,
});
const source = (rows: TeamRecentConversation[], more: Partial<RecentSource> = {}): RecentSource => ({
	id: "hub-1",
	label: "Laptop",
	reachable: true,
	readAtMs: NOW,
	rows,
	...more,
});
/** An agent as home lists it. */
const listed = (name: string, ready = true, displayState = "working") =>
	({
		agentId: `agent-${name}`,
		provider: "claude",
		projectName: "dure",
		displayState,
		row: { source: { kind: "hub", hubId: "hub-1", reachable: true, session: { session_id: name, ready, provider_id: "claude", lifecycle: "running" } } },
	}) as unknown as HomeRow;

const draw = (sources: RecentSource[], open = false, rows: HomeRow[] = [], actions = {}) =>
	renderHomeTalks(homeTalks(sources, rows), open, NOW, actions);
const names = (section: HTMLElement | undefined) =>
	[...(section?.querySelectorAll(".talks__agent") ?? [])].map((each) => each.textContent);

describe("homeTalks", () => {
	it("has no section while no agent said anything", () => {
		expect(draw([])).toBeUndefined();
		expect(draw([source([])])).toBeUndefined();
	});

	it("shows what waits on top with its count, and the newest of the rest", () => {
		const section = draw([
			source([row("new", NOW - 1), row("old", NOW - 9), row("older", NOW - 99), row("asks", NOW - 50, { unread: 2 })]),
		]);
		expect(names(section)).toEqual(["asks", "new", "old"]);
		expect(section?.querySelector(".group-heading__count")?.textContent).toBe("1");
		expect(section?.querySelector(".talks__all")?.textContent).toBe(t("home.talks.all", { n: 4 }));
		expect(section?.querySelector(".talks__words")?.textContent).toBe("asks says");
	});

	it("keeps the agents below in reach however many wait, and opens to all of them", () => {
		const many = Array.from({ length: 12 }, (_, index) => row(`a${index}`, NOW - index, { unread: 1 }));
		expect(names(draw([source(many)]))).toHaveLength(5);
		const setFoldOpen = vi.fn();
		const open = draw([source(many)], true, [], { setFoldOpen });
		expect(names(open)).toHaveLength(12);
		open?.querySelector<HTMLButtonElement>(".talks__all")?.click();
		expect(setFoldOpen).toHaveBeenCalledWith(TALKS_FOLD, false);
	});

	it("counts nothing while nothing waits", () => {
		const section = draw([source([row("new", NOW)])]);
		expect(section?.querySelector(".group-heading__count")).toBeNull();
		expect(section?.querySelector(".talks__all")).toBeNull();
	});

	it("wears the mark of a wait while a message waits, and the agent's own otherwise", () => {
		const section = draw([source([row("login", NOW, { asking: 1 }), row("docs", NOW - 1), row("gone", NOW - 2)])], false, [
			listed("login"),
			listed("docs"),
		]);
		const tones = [...(section?.querySelectorAll(".talks__row") ?? [])].map(
			(each) => each.querySelector(".agent-status-dot")?.getAttribute("data-agent-tone") ?? "none",
		);
		expect(tones).toEqual(["attention", "live", "none"]);
		expect(section?.querySelector(".talks__spoken")?.textContent).toBe(t("home.talks.asks"));
	});

	it("says once which computer can't be reached, and opens its rows all the same", () => {
		const openTalk = vi.fn();
		const section = draw(
			[source([row("away", NOW - 9)], { id: "hub-2", label: "Studio", reachable: false }), source([row("here", NOW)])],
			false,
			[],
			{ openTalk },
		);
		const stale = [...(section?.querySelectorAll(".talks__stale") ?? [])].map((each) => each.textContent);
		expect(stale).toHaveLength(1);
		expect(stale[0]).toContain("Studio");
		[...(section?.querySelectorAll<HTMLButtonElement>(".talks__open") ?? [])][1].click();
		expect(openTalk.mock.calls[0][0]).toMatchObject({ source: { id: "hub-2" }, row: { conversation: "cnv-away" } });
	});

	it("names the server on a server's rows, and only the time on this computer's", () => {
		const server = source([row("deploy", NOW - 2 * 60_000)], { id: placeId("hub-1", "gate"), label: "build-01" });
		const section = draw([server, source([row("docs", NOW - 3 * 60_000)])]);
		const when = [...(section?.querySelectorAll(".talks__when") ?? [])].map((each) => each.textContent);
		expect(names(section)).toEqual(["deploy", "docs"]);
		expect(when).toEqual([`build-01 · ${relativeTime(NOW - 2 * 60_000, NOW)}`, relativeTime(NOW - 3 * 60_000, NOW)]);
		// The name is a part of its own, which a long one is cut in.
		expect([...(section?.querySelectorAll(".talks__where") ?? [])].map((each) => each.textContent)).toEqual(["build-01"]);
	});

	it("finds the way to the agent only where its session opens", () => {
		const open = vi.fn();
		const way = agentWay([listed("login")], "agent-login", open);
		expect(way.project).toBe("dure");
		way.open?.();
		expect(open).toHaveBeenCalledTimes(1);
		expect(agentWay([listed("login", false, "exited")], "agent-login", open).open).toBeUndefined();
		expect(agentWay([], "agent-login", open)).toEqual({});
	});
});
