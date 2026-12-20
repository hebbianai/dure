import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import {
	CAUGHT_UP_PAGE,
	CAUGHT_UP_PAGES,
	type CatchUpPorts,
	catchUpPlan,
	caughtUpAlerts,
	MAX_CAUGHT_UP,
	newestMarks,
	startChatAlertCatchUp,
} from "@/lib/team/chatAlertCatchUp";
import {
	type KeptAlertMarks,
	readAlertMarks,
	writeAlertMarks,
} from "@/lib/team/chatAlertMarks";
import {
	createChatAlertNotifier,
	GATHER_MS,
} from "@/lib/team/chatAlertNotifier";
import type { ChatAlertNotice } from "@/lib/team/chatAlerts";
import type {
	TeamAnswer,
	TeamQuery,
	TeamRange,
	TeamRefused,
} from "@/lib/team/client/contract";
import { UNREACHABLE } from "@/lib/team/client/reads";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import {
	emptyWorkspace,
	withAnswer,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { TeamMessage } from "@/lib/team/teamModel";

type Item = Extract<TeamAnswer, { answer: "conversations" }>["items"][number];

const dm = (
	id: string,
	lastSeq: number,
	read: number,
	extra: Partial<Item> = {},
): Item => ({
	conversation: {
		id,
		kind: "dm",
		visibility: "private",
		parties: ["mina", "ray"],
		lastSeq,
	},
	lastReadSeq: read,
	unread: lastSeq - read,
	mentions: 0,
	...extra,
});

const channel = (
	id: string,
	lastSeq: number,
	read: number,
	mentions: number,
	extra: Partial<Item> = {},
): Item => ({
	conversation: { id, kind: "channel", visibility: "open", name: id, lastSeq },
	lastReadSeq: read,
	unread: lastSeq - read,
	mentions,
	...extra,
});

function listed(...items: Item[]): WorkspaceState {
	return withAnswer(
		emptyWorkspace({ id: "studio", principal: "mina" }),
		{ answer: "conversations", items },
		{ read: "conversations", replace: true },
	);
}

const message = (
	seq: number,
	extra: Partial<TeamMessage> = {},
): TeamMessage => ({
	id: `m${seq}`,
	conversation: "dm-ray",
	seq,
	author: "ray",
	body: `message ${seq}`,
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: seq,
	replies: 0,
	shownAs: "signed",
	...extra,
});

describe("catchUpPlan", () => {
	it("reads past the higher of the mark and the read position, where something waits for the person", () => {
		const state = listed(
			dm("dm-ray", 9, 3),
			dm("dm-zoe", 9, 6),
			dm("dm-new", 4, 1),
			dm("dm-done", 5, 0),
			channel("design", 12, 2, 1),
			channel("random", 12, 2, 0),
		);
		const marks = new Map([
			["dm-ray", 5],
			["dm-zoe", 2],
			["dm-done", 5],
			["design", 8],
			["random", 8],
		]);
		expect(catchUpPlan(state, marks, 0)).toEqual({
			reads: [
				{ conversation: "dm-ray", after: 5 },
				{ conversation: "dm-zoe", after: 6 },
				// Joined or made while the app was closed: from where it was read.
				{ conversation: "dm-new", after: 1 },
				{ conversation: "design", after: 8 },
			],
			rest: { messages: 0, conversations: 0 },
		});
	});

	it("passes over what the person chose not to be alerted for", () => {
		const state = listed(
			dm("dm-ray", 9, 3, { notifications: { level: "none" } }),
			channel("design", 9, 3, 2, { notifications: { level: "none" } }),
			channel("muted", 9, 3, 2, {
				notifications: { level: "all", mutedUntilMs: 100 },
			}),
		);
		expect(catchUpPlan(state, new Map(), 50).reads).toEqual([]);
		expect(catchUpPlan(state, new Map(), 100).reads).toEqual([
			{ conversation: "muted", after: 3 },
		]);
	});

	it("reads so many conversations and counts the rest from the list", () => {
		const items = Array.from({ length: MAX_CAUGHT_UP + 2 }, (_, index) =>
			dm(`dm-${index}`, 10, 4),
		);
		const plan = catchUpPlan(listed(...items), new Map(), 0);
		expect(plan.reads).toHaveLength(MAX_CAUGHT_UP);
		expect(plan.reads[0]).toEqual({ conversation: "dm-0", after: 4 });
		// Six each, past the read position.
		expect(plan.rest).toEqual({ messages: 12, conversations: 2 });
		expect(CAUGHT_UP_PAGE).toBeGreaterThan(0);
	});
});

describe("caughtUpAlerts", () => {
	it("alerts what came past the mark, by the live rule", () => {
		const state = listed(dm("dm-ray", 9, 3), channel("design", 9, 0, 1));
		expect(
			caughtUpAlerts(
				[
					message(4),
					message(5),
					message(6, { author: "mina" }),
					message(7, { deletedAtMs: 1, body: "" }),
					message(8, { shownAs: "removed" }),
					message(9),
				],
				4,
				state,
				0,
			).map((alert) => alert.seq),
		).toEqual([5, 9]);
		expect(
			caughtUpAlerts(
				[
					message(3, { conversation: "design", mentions: ["mina"] }),
					message(4, { conversation: "design" }),
				],
				0,
				state,
				0,
			),
		).toMatchObject([{ seq: 3, reason: "mention", channel: "design" }]);
	});
});

describe("newestMarks", () => {
	it("marks each conversation at its newest message", () => {
		expect(
			newestMarks(listed(dm("dm-ray", 9, 3), channel("design", 4, 0, 0))),
		).toEqual(
			new Map([
				["dm-ray", 9],
				["design", 4],
			]),
		);
	});
});

const page = (...messages: TeamMessage[]): TeamAnswer => ({
	answer: "messages",
	messages,
	more: false,
});

/** A page of `all`, oldest first, as a host serves `range`: the newest, or
 * so many just before or after a number. */
function served(
	all: readonly TeamMessage[],
	range: TeamRange,
	limit: number,
): TeamAnswer {
	const sorted = [...all].sort((a, b) => a.seq - b.seq);
	const inRange =
		range === "latest"
			? sorted
			: "before" in range
				? sorted.filter((each) => each.seq < range.before)
				: sorted.filter((each) => each.seq > range.after);
	const messages =
		range !== "latest" && "after" in range
			? inRange.slice(0, limit)
			: inRange.slice(-limit);
	return {
		answer: "messages",
		messages,
		more: inRange.length > messages.length,
	};
}

const from = (first: number, last: number, extra: Partial<TeamMessage> = {}) =>
	Array.from({ length: last - first + 1 }, (_, index) =>
		message(first + index, extra),
	);

function harness(
	workspaces: WorkspaceState[],
	overrides: Partial<CatchUpPorts> = {},
) {
	let state: TeamClientState = {
		workspaces: new Map(workspaces.map((each) => [each.workspace.id, each])),
		read: true,
	};
	const listeners = new Set<() => void>();
	const pages = new Map<string, TeamAnswer>();
	const ports = {
		state: () => state,
		subscribe: (listener: () => void) => {
			listeners.add(listener);
			return () => void listeners.delete(listener);
		},
		// A conversation's messages as each read serves them, a page of a
		// range at a time: the timeline only its top level.
		query: vi.fn(
			async (
				_organization: string,
				query: TeamQuery,
			): Promise<TeamAnswer | TeamRefused> => {
				const answer =
					"conversation" in query ? pages.get(query.conversation) : undefined;
				if (answer?.answer !== "messages" || !("range" in query))
					return answer ?? UNREACHABLE;
				const topLevel = query.read === "timeline";
				return served(
					answer.messages.filter(
						(each) => !topLevel || each.threadRoot === undefined,
					),
					query.range,
					query.limit,
				);
			},
		),
		sends: vi.fn(async () => true),
		wanted: vi.fn(() => true),
		stored: vi.fn((): KeptAlertMarks | undefined => undefined),
		prune: vi.fn(),
		notifier: { marks: vi.fn(() => new Map()), catchUp: vi.fn() },
		...overrides,
	};
	const stop = startChatAlertCatchUp(ports);
	const set = (...next: WorkspaceState[]) => {
		state = {
			workspaces: new Map(next.map((each) => [each.workspace.id, each])),
			read: true,
		};
		for (const listener of listeners) listener();
	};
	return { ports, pages, set, stop };
}

const settled = () => vi.advanceTimersByTimeAsync(0);
const kept = (...marks: [string, number][]): KeptAlertMarks => ({
	marks: new Map(marks),
	alerted: [],
});
const none = { messages: 0, conversations: 0 };

describe("startChatAlertCatchUp", () => {
	beforeEach(() => {
		setLang("en");
		vi.useFakeTimers();
	});
	afterEach(() => vi.useRealTimers());

	it("on a first run, marks each conversation at its newest message and reads nothing", async () => {
		const { ports } = harness([listed(dm("dm-ray", 9, 3))]);
		await settled();
		expect(ports.query).not.toHaveBeenCalled();
		expect(ports.notifier.catchUp).toHaveBeenCalledWith(
			"studio",
			[],
			none,
			new Map([["dm-ray", 9]]),
			new Map(),
		);
		expect(ports.prune).toHaveBeenCalledWith(new Set(["studio"]));
	});

	it("reads what came past the marks and alerts it by the live rule", async () => {
		const { ports, pages } = harness(
			[listed(dm("dm-ray", 9, 3), dm("dm-zoe", 6, 2))],
			{ stored: vi.fn(() => kept(["dm-ray", 5])) },
		);
		pages.set("dm-ray", page(...from(4, 9)));
		await settled();
		// Its messages, replies among them.
		expect(ports.query).toHaveBeenCalledWith("studio", {
			read: "messages",
			conversation: "dm-ray",
			range: "latest",
			limit: CAUGHT_UP_PAGE,
		});
		const [, alerts, rest, through] = vi.mocked(ports.notifier.catchUp).mock
			.calls[0];
		expect(alerts.map((alert: { seq: number }) => alert.seq)).toEqual([
			6, 7, 8, 9,
		]);
		expect(rest).toEqual(none);
		// Not read, so read again next time: from where it was.
		expect(through).toEqual(
			new Map([
				["dm-ray", 9],
				["dm-zoe", 2],
			]),
		);
	});

	it("alerts a mention in a thread reply as one in its thread", async () => {
		const { ports, pages } = harness([listed(channel("design", 9, 3, 1))], {
			stored: vi.fn(() => kept(["design", 5])),
		});
		const design = { conversation: "design" };
		pages.set(
			"design",
			page(
				message(6, design),
				message(7, { ...design, threadRoot: 2, mentions: ["mina"] }),
				message(8, { ...design, threadRoot: 6 }),
			),
		);
		await settled();
		expect(ports.query).toHaveBeenCalledTimes(1);
		const [, alerts] = vi.mocked(ports.notifier.catchUp).mock.calls[0];
		expect(alerts).toMatchObject([
			{ seq: 7, thread: 2, reason: "mention", channel: "design" },
		]);
	});

	it("reads back toward the mark, so a busy thread's replies leave no mention before them unread", async () => {
		const { ports, pages } = harness([listed(channel("design", 101, 40, 1))], {
			stored: vi.fn(() => kept(["design", 40])),
		});
		const design = { conversation: "design" };
		pages.set(
			"design",
			page(
				message(41, { ...design, mentions: ["mina"] }),
				...from(42, 101, { ...design, threadRoot: 1 }),
			),
		);
		await settled();
		expect(
			vi.mocked(ports.query).mock.calls.map(([, query]) =>
				"range" in query ? query.range : undefined,
			),
		).toEqual(["latest", { before: 52 }]);
		const [, alerts, , through] = vi.mocked(ports.notifier.catchUp).mock
			.calls[0];
		expect(alerts).toMatchObject([{ seq: 41, reason: "mention" }]);
		expect(alerts[0]).not.toHaveProperty("thread");
		expect(through).toEqual(new Map([["design", 101]]));
	});

	it("reads no more than so many pages of one conversation", async () => {
		const last = (CAUGHT_UP_PAGES + 2) * CAUGHT_UP_PAGE;
		const { ports, pages } = harness([listed(dm("dm-ray", last, 3))], {
			stored: vi.fn(() => kept(["dm-ray", 3])),
		});
		pages.set("dm-ray", page(...from(1, last)));
		await settled();
		expect(ports.query).toHaveBeenCalledTimes(CAUGHT_UP_PAGES);
		const [, alerts] = vi.mocked(ports.notifier.catchUp).mock.calls[0];
		expect(alerts).toHaveLength(CAUGHT_UP_PAGES * CAUGHT_UP_PAGE);
		expect(alerts[0]).toMatchObject({
			seq: last - CAUGHT_UP_PAGES * CAUGHT_UP_PAGE + 1,
		});
	});

	it.each([
		"feature_missing",
		"unsupported",
	])("reads only the top level of a host that refuses the read with replies as %s, for the rest of the catch-up", async (reason) => {
		const asked: TeamQuery[] = [];
		const query = vi.fn(
			async (
				_organization: string,
				query: TeamQuery,
			): Promise<TeamAnswer | TeamRefused> => {
				asked.push(query);
				if (query.read === "messages") return { refused: { reason } };
				return "conversation" in query && query.conversation === "dm-ray"
					? page(...from(4, 9))
					: page(...from(4, 9, { conversation: "dm-zoe" }));
			},
		);
		const { ports } = harness(
			[listed(dm("dm-ray", 9, 3), dm("dm-zoe", 9, 3))],
			{ stored: vi.fn(() => kept(["dm-ray", 5], ["dm-zoe", 7])), query },
		);
		await settled();
		expect(
			asked.map((each) => [
				each.read,
				"conversation" in each && each.conversation,
			]),
		).toEqual([
			["messages", "dm-ray"],
			["timeline", "dm-ray"],
			["timeline", "dm-zoe"],
		]);
		const [, alerts, , through, unread] = vi.mocked(ports.notifier.catchUp)
			.mock.calls[0];
		expect(
			alerts.map(({ conversation, seq }: { conversation: string; seq: number }) => [
				conversation,
				seq,
			]),
		).toEqual([
			["dm-ray", 6],
			["dm-ray", 7],
			["dm-ray", 8],
			["dm-ray", 9],
			["dm-zoe", 8],
			["dm-zoe", 9],
		]);
		expect(through).toEqual(
			new Map([
				["dm-ray", 9],
				["dm-zoe", 9],
			]),
		);
		expect(unread).toEqual(new Map());
	});

	it("takes a host it cannot reach for one to read again, not an older one", async () => {
		const { ports } = harness([listed(dm("dm-ray", 9, 3))], {
			stored: vi.fn(() => kept(["dm-ray", 5])),
		});
		await settled();
		expect(ports.query).toHaveBeenCalledTimes(1);
		expect(vi.mocked(ports.query).mock.calls[0][1]).toMatchObject({
			read: "messages",
		});
		const [, alerts, , through, unread] = vi.mocked(ports.notifier.catchUp)
			.mock.calls[0];
		expect(alerts).toEqual([]);
		// Held where it read from, until a catch-up reads it.
		expect(through).toEqual(new Map([["dm-ray", 5]]));
		expect(unread).toEqual(new Map([["dm-ray", 5]]));
	});

	it("once team chat is on again, only marks at first, and reads after the next gap", async () => {
		const reading = { ...listed(dm("dm-ray", 9, 3)), stale: true };
		const { ports, pages, set } = harness([listed(dm("dm-ray", 9, 3))], {
			stored: vi.fn(() => kept(["dm-ray", 5])),
			marksFirst: (organization) => organization === "studio",
		});
		pages.set("dm-ray", page(...from(4, 9)));
		await settled();
		expect(ports.query).not.toHaveBeenCalled();
		expect(ports.notifier.catchUp).toHaveBeenLastCalledWith(
			"studio",
			[],
			none,
			new Map([["dm-ray", 9]]),
			new Map(),
		);
		set(reading);
		set({ ...reading, stale: false });
		await settled();
		expect(ports.query).toHaveBeenCalledTimes(1);
	});

	it("catches up once the workspace is read whole, and again after a gap is read again", async () => {
		const reading = { ...listed(dm("dm-ray", 9, 3)), stale: true };
		const { ports, set } = harness([reading]);
		await settled();
		expect(ports.notifier.catchUp).not.toHaveBeenCalled();
		const read = { ...reading, stale: false };
		set(read);
		await settled();
		set(read);
		await settled();
		expect(ports.notifier.catchUp).toHaveBeenCalledTimes(1);
		set(reading);
		set(read);
		await settled();
		expect(ports.notifier.catchUp).toHaveBeenCalledTimes(2);
	});

	it("catches up only in the window that sends alerts, and reads nothing while they are off", async () => {
		const elsewhere = harness([listed(dm("dm-ray", 9, 3))], {
			sends: vi.fn(async () => false),
		});
		await settled();
		expect(elsewhere.ports.notifier.catchUp).not.toHaveBeenCalled();
		const off = harness([listed(dm("dm-ray", 9, 3))], {
			wanted: vi.fn(() => false),
			stored: vi.fn(() => kept(["dm-ray", 5])),
		});
		await settled();
		expect(off.ports.query).not.toHaveBeenCalled();
		expect(off.ports.notifier.catchUp).toHaveBeenCalledWith(
			"studio",
			[],
			none,
			new Map([["dm-ray", 9]]),
			new Map(),
		);
	});

	it("alerts what came while the app was closed once, and a start with its marks lost or cleared alerts nothing", async () => {
		const items = new Map<string, string>();
		const storage = {
			get length() {
				return items.size;
			},
			key: (index: number) => [...items.keys()][index] ?? null,
			getItem: (key: string) => items.get(key) ?? null,
			setItem: (key: string, value: string) => void items.set(key, value),
			removeItem: (key: string) => void items.delete(key),
		};
		const place = { storage, channel: "stable" };
		/** One start of the app: a notifier and a catch-up over `state`. */
		const start = async (state: WorkspaceState) => {
			const sent: ChatAlertNotice[] = [];
			const notifier = createChatAlertNotifier({
				wanted: () => true,
				inView: () => false,
				sends: async () => true,
				notify: async (notice) => void sent.push(notice),
				sender: () => "Ray Kim",
				readPeople: () => {},
				workspace: () => state,
				keep: (organization, judged) =>
					writeAlertMarks(organization, judged, state.listed.keys(), place),
			});
			const { pages, stop } = harness([state], {
				stored: (organization) => readAlertMarks(organization, place),
				notifier,
			});
			pages.set(
				"dm-ray",
				page(...from(1, state.listed.get("dm-ray")?.conversation.lastSeq ?? 0)),
			);
			await settled();
			await vi.advanceTimersByTimeAsync(GATHER_MS);
			stop();
			notifier.stop();
			return sent;
		};
		// Judged through 5 when the app last ran; 6 to 9 came while closed.
		writeAlertMarks(
			"studio",
			{ marks: new Map([["dm-ray", 5]]) },
			["dm-ray"],
			place,
		);
		expect(await start(listed(dm("dm-ray", 9, 3)))).toMatchObject([
			{ title: "Ray Kim", body: "message 9\n3 more" },
		]);
		expect(readAlertMarks("studio", place)?.marks).toEqual(
			new Map([["dm-ray", 9]]),
		);
		expect(await start(listed(dm("dm-ray", 9, 3)))).toEqual([]);
		// Cleared: a first run, which marks at the newest and alerts nothing.
		items.clear();
		expect(await start(listed(dm("dm-ray", 12, 3)))).toEqual([]);
		expect(readAlertMarks("studio", place)?.marks).toEqual(
			new Map([["dm-ray", 12]]),
		);
	});
});
