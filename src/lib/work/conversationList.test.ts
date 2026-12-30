import { describe, expect, it } from "vitest";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	type ListAgent,
	findWorkConversations,
	rowMarkState,
	shownWorkRow,
	type NamedWorkRow,
	workConversationList,
	alikeAgentDetails,
	workRowDetails,
} from "@/lib/work/conversationList";

const agent = (id: string, more: Partial<ListAgent> = {}): ListAgent => ({
	id,
	profile: "local",
	managed: false,
	leads: false,
	needsPerson: false,
	session: "live",
	...more,
});

const direct = (
	agentId: string,
	atMs: number,
	more: Partial<DirectConversation> & { profile?: string } = {},
): DirectConversation => {
	const { profile = "local", ...rest } = more;
	return {
		conversation: `dm-${agentId}`,
		kind: "dm",
		with: [
			{ principal: "p-person", kind: "person" },
			{ principal: `p-${agentId}`, kind: "agent", agentId },
		],
		newest: { seq: 1, atMs, author: `p-${agentId}`, text: "hello", files: 0 },
		unread: 0,
		lastReadSeq: 1,
		key: `${profile} dm-${agentId}`,
		source: { profile },
		notSent: false,
		...rest,
	};
};

const keys = (list: ReturnType<typeof workConversationList>) => list.rows.map((row) => row.key);

/** The person didn't trust the folder of its start, which ended at `at`. */
const declinedStarts = (at: number) => new Map([["local\na", { folderDeclined: true, startFailedAtMs: at } as const]]);

describe("a start whose folder the person declined (#4391)", () => {
	const waiting = new Map([["local\na", { sinceMs: 10 }]]);
	const [quiet, other] = [direct("a", 50), direct("b", 90)];

	it("doesn't wait for the person, whichever client names it, and stands by its newest words", () => {
		const phone = { ...quiet, failedStart: { stage: "folder_not_trusted", startFailedAtMs: 10 } } as const;
		const lists = [
			workConversationList([], [phone, other], undefined, waiting),
			workConversationList([], [quiet, other], undefined, waiting, declinedStarts(10)),
		];
		for (const list of lists) {
			expect(keys(list)).toEqual(["local\nb", "local\na"]);
			expect(list.rows[1]).toMatchObject({ waits: false, direct: { failedStart: phone.failedStart } });
			expect(list.rows[1].startWaits).toBeUndefined();
		}
	});

	it("leaves words of it that the person didn't read, and every other failed start, waiting", () => {
		const unread = workConversationList([], [{ ...quiet, unread: 1 }], undefined, waiting, declinedStarts(10));
		expect(unread.rows[0].waits).toBe(true);
		const failed = { ...quiet, failedStart: { stage: "runtime_launch", startFailedAtMs: 10 } } as const;
		for (const each of [quiet, failed]) {
			const list = workConversationList([], [each, other], undefined, waiting, new Map([["local\na", {}]]));
			expect(keys(list)).toEqual(["local\na", "local\nb"]);
			expect(list.rows[0]).toMatchObject({ waits: true, startWaits: true });
		}
	});

	it("is nothing of an agent that is listed after all", () => {
		const list = workConversationList([agent("a")], [quiet], undefined, undefined, declinedStarts(10));
		expect(list.rows[0].direct).toBe(quiet);
	});
});

