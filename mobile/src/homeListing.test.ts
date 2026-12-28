import { type RecentSource, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { describe, expect, it, vi } from "vitest";
import { agentWay, createHomeListing, launchOf, leadingTalk, type StartedTalk, startedTalk } from "./homeListing";
import type { HomeRow } from "./homeProjection";
import type { NewResult } from "./newAgent";
import { personalCommands } from "./personalCommands";
import { placeId } from "./personalPlaces";
import { watchCommands } from "./watchCommands";

it.each(["same", "other"])("reads a server again after open while the %s server has a read in flight", async (pending) => {
	vi.useFakeTimers();
	const id = "hub-1";
	const target = placeId(id, "build");
	const other = placeId(id, "test");
	const boxes = ["build", "test"].map((box_id) => ({ box_id, user: "me", host_key_fingerprints: [] }));
	const hub = { hubId: id, hubLabel: "Laptop", personal: true as const, reachable: true, sessions: [], boxes };
	const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockResolvedValue(() => {});
	const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockResolvedValueOnce({ failed: "remote_unsupported" });
	const command = vi.spyOn(personalCommands, "hubPersonalCommand").mockResolvedValue({
		result: { conversation: "cnv-new", principal: "prn-agent" },
	});
	const home = createHomeListing(() => ({
		hubs: [{ id, box_label: "Laptop", endpoint: "", relay_offered: true }],
		hubSessions: { [id]: hub }, hubErrors: {}, hubLayouts: {}, serverListings: {}, servers: [],
	}), vi.fn());
	try {
		home.landed();
		const notice = (place: string) => watch.mock.calls.find(([at]) => at === place)![1];
		notice(target)("ended");
		await vi.advanceTimersByTimeAsync(0);
		expect(home.reach().some((place) => place.id === target)).toBe(false);

		let finish!: () => void;
		query.mockImplementationOnce(() => new Promise((resolve) => {
			finish = () => resolve({ failed: "unavailable" });
		})).mockResolvedValue({ result: { answer: { answer: "recent", with: { organizationId: "org", items: [] } } } });
		if (pending === "same") {
			await vi.advanceTimersByTimeAsync(60_000);
			home.landed();
		} else {
			notice(other)("changed");
		}
		const talk = await home.openWith(target, "agent-1", { name: "Build", label: "Server" });
		expect(talk).toMatchObject({ source: { id: target }, row: { conversation: "cnv-new" } });
		expect(command).toHaveBeenCalledWith(target, { do: "open", agentId: "agent-1" });
		const reads = () => query.mock.calls.map(([place]) => place);
		const before = [target, pending === "same" ? target : other];
		expect(reads()).toEqual(before);
		finish();
		await vi.advanceTimersByTimeAsync(0);
		expect(reads()).toEqual([...before, target]);
		expect(home.reach()).toContainEqual(expect.objectContaining({ id: target, reachable: true }));
	} finally {
		home.dispose();
		vi.restoreAllMocks();
		vi.useRealTimers();
	}
});

it.each([
	["opens a kept start's conversation through its agent once newer ones crowd it out (#4311)", { result: { conversation: "cnv-old", principal: "prn-agent" } }, true],
	["says that a started conversation can't be opened when its agent can't either", { failed: "unavailable" as const }, false],
])("%s", async (_name, opened, found) => {
	const id = "hub-1";
	vi.spyOn(watchCommands, "hubPersonalWatch").mockResolvedValue(() => {});
	vi.spyOn(personalCommands, "hubPersonalQuery").mockResolvedValue({
		result: { answer: { answer: "recent", with: { organizationId: "org", items: [] } } },
	});
	const command = vi.spyOn(personalCommands, "hubPersonalCommand").mockResolvedValue(opened);
	const hub = { hubId: id, hubLabel: "Laptop", personal: true as const, reachable: true, sessions: [], boxes: [] };
	const home = createHomeListing(() => ({
		hubs: [{ id, box_label: "Laptop", endpoint: "", relay_offered: true }],
		hubSessions: { [id]: hub }, hubErrors: {}, hubLayouts: {}, serverListings: {}, servers: [],
	}), vi.fn());
	const result = {
		receipt: { state: "prompt_delivery_uncertain", plan: { agentId: "agent-1", request: { agentName: "Build" } } },
		conversation: { conversation: "cnv-old", seq: 3 },
		accountNotice: { reason: "planned", name: "Home" },
		placeNotice: { kind: "here", why: { reason: "room" } },
	} as unknown as NewResult;
	try {
		const started = home.started(id, result);
		if (found)
			await expect(started).resolves.toMatchObject({
				key: recentKey(id, "cnv-old"),
				source: { id, label: "Laptop" },
				row: { conversation: "cnv-old", with: [{ agentId: "agent-1", name: "Build" }] },
			});
		else await expect(started).rejects.toThrow("could not be read yet");
		// Kept for whenever the conversation opens, not only right after New.
		if (found) expect(launchOf(recentKey(id, "cnv-old"))).toEqual({
			seq: 3,
			notice: { reason: "planned", name: "Home" },
			place: { notice: { kind: "here", why: { reason: "room" } }, computer: "Laptop" },
		});
		expect(command).toHaveBeenCalledExactlyOnceWith(id, { do: "open", agentId: "agent-1" });
	} finally {
		home.dispose();
		vi.restoreAllMocks();
	}
});

/** An agent as home lists it. */
const listed = (name: string, ready = true, displayState = "working") =>
	({
		agentId: `agent-${name}`,
		provider: "claude",
		projectName: "dure",
		displayState,
		row: {
			source: {
				kind: "hub",
				hubId: "hub-1",
				reachable: true,
				session: { session_id: name, ready, provider_id: "claude", lifecycle: "running" },
			},
		},
	}) as unknown as HomeRow;

describe("the way from a conversation to its agent", () => {
	it("withholds the terminal after an unexpected exit even if the session still says ready", () => {
		const ready = listed("login");
		expect(agentWay([ready], "agent-login", vi.fn()).terminal).toBe(ready.row.source);
		const exited: HomeRow = { ...ready, need: { reason: "unexpected_exit" } };
		expect(agentWay([exited], "agent-login", vi.fn()).terminal).toBeUndefined();
	});

	it("is found only where the agent's session opens", () => {
		const open = vi.fn();
		const way = agentWay([listed("login")], "agent-login", open);
		expect(way.project).toBe("dure");
		way.open?.();
		expect(open).toHaveBeenCalledTimes(1);
		expect(agentWay([listed("login", false, "exited")], "agent-login", open).open).toBeUndefined();
		expect(agentWay([], "agent-login", open)).toEqual({});
	});

	it("passes the working turn only until the agent finishes, even with a stale display state", () => {
		const works = { workingSinceMs: 42, progressUnconfirmed: true, programReport: "Building" } as const;
		const view = { ...listed("login"), ...works };
		expect(agentWay([view], "agent-login", vi.fn()).works).toEqual(works);
		expect(agentWay([{ ...view, displayState: "waiting" }], "agent-login", vi.fn()).works).toBeUndefined();
		expect(agentWay([{ ...view, need: { reason: "unexpected_exit" } }], "agent-login", vi.fn()).works).toBeUndefined();
	});

	it("tells whether the agent works now, as its row's mark says", () => {
		expect(agentWay([listed("login")], "agent-login", vi.fn()).works).toBe(true);
		expect(agentWay([listed("login", true, "waiting")], "agent-login", vi.fn()).works).toBeUndefined();
		expect(agentWay([listed("login", false, "exited")], "agent-login", vi.fn()).works).toBeUndefined();
	});
});

describe("the conversation just started from New (#3125)", () => {
	const ME = "prn-me";
	/** The computer's conversations: each with `id`'s agent, its newest word
	 * number `seq` by `author`. */
	const said = (...rows: readonly (readonly [id: string, seq: number, author: string])[]): RecentSource[] => [
		{
			id: "hub-1",
			label: "Alpha Mac",
			reachable: true,
			readAtMs: 0,
			rows: rows.map(
				([id, seq, author]) =>
					({
						conversation: `cnv-${id}`,
						kind: "dm",
						with: [{ principal: `prn-${id}`, kind: "agent", agentId: `agent-${id}`, name: id }],
						newest: { seq, atMs: seq, author, text: "", files: 0 },
						unread: 0,
						lastReadSeq: seq,
					}) as TeamRecentConversation,
			),
		},
	];
	const key = (id: string) => recentKey("hub-1", `cnv-${id}`);
	const open = (id: string) => ({ talk: key(id) });
	/** `new` started over the open conversation `old`, with the person's first words. */
	const fresh = () => startedTalk(key("new"), open("old"), said(["new", 1, ME], ["old", 7, "prn-old"]));
	/** What leads after each step, by its key. */
	const through = (started: StartedTalk | undefined, steps: readonly Parameters<typeof leadingTalk>[]) =>
		steps.map(([, at, heard]) => {
			started = leadingTalk(started, at, heard);
			return started?.key;
		});
	const unanswered = said(["new", 1, ME], ["old", 7, "prn-old"]);

	it("leads Work until its agent first answers, and not again after", () => {
		expect(
			through(fresh(), [
				// Before the app has it open, and while it is.
				[undefined, open("old"), unanswered],
				[undefined, open("new"), unanswered],
				// Another agent's words, and more of the person's own, end nothing.
				[undefined, open("new"), said(["new", 2, ME], ["old", 8, "prn-old"])],
				[undefined, open("new"), said(["new", 3, "prn-new"], ["old", 8, "prn-old"])],
				[undefined, open("new"), said(["new", 4, ME], ["old", 8, "prn-old"])],
			]),
		).toEqual([key("new"), key("new"), key("new"), undefined, undefined]);
	});

	it("leads Work until the person opens another conversation, and not again when they come back", () => {
		expect(
			through(fresh(), [
				[undefined, open("new"), unanswered],
				[undefined, open("old"), unanswered],
				[undefined, open("new"), unanswered],
			]),
		).toEqual([key("new"), undefined, undefined]);
		// Another one opened before this phone drew the list with it open.
		expect(through(fresh(), [[undefined, open("third"), unanswered]])).toEqual([undefined]);
		// An agent's own session counts as another conversation.
		expect(
			through(fresh(), [
				[undefined, open("new"), unanswered],
				[undefined, { hubId: "hub-1", sessionId: "s-1" }, unanswered],
			]),
		).toEqual([key("new"), undefined]);
	});

	it("leads while no other conversation was opened, with none open when it started too", () => {
		const alone = startedTalk(key("new"), undefined, unanswered);
		expect(through(alone, [[undefined, undefined, unanswered], [undefined, open("new"), unanswered]])).toEqual([
			key("new"),
			key("new"),
		]);
		// One its computer doesn't list yet reads as not answered.
		expect(leadingTalk(startedTalk(key("new"), undefined, []), undefined, [])?.key).toBe(key("new"));
		expect(leadingTalk(undefined, open("new"), unanswered)).toBeUndefined();
	});
});