describe("workConversationList", () => {
    it("opens the just-started conversation first without mixing identical ids on another backend", () => {
        const list = workConversationList([agent("waiting", { needsPerson: true })],
            [direct("new", 10), direct("new", 20, { profile: "server" })], "local\nnew");
        expect(keys(list)).toEqual(["local\nnew", "local\nwaiting", "server\nnew"]);
    });
	it("puts what waits for the person first, then the newest words, then agents that said nothing yet", () => {
		const list = workConversationList(
			[agent("quiet-1"), agent("old"), agent("asks"), agent("new"), agent("quiet-2"), agent("blocked", { needsPerson: true })],
			[direct("old", 100), direct("asks", 50, { asking: 1, lastReadSeq: 1 }), direct("new", 300)],
		);
		expect(keys(list)).toEqual([
			"local\nasks",
			"local\nblocked",
			"local\nnew",
			"local\nold",
			"local\nquiet-1",
			"local\nquiet-2",
		]);
		expect(list.rows.map((row) => row.waits)).toEqual([true, true, false, false, false, false]);
	});

	it("keeps a pinned agent whose session ended, and moves no row for its pin", () => {
		const list = workConversationList(
			[
				agent("resting"),
				agent("ended", { pinned: 0, session: "ended" }),
				agent("gone", { session: "ended" }),
				agent("waiting", { needsPerson: true }),
				agent("both", { pinned: 1, needsPerson: true }),
			],
			[],
		);
		// What waits first, as without pins: the pinned ones get their own
		// group where the list is organized.
		expect(keys(list)).toEqual(["local\nwaiting", "local\nboth", "local\nresting", "local\nended"]);
		expect(list.every.map((row) => row.key)).toContain("local\ngone");
	});

	it("lets a row whose agent isn't running stand by its time while only the person's message waits for it", () => {
		const mine = (agentId: string, atMs: number) =>
			direct(agentId, atMs, { newest: { seq: 2, atMs, author: "p-person", text: "still there?", files: 0 }, lastReadSeq: 2 });
		const list = workConversationList(
			[agent("older"), agent("stopped", { session: "ended" }), agent("newer")],
			[direct("older", 100), mine("stopped", 200), direct("newer", 300)],
		);
		expect(keys(list)).toEqual(["local\nnewer", "local\nstopped", "local\nolder"]);
		expect(list.rows.map((row) => row.waits)).toEqual([false, false, false]);
	});

	it("waits for the person while nobody knows whether the agent has a message of theirs (#4301)", () => {
		const mine = (agentId: string, atMs: number, more: Partial<DirectConversation> = {}) =>
			direct(agentId, atMs, { newest: { seq: 2, atMs, author: "p-person", text: "still there?", files: 0 }, lastReadSeq: 2, ...more });
		const lost = { messagesUnconfirmed: true as const };
		const removed = mine("removed", 400, lost);
		const list = workConversationList(
			[agent("newer"), agent("lost"), agent("waits")],
			[direct("newer", 300), mine("lost", 100, lost), mine("waits", 200), { ...removed, with: removed.with.map((party) => ({ ...party, here: false })) }],
		);
		// It stands before newer words. A message that only waits, and one for
		// an agent that was removed, keep their place.
		expect(list.rows.map((row) => [row.key, row.waits])).toEqual([
			["local\nlost", true],
			["local\nremoved", false],
			["local\nnewer", false],
			["local\nwaits", false],
		]);
	});

	it("leaves a stopped agent's such row in its place, until the agent is resumed (#4301)", () => {
		const lost = (agentId: string, atMs: number) =>
			direct(agentId, atMs, {
				newest: { seq: 2, atMs, author: "p-person", text: "still there?", files: 0 },
				lastReadSeq: 2,
				messagesUnconfirmed: true,
			});
		const rows = (stopped: Partial<ListAgent>) =>
			workConversationList(
				[agent("newer"), agent("stopped", stopped), agent("moved")],
				[direct("newer", 300), lost("stopped", 100), lost("moved", 200)],
			).rows.map((row) => [row.key, row.waits]);
		// A stopped agent takes nothing until someone resumes it, so nothing calls
		// the person for it. One that runs somewhere else stands on top.
		expect(rows({ session: "ended" })).toEqual([
			["local\nmoved", true],
			["local\nnewer", false],
			["local\nstopped", false],
		]);
		// Resumed, it waits like the others. So does one the app can't reach, which
		// proves no stop, one that exited by itself, and one at rest whose computer
		// doesn't answer.
		for (const now of [
			{ session: "live" },
			{ session: "unreached" },
			{ session: "ended", needsPerson: true },
			{ session: "ended", restingSince: 50 },
		] as const)
			expect(rows(now)).toEqual([
				["local\nmoved", true],
				["local\nstopped", true],
				["local\nnewer", false],
			]);
	});

	it("counts an unread word as waiting", () => {
		const list = workConversationList([agent("a"), agent("b")], [direct("a", 300), direct("b", 100, { unread: 2 })]);
		expect(keys(list)).toEqual(["local\nb", "local\na"]);
	});

	it("lists every agent whose session goes on, also one another agent started that never spoke", () => {
		const list = workConversationList(
			[
				agent("lead"),
				agent("silent-worker", { managed: true }),
				agent("speaking-worker", { managed: true }),
				agent("stuck-worker", { managed: true, needsPerson: true }),
				agent("ended-silent", { session: "ended" }),
				agent("ended-spoke", { session: "ended" }),
			],
			[direct("speaking-worker", 10), direct("ended-spoke", 5)],
		);
		expect(keys(list)).toEqual([
			"local\nstuck-worker",
			"local\nspeaking-worker",
			"local\nended-spoke",
			"local\nlead",
			"local\nsilent-worker",
		]);
		// Only an ended agent with nothing for the person is left to search.
		expect(list.every.map((row) => row.key).filter((key) => !keys(list).includes(key))).toEqual(["local\nended-silent"]);
	});

	it("puts an agent that leads others before the rest that said nothing yet, and leaves out an ended lead", () => {
		const list = workConversationList(
			[
				agent("top"),
				agent("lead-under-top", { managed: true, leads: true }),
				agent("worker", { managed: true }),
				agent("ended-lead", { managed: true, leads: true, session: "ended" }),
			],
			[],
		);
		expect(keys(list)).toEqual(["local\nlead-under-top", "local\ntop", "local\nworker"]);
	});

	it("puts an agent just made at the top until others have newer words, though it has a manager and never spoke", () => {
		const made = agent("made", { managed: true, startedAt: 200 });
		const before = [agent("spoke"), made, agent("unrecorded", { leads: true, activityAt: 900 })];
		expect(keys(workConversationList(before, [direct("spoke", 100)]))).toEqual([
			"local\nmade",
			"local\nspoke",
			"local\nunrecorded",
		]);
		// Someone else's newer words go above it; its own work since doesn't move it.
		const working = { ...made, activityAt: 950 };
		expect(keys(workConversationList([agent("spoke"), working, agent("later")], [direct("spoke", 100), direct("later", 300)]))).toEqual([
			"local\nlater",
			"local\nmade",
			"local\nspoke",
		]);
	});

	it("stands by its words, not by when it was made, once an agent has words for the person", () => {
		const list = workConversationList(
			[agent("made-late", { startedAt: 500 }), agent("spoke")],
			[direct("made-late", 100), direct("spoke", 300)],
		);
		expect(keys(list)).toEqual(["local\nspoke", "local\nmade-late"]);
	});

	it("keeps an agent whose making wasn't recorded after those that have words or a time of making", () => {
		const list = workConversationList(
			[agent("unrecorded", { activityAt: 999 }), agent("made-long-ago", { startedAt: 1 }), agent("spoke")],
			[direct("spoke", 100)],
		);
		expect(keys(list)).toEqual(["local\nspoke", "local\nmade-long-ago", "local\nunrecorded"]);
	});

	it("puts sessions it can't reach below the others that said nothing yet, and keeps them listed", () => {
		const list = workConversationList(
			[
				agent("unreached-lead", { leads: true, session: "unreached", activityAt: 500 }),
				agent("unreached", { session: "unreached", activityAt: 400 }),
				agent("live", { activityAt: 1 }),
				agent("live-lead", { leads: true }),
			],
			[],
		);
		expect(keys(list)).toEqual([
			"local\nlive-lead",
			"local\nlive",
			"local\nunreached-lead",
			"local\nunreached",
		]);
	});

	it("puts leads first among agents that said nothing yet, then the one active last", () => {
		const list = workConversationList(
			[
				agent("never-seen"),
				agent("old", { activityAt: 10 }),
				agent("old-lead", { leads: true, activityAt: 50 }),
				agent("recent", { activityAt: 300 }),
				agent("lead-under-another", { managed: true, leads: true, activityAt: 200 }),
				agent("middle", { activityAt: 100 }),
				agent("spoke", { activityAt: 1 }),
				agent("asks", { needsPerson: true, activityAt: 2 }),
			],
			[direct("spoke", 5)],
		);
		expect(keys(list)).toEqual([
			"local\nasks",
			"local\nspoke",
			"local\nlead-under-another",
			"local\nold-lead",
			"local\nrecent",
			"local\nmiddle",
			"local\nold",
			"local\nnever-seen",
		]);
	});

	it("puts the leads before many old agents that started before them", () => {
		const old = Array.from({ length: 24 }, (_, index) => agent(`old-${index}`, { activityAt: index }));
		const leads = ["lead-a", "lead-b", "lead-c"].map((id) => agent(id, { leads: true }));
		const first = keys(workConversationList([...old, ...leads], []));
		expect(first.slice(0, 3)).toEqual(["local\nlead-a", "local\nlead-b", "local\nlead-c"]);
		expect(first[3]).toBe("local\nold-23");
	});

	it("tells agents with the same id on two computers apart", () => {
		const list = workConversationList(
			[agent("same"), agent("same", { profile: "server" })],
			[direct("same", 100, { profile: "server" }), direct("same", 50)],
		);
		expect(list.rows.map((row) => [row.key, row.direct?.source.profile])).toEqual([
			["server\nsame", "server"],
			["local\nsame", "local"],
		]);
	});

	it("keeps a conversation whose agent this app doesn't list", () => {
		const list = workConversationList([agent("here")], [direct("gone", 100)]);
		expect(list.rows.map((row) => [row.key, row.agent?.id, row.direct?.conversation])).toEqual([
			["local\ngone", undefined, "dm-gone"],
			["local\nhere", "here", undefined],
		]);
	});
});

describe("rowMarkState", () => {
	it("is the session's own state while nothing waits for the person", () => {
		for (const state of ["working", "waiting", "exited", "unknown", undefined] as const) {
			expect(rowMarkState(false, state)).toBe(state);
		}
	});

	it("asks for the person while the row waits, whatever its session does", () => {
		for (const state of ["working", "waiting", "connecting", "exited", "unknown", undefined] as const) {
			expect(rowMarkState(true, state)).toBe("input");
		}
	});

	it("keeps the sign of a session that asks itself or failed", () => {
		for (const state of ["input", "blocked", "signedOut", "error"] as const) {
			expect(rowMarkState(true, state)).toBe(state);
		}
	});
});

describe("search over the Work list", () => {
	const agents = [
		agent("lead", { leads: true }),
		agent("worker", { managed: true }),
		agent("gone", { session: "ended" }),
		agent("spoke"),
	];
	const directs = [direct("spoke", 300, { newest: { seq: 1, atMs: 300, author: "p-spoke", text: "The migration passed.", files: 0 } })];
	const list = workConversationList(agents, directs);
	const names: Record<string, { name: string; project: string }> = {
		lead: { name: "Release lead", project: "dure" },
		worker: { name: "QA runner", project: "dure" },
		gone: { name: "Old bench", project: "bench" },
		spoke: { name: "Token migration", project: "auth" },
	};
	const found = (query: string) =>
		findWorkConversations(list.every, query, (row) => names[row.agent?.id ?? ""] ?? {}).map((row) => row.agent?.id);

	it("keeps an ended agent out of the list and within reach of search", () => {
		expect(keys(list)).toEqual(["local\nspoke", "local\nlead", "local\nworker"]);
		expect(list.every.map((row) => row.key)).toEqual(["local\nspoke", "local\nlead", "local\nworker", "local\ngone"]);
		expect(found("qa run")).toEqual(["worker"]);
		expect(found("old")).toEqual(["gone"]);
	});

	it("finds by name, by project and by the newest words, whatever the case", () => {
		expect(found("RELEASE")).toEqual(["lead"]);
		expect(found("dure")).toEqual(["lead", "worker"]);
		expect(found("migration passed")).toEqual(["spoke"]);
		expect(found("nothing like it")).toEqual([]);
	});

	it("finds every row while there is nothing to search for", () => {
		expect(found("  ")).toHaveLength(4);
	});

	it("finds a conversation whose agent the app doesn't list by the name it has there", () => {
		const elsewhere = workConversationList(
			[],
			[direct("far", 10, { with: [{ principal: "p-far", kind: "agent", agentId: "far", name: "Staging deploy" }] })],
		);
		expect(findWorkConversations(elsewhere.every, "staging", () => ({}))).toHaveLength(1);
	});

	it("finds waiting children by their displayed name or fallback agentId while keeping agent title precedence", () => {
		const waiting = workConversationList(
			[],
			[],
			undefined,
			new Map([
				["local\nreview", { child: { agentId: "review", name: "Patch reviewer", profile: "local", lead: "local\nlead" }, sinceMs: 10 }],
				["local\nblank", { child: { agentId: "worker-42", name: "   ", profile: "local", lead: "local\nlead" }, sinceMs: 9 }],
			]),
		);
		expect(findWorkConversations(waiting.every, "reviewer", () => ({})).map((row) => row.key)).toEqual(["local\nreview"]);
		expect(findWorkConversations(waiting.every, "worker-42", () => ({})).map((row) => row.key)).toEqual(["local\nblank"]);
		expect(findWorkConversations(waiting.every, "Custom title", () => ({ name: "Custom title" })).map((row) => row.key)).toEqual([
			"local\nreview",
			"local\nblank",
		]);
	});

	it("is the list itself when it leaves nobody out", () => {
		const whole = workConversationList([agent("a")], []);
		expect(whole.every).toBe(whole.rows);
	});

	it("keeps showing a chosen row the list leaves out, and shows the list's first with none chosen", () => {
		const shown = (of: typeof list, chosen: string | null) =>
			shownWorkRow(of, { chosen, opening: null, organizationOf: () => undefined, reading: false }).row?.key;
		expect(shown(list, "local\ngone")).toBe("local\ngone");
		expect(shown(list, null)).toBe("local\nspoke");
		// Agents the list leaves out show nothing by themselves.
		const endedOnly = workConversationList([agent("gone", { session: "ended" })], []);
		expect(endedOnly.rows).toEqual([]);
		expect(shown(endedOnly, null)).toBeUndefined();
	});
});

describe("shownWorkRow", () => {
	const organizationOf = (profile: string) => ({ local: "org-local", "server-a": "org-server" })[profile];
	const list = workConversationList(
		[agent("lead"), agent("worker", { managed: true })],
		[direct("lead", 300), direct("worker", 100, { profile: "server-a" })],
	);
	const shown = (
		chosen: string | null,
		place: { organization: string; conversation: string } | null,
		{ reading = false, fresh = false } = {},
	) => {
		const opening = place && { ...place, fresh };
		const { row, waiting } = shownWorkRow(list, { chosen, opening, organizationOf, reading });
		return { key: row?.key, waiting };
	};

	it("shows the row chosen, or the first", () => {
		expect(shown(null, null)).toEqual({ key: "local\nlead", waiting: false });
		expect(shown("server-a\nworker", null)).toEqual({ key: "server-a\nworker", waiting: false });
		expect(shown("gone", null)).toEqual({ key: "local\nlead", waiting: false });
	});

	it("shows the conversation an alert asks for, by its backend's workspace and its id there", () => {
		expect(shown("local\nlead", { organization: "org-server", conversation: "dm-worker" })).toEqual({
			key: "server-a\nworker",
			waiting: false,
		});
		// The same id in another workspace is another conversation.
		expect(shown("local\nlead", { organization: "org-local", conversation: "dm-worker" }).key).toBe("local\nlead");
	});

	it("chooses nothing in its place while it may still come, and gives up once it can't", () => {
		const elsewhere = { organization: "org-server", conversation: "dm-new" };
		// A backend is still read, or a list read before reads again.
		expect(shown("local\nlead", elsewhere, { reading: true })).toEqual({ key: undefined, waiting: true });
		expect(shown("local\nlead", elsewhere, { fresh: true })).toEqual({ key: undefined, waiting: true });
		expect(shown("local\nlead", elsewhere)).toEqual({ key: "local\nlead", waiting: false });
		// Found, it shows while the others are still read.
		expect(shown(null, { organization: "org-local", conversation: "dm-lead" }, { reading: true, fresh: true })).toEqual({
			key: "local\nlead",
			waiting: false,
		});
	});
});

describe("alikeAgentDetails", () => {
	const fixer = (key: string, facts: object = {}) => ({ key, reads: "Fixer\nshop", ...facts });
	const now = new Date(2027, 0, 10).getTime();
	const at = (day: number, hour: number) => new Date(2026, 11, day, hour, 40).getTime();

	it("says nothing of an agent that reads like no other", () => {
		expect(alikeAgentDetails([fixer("a", { branch: "main" }), { key: "b", reads: "Docs", branch: "main" }])).toEqual(new Map());
	});

	it("keeps the listed agent's branch and dates only its unlisted namesake in the same place", () => {
		const details = alikeAgentDetails([
			fixer("known", { branch: "main", startedAt: 1 }),
			fixer("unlisted", { lastMessageAt: at(24, 15) }),
			{ key: "elsewhere", reads: "Fixer\nsite", lastMessageAt: at(24, 11) },
		], "en", now);
		expect([...details]).toEqual([["known", { where: "main" }], ["unlisted", { lastMessage: "Dec 24" }]]);
	});

	it("adds the time only to last messages whose dates read alike", () => {
		const details = alikeAgentDetails([
			fixer("a", { lastMessageAt: at(24, 15) }),
			fixer("b", { lastMessageAt: at(24, 9) }),
			fixer("c", { lastMessageAt: at(22, 9) }),
		], "en", now);
		expect(details).toEqual(new Map([
			["a", { lastMessage: "Dec 24, 3:40 PM" }],
			["b", { lastMessage: "Dec 24, 9:40 AM" }],
			["c", { lastMessage: "Dec 22" }],
		]));
	});

	it("keeps the usual clock for recent messages, even when two read the same to the minute", () => {
		const today = new Date(2027, 0, 10, 9, 40).getTime();
		const yesterday = new Date(2027, 0, 9, 9, 40).getTime();
		const details = alikeAgentDetails([
			fixer("a", { lastMessageAt: today }),
			fixer("b", { lastMessageAt: today + 1000 }),
			fixer("c", { lastMessageAt: yesterday }),
		], "en", today + 2000);
		expect(details).toEqual(new Map([
			["a", { lastMessage: "9:40 AM" }],
			["b", { lastMessage: "9:40 AM" }],
			["c", { lastMessage: "Sat 9:40 AM" }],
		]));
	});

	it("tells those that read alike apart by branch, else by folder", () => {
		expect(alikeAgentDetails([fixer("a", { branch: "agent/a" }), fixer("b", { branch: "agent/b" })])).toEqual(
			new Map([["a", { where: "agent/a" }], ["b", { where: "agent/b" }]]),
		);
		expect(
			alikeAgentDetails([
				fixer("a", { branch: "main", worktreePath: "/dev/shop" }),
				fixer("b", { branch: "main", worktreePath: "/dev/shop-2" }),
			]),
		).toEqual(new Map([["a", { where: "shop" }], ["b", { where: "shop-2" }]]));
	});

	it("says when each started where any two share branch and folder, and nothing of one it doesn't know", () => {
		const same = { branch: "main", worktreePath: "/dev/shop" };
		expect(
			alikeAgentDetails([
				fixer("a", { ...same, startedAt: 1 }),
				fixer("b", { ...same, startedAt: 2 }),
				fixer("c", { branch: "agent/c", worktreePath: "/dev/c", startedAt: 3 }),
				fixer("unlisted"),
			]),
		).toEqual(new Map([["a", { startedAt: 1 }], ["b", { startedAt: 2 }], ["c", { startedAt: 3 }]]));
		// Made before starts were kept: the branch tells at least one apart.
		expect(alikeAgentDetails([fixer("a", same), fixer("b", same), fixer("c", { branch: "agent/c" })])).toEqual(
			new Map([["a", { where: "main" }], ["b", { where: "main" }], ["c", { where: "agent/c" }]]),
		);
	});
});

describe("workRowDetails", () => {
	const place = (key: string, name: string, computer: string, agent?: NamedWorkRow["agent"]): NamedWorkRow => ({
		key,
		name,
		computer,
		...(agent ? { agent } : {}),
	});
	const checkout = (branch: string) => ({ name: branch, branch, worktreePath: `/work/${branch}` });

	it("adds nothing to names no other row has", () => {
		expect(workRowDetails([place("a", "lead", "This computer"), place("b", "docs", "Build server")])).toEqual(new Map());
	});

	it("keeps unlisted namesakes on one computer plain in the menu bar and quick message box", () => {
		expect(workRowDetails([place("a", "Fixer", "Studio"), place("b", "Fixer", "Studio")])).toEqual(new Map());
	});

	it("adds the computer to each row of a name that runs on more than one", () => {
		const details = workRowDetails([
			place("a", "dure lead", "This computer"),
			place("b", "dure lead", "Build server"),
			place("c", "docs", "Build server"),
		]);
		expect(details).toEqual(
			new Map([
				["a", ["This computer"]],
				["b", ["Build server"]],
			]),
		);
	});

	it("tells two of one name on one computer apart by where they work", () => {
		const details = workRowDetails([
			place("a", "dure", "This computer", checkout("agent/menu-bar")),
			place("b", "dure", "This computer", checkout("agent/tray")),
		]);
		expect(details).toEqual(
			new Map([
				["a", ["agent/menu-bar"]],
				["b", ["agent/tray"]],
			]),
		);
	});

	it("uses both where the computer alone leaves two alike", () => {
		const details = workRowDetails([
			place("a", "dure", "This computer", checkout("main")),
			place("b", "dure", "Build server", checkout("agent/one")),
			place("c", "dure", "Build server", checkout("agent/two")),
		]);
		expect(details).toEqual(
			new Map([
				["a", ["This computer"]],
				["b", ["Build server", "agent/one"]],
				["c", ["Build server", "agent/two"]],
			]),
		);
	});
});
