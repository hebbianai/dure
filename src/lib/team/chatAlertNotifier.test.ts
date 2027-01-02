import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import type {
	ChatAlertCandidate,
	ChatAlertNotice,
	ChatMessagePlace,
} from "@/lib/team/chatAlerts";
import {
	type ChatAlertPorts,
	createChatAlertNotifier,
	GATHER_MS,
	MAX_GATHER_MS,
	NAME_WAIT_MS,
} from "@/lib/team/chatAlertNotifier";
import type { TeamEvent } from "@/lib/team/client/contract";
import type { AppliedWatch } from "@/lib/team/client/teamClientStore";
import {
	applyWatched,
	emptyWorkspace,
	withAnswer,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { TeamListedConversation, TeamMessage } from "@/lib/team/teamModel";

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

function workspace(): WorkspaceState {
	return withAnswer(
		emptyWorkspace({ id: "studio", principal: "mina" }),
		{
			answer: "conversations",
			items: [
				{
					conversation: {
						id: "dm-ray",
						kind: "dm",
						visibility: "private",
						parties: ["mina", "ray"],
						lastSeq: 0,
					},
					lastReadSeq: 0,
					unread: 0,
					mentions: 0,
				},
			],
		},
		{ read: "conversations", replace: true },
	);
}

/** Mina's workspace before its conversations are listed, as the app
 * starts. */
const unlisted = () => emptyWorkspace({ id: "studio", principal: "mina" });

/** The same workspace once its list is in: a direct conversation with Ray
 * and a channel, as they are after `lastSeq`, with what Mina chose there. */
function listing(
	lastSeq: number,
	{
		read = 0,
		design,
	}: { read?: number; design?: { level: "all" | "mentions" | "none" } } = {},
): WorkspaceState {
	const item = (conversation: TeamListedConversation["conversation"]) => ({
		conversation,
		lastReadSeq: read,
		unread: lastSeq - read,
		mentions: 0,
	});
	return withAnswer(
		unlisted(),
		{
			answer: "conversations",
			items: [
				item({
					id: "dm-ray",
					kind: "dm",
					visibility: "private",
					parties: ["mina", "ray"],
					lastSeq,
				}),
				{
					...item({
						id: "design",
						kind: "channel",
						visibility: "open",
						name: "design",
						lastSeq,
					}),
					...(design ? { notifications: design } : {}),
				},
			],
		},
		{ read: "conversations", replace: true },
	);
}

/** An alert in Mina's direct conversation with Ray. */
const candidate = (seq: number): ChatAlertCandidate => ({
	organization: "studio",
	conversation: "dm-ray",
	seq,
	reason: "direct",
	author: "ray",
	preview: `message ${seq}`,
});

const none = { messages: 0, conversations: 0 };

const posted = (...messages: TeamMessage[]): TeamEvent[] =>
	messages.map((each) => ({ event: "posted", message: each }));

/** A batch applied over `before`. */
function applied(before: WorkspaceState, events: TeamEvent[]): AppliedWatch {
	const watched = { gap: false, events };
	return {
		organization: "studio",
		before,
		watched,
		after: applyWatched(before, watched),
	};
}

function harness(overrides: Partial<ChatAlertPorts> = {}) {
	const sent: ChatAlertNotice[] = [];
	const names = new Map([["ray", "Ray Kim"]]);
	/** What the store holds of each workspace. */
	const states = new Map<string, WorkspaceState>();
	const looking: ChatMessagePlace[] = [];
	const ports = {
		wanted: vi.fn(() => true),
		inView: vi.fn((place: ChatMessagePlace) =>
			looking.some(
				(each) =>
					each.conversation === place.conversation &&
					each.thread === place.thread,
			),
		),
		sends: vi.fn(async () => true),
		notify: vi.fn(async (notice: ChatAlertNotice) => {
			sent.push(notice);
		}),
		sender: vi.fn((_organization: string, author: string) => names.get(author)),
		readPeople: vi.fn(),
		workspace: (organization: string) => states.get(organization),
		keep: vi.fn(),
		withdraw: vi.fn(),
		now: () => Date.now(),
		...overrides,
	};
	const notifier = createChatAlertNotifier(ports);
	return { notifier, ports, sent, names, looking, states };
}

beforeEach(() => {
	setLang("en");
	vi.useFakeTimers();
});
afterEach(() => vi.useRealTimers());

describe("createChatAlertNotifier", () => {
	it("sends each alert once its burst is gathered", async () => {
		const { notifier, sent } = harness();
		notifier.observe(applied(workspace(), posted(message(1))));
		expect(sent).toEqual([]);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([
			{
				title: "Ray Kim",
				body: "message 1",
				eventId: 'team:["studio","dm-ray",1]',
				opens: { organization: "studio", conversation: "dm-ray", seq: 1 },
			},
		]);
	});

	it("gathers batches that come together, and sends a summary for more than three", async () => {
		const { notifier, sent } = harness();
		let held = workspace();
		for (const seq of [1, 2, 3, 4]) {
			const batch = applied(held, posted(message(seq)));
			notifier.observe(batch);
			held = batch.after;
		}
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map(({ title, body }) => ({ title, body }))).toEqual([
			{ title: "Ray Kim", body: "message 4\n3 more" },
		]);
	});

	it("gathers a burst that arrives over a moment into one summary", async () => {
		const { notifier, sent } = harness();
		let held = workspace();
		for (const seq of [1, 2, 3, 4]) {
			const batch = applied(held, posted(message(seq)));
			notifier.observe(batch);
			held = batch.after;
			// As what came while the app was away reached the real app: in
			// pieces 1.3 s apart.
			await vi.advanceTimersByTimeAsync(1_300);
		}
		expect(sent).toEqual([]);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 4\n3 more"]);
	});

	it("still alerts a steady stream once the longest gathering is over", async () => {
		const { notifier, sent } = harness();
		let held = workspace();
		const every = GATHER_MS / 2;
		for (let seq = 1; seq * every <= MAX_GATHER_MS + every; seq += 1) {
			const batch = applied(held, posted(message(seq)));
			notifier.observe(batch);
			held = batch.after;
			await vi.advanceTimersByTimeAsync(every);
		}
		// The stream never paused, yet what came first went out.
		expect(sent.length).toBeGreaterThan(0);
	});

	it("sends nothing for a message the person is looking at, then or by the time it is due", async () => {
		const { notifier, sent, looking } = harness();
		looking.push({ organization: "studio", conversation: "dm-ray" });
		notifier.observe(applied(workspace(), posted(message(1))));
		looking.pop();
		const second = applied(workspace(), posted(message(2)));
		notifier.observe(second);
		looking.push({ organization: "studio", conversation: "dm-ray" });
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([]);
	});

	it("sends nothing from a window that does not send the app's alerts, or when they are not wanted", async () => {
		const elsewhere = harness({ sends: vi.fn(async () => false) });
		elsewhere.notifier.observe(applied(workspace(), posted(message(1))));
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(elsewhere.sent).toEqual([]);

		const off = harness({ wanted: vi.fn(() => false) });
		off.notifier.observe(applied(workspace(), posted(message(1))));
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(off.sent).toEqual([]);
		expect(off.ports.sends).not.toHaveBeenCalled();
	});

	it("waits for an author's name, asks for the people once, and sends when it is known", async () => {
		const { notifier, sent, names, ports } = harness();
		names.clear();
		notifier.observe(applied(workspace(), posted(message(1))));
		notifier.observe(applied(workspace(), posted(message(2))));
		expect(ports.readPeople).toHaveBeenCalledTimes(1);
		expect(ports.readPeople).toHaveBeenCalledWith("studio");
		await vi.advanceTimersByTimeAsync(GATHER_MS * 4);
		expect(sent).toEqual([]);
		names.set("ray", "Ray Kim");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.title)).toEqual(["Ray Kim", "Ray Kim"]);
	});

	it("asks for the people again for an author who came while another still waits", async () => {
		const { notifier, sent, names, ports } = harness();
		names.clear();
		notifier.observe(
			applied(workspace(), posted(message(1, { author: "gone" }))),
		);
		expect(ports.readPeople).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(3_000);
		notifier.observe(applied(workspace(), posted(message(2))));
		expect(ports.readPeople).toHaveBeenCalledTimes(2);
		names.set("ray", "Ray Kim");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 2"]);
	});

	it("shows the newest message of a summary also when an older one's author is named last", async () => {
		const { notifier, sent, names } = harness();
		notifier.observe(
			applied(
				workspace(),
				posted(
					message(1, { author: "zoe" }),
					message(2),
					message(3),
					message(4),
				),
			),
		);
		names.set("zoe", "Zoe");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent).toEqual([
			{
				title: "Ray Kim",
				body: "message 4\n3 more",
				eventId: 'team-summary:["studio","dm-ray",4]',
				opens: { organization: "studio", conversation: "dm-ray", seq: 4 },
			},
		]);
	});

	it("sends nothing for a message deleted or taken down while its alert waits", async () => {
		const { notifier, sent, names } = harness();
		const start = workspace();
		const first = applied(start, posted(message(1), message(2)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS / 2);
		// While the burst gathers.
		const second = applied(first.after, [
			{ event: "deleted", message: message(1, { deletedAtMs: 9, body: "" }) },
		]);
		notifier.observe(second);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 2"]);
		// While its author is not named yet.
		names.clear();
		const third = applied(second.after, posted(message(3)));
		notifier.observe(third);
		notifier.observe(
			applied(third.after, [
				{
					event: "edited",
					message: message(3, { shownAs: "removed", body: "" }),
				},
			]),
		);
		names.set("ray", "Ray Kim");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 2"]);
	});

	it("sends what a message says after an edit made while its alert waits", async () => {
		const { notifier, sent } = harness();
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		notifier.observe(
			applied(first.after, [
				{
					event: "edited",
					message: message(1, { body: "fixed", editedAtMs: 9 }),
				},
			]),
		);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toMatchObject([
			{
				title: "Ray Kim",
				body: "fixed",
				eventId: 'team:["studio","dm-ray",1]',
			},
		]);
	});

	it("judges a message that came before its conversation was listed once the list is in", async () => {
		const { notifier, sent, states } = harness();
		const start = unlisted();
		notifier.observe(applied(start, posted(message(1))));
		notifier.observe(
			applied(
				start,
				posted(
					message(2, { conversation: "design", mentions: ["mina"] }),
					message(3, { conversation: "design" }),
				),
			),
		);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([]);
		states.set("studio", listing(3));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		// A direct message and a mention alert; a channel message that names
		// no one does not.
		expect(sent).toMatchObject([
			{
				title: "Ray Kim",
				body: "message 1",
				eventId: 'team:["studio","dm-ray",1]',
			},
			{
				title: "Ray Kim in #design",
				body: "message 2",
				eventId: 'team:["studio","design",2]',
			},
		]);
	});

	it("sends nothing for a message before the list that the list says is muted, read or gone", async () => {
		const { notifier, sent, states } = harness();
		const start = unlisted();
		const brought = applied(
			start,
			posted(
				message(1, { conversation: "design", mentions: ["mina"] }),
				message(2),
				message(3),
			),
		);
		notifier.observe(brought);
		notifier.observe(
			applied(brought.after, [
				{ event: "deleted", message: message(3, { deletedAtMs: 9, body: "" }) },
			]),
		);
		states.set("studio", listing(3, { read: 2, design: { level: "none" } }));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent).toEqual([]);
	});

	it("lets a message go whose conversation is not listed in time", async () => {
		const { notifier, sent, states } = harness();
		notifier.observe(applied(unlisted(), posted(message(1))));
		// Let go when its time is up, with nothing else to wake it.
		expect(vi.getTimerCount()).toBe(1);
		await vi.advanceTimersByTimeAsync(NAME_WAIT_MS);
		expect(vi.getTimerCount()).toBe(0);
		states.set("studio", listing(1));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent).toEqual([]);
	});

	it("sends what a message before the list says after an edit, and nothing once it is purged", async () => {
		const { notifier, sent, states } = harness();
		const brought = applied(
			unlisted(),
			posted(
				message(1),
				message(2, { conversation: "design", mentions: ["mina"] }),
			),
		);
		notifier.observe(brought);
		notifier.observe(
			applied(brought.after, [
				{
					event: "edited",
					message: message(1, { body: "fixed", editedAtMs: 9 }),
				},
				{ event: "purged", conversation: "design", through: 2 },
			]),
		);
		states.set("studio", listing(2));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["fixed"]);
	});

	it("takes a message in once when the watch tells it again", async () => {
		const { notifier, sent, states } = harness();
		const start = unlisted();
		const first = applied(start, posted(message(1), message(2), message(3)));
		notifier.observe(first);
		// Told again before the list is in.
		notifier.observe(applied(first.after, posted(message(3))));
		// Told again with its conversation, which lists it: the store
		// holds the batch, and so rechecks, before it is observed.
		const again = applied(first.after, [
			{
				event: "conversation",
				conversation: {
					id: "dm-ray",
					kind: "dm",
					visibility: "private",
					parties: ["mina", "ray"],
					lastSeq: 0,
				},
			},
			...posted(message(2)),
		]);
		states.set("studio", again.after);
		notifier.recheck();
		notifier.observe(again);
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent.map((notice) => notice.eventId)).toEqual([
			'team:["studio","dm-ray",1]',
			'team:["studio","dm-ray",2]',
			'team:["studio","dm-ray",3]',
		]);
	});

	it("lets go what waits when alerts are turned off, so nothing it missed meanwhile goes out", async () => {
		let wanted = true;
		const { notifier, sent, states } = harness({ wanted: () => wanted });
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		notifier.observe(applied(unlisted(), posted(message(2))));
		wanted = false;
		notifier.observe(
			applied(first.after, [
				{ event: "deleted", message: message(1, { deletedAtMs: 9, body: "" }) },
			]),
		);
		wanted = true;
		states.set("studio", listing(2));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent).toEqual([]);
	});

	it("sends nothing for a message deleted while the window is asked whether it sends", async () => {
		let answer: (sends: boolean) => void = () => {};
		const { notifier, sent } = harness({
			sends: vi.fn(() => new Promise<boolean>((done) => (answer = done))),
		});
		const first = applied(workspace(), posted(message(1), message(2)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		notifier.observe(
			applied(first.after, [
				{ event: "deleted", message: message(1, { deletedAtMs: 9, body: "" }) },
			]),
		);
		answer(true);
		await vi.advanceTimersByTimeAsync(0);
		expect(sent.map((notice) => notice.body)).toEqual(["message 2"]);
	});

	it("lets go what waits of a workspace after a watch gap", async () => {
		const { notifier, sent, names, states } = harness();
		names.clear();
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		notifier.observe(applied(unlisted(), posted(message(2))));
		const lab = withAnswer(
			emptyWorkspace({ id: "lab", principal: "mina" }),
			{
				answer: "conversations",
				items: [
					{
						conversation: {
							id: "dm-ray",
							kind: "dm",
							visibility: "private",
							parties: ["mina", "ray"],
							lastSeq: 0,
						},
						lastReadSeq: 0,
						unread: 0,
						mentions: 0,
					},
				],
			},
			{ read: "conversations", replace: true },
		);
		notifier.observe({
			...applied(lab, posted(message(7))),
			organization: "lab",
		});
		const gap = { gap: true, events: [] };
		notifier.observe({
			organization: "studio",
			before: first.after,
			watched: gap,
			after: applyWatched(first.after, gap),
		});
		names.set("ray", "Ray Kim");
		states.set("studio", listing(2));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		// Another workspace's alert still goes.
		expect(sent.map((notice) => notice.eventId)).toEqual([
			'team:["lab","dm-ray",7]',
		]);
	});

	it("takes a message in once also past the most it remembers, while it still waits", async () => {
		const { notifier, sent, states } = harness();
		const chatter = Array.from({ length: 1_001 }, (_, index) =>
			message(index + 2, { conversation: "design" }),
		);
		const first = applied(unlisted(), posted(message(1), ...chatter));
		notifier.observe(first);
		notifier.observe(applied(first.after, posted(message(1))));
		states.set("studio", listing(1_002));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent.map((notice) => notice.eventId)).toEqual([
			'team:["studio","dm-ray",1]',
		]);
	});

	it("asks for the people again for an author whose alert was let go", async () => {
		let wanted = true;
		const { notifier, ports, names } = harness({ wanted: () => wanted });
		names.clear();
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		expect(ports.readPeople).toHaveBeenCalledTimes(1);
		wanted = false;
		notifier.observe(applied(first.after, posted(message(2))));
		wanted = true;
		notifier.observe(applied(first.after, posted(message(3))));
		expect(ports.readPeople).toHaveBeenCalledTimes(2);
	});

	it("sends nothing when it cannot tell whether this window sends, and goes on after", async () => {
		const sends = vi
			.fn<() => Promise<boolean>>()
			.mockRejectedValueOnce(new Error("no window"))
			.mockResolvedValue(true);
		const { notifier, sent } = harness({ sends });
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([]);
		notifier.observe(applied(first.after, posted(message(2))));
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 2"]);
	});

	it("lets an alert go when its author is not named in time: an id is never shown", async () => {
		const { notifier, sent, names } = harness();
		names.clear();
		notifier.observe(applied(workspace(), posted(message(1))));
		await vi.advanceTimersByTimeAsync(NAME_WAIT_MS);
		names.set("ray", "Ray Kim");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([]);
	});

	it("sends nothing once stopped", async () => {
		const { notifier, sent, states } = harness();
		notifier.observe(applied(workspace(), posted(message(1))));
		notifier.observe(applied(unlisted(), posted(message(3))));
		notifier.stop();
		expect(vi.getTimerCount()).toBe(0);
		states.set("studio", listing(3));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		notifier.observe(applied(workspace(), posted(message(2))));
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([]);
	});

	it("sends a catch-up as one notification at most, counting what it did not read", async () => {
		const { notifier, sent } = harness();
		const one = candidate(4);
		notifier.catchUp("studio", [one], none, new Map());
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 4"]);
		notifier.catchUp("studio", [candidate(5), candidate(6)], none, new Map());
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.slice(1).map((notice) => notice.body)).toEqual([
			"message 6\n1 more",
		]);
		notifier.catchUp(
			"studio",
			[candidate(7)],
			{ messages: 4, conversations: 2 },
			new Map(),
		);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.slice(2)).toMatchObject([
			{ title: "New messages", body: "5 new messages in 3 conversations" },
		]);
	});

	it("never sends a message twice, live and in a catch-up", async () => {
		const { notifier, sent } = harness();
		notifier.observe(applied(workspace(), posted(message(1))));
		notifier.catchUp("studio", [candidate(1), candidate(2)], none, new Map());
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent.map((notice) => notice.eventId)).toEqual([
			'team:["studio","dm-ray",1]',
			'team:["studio","dm-ray",2]',
		]);
	});

	it("sends no catch-up while alerts are off, and still moves the marks", async () => {
		const { notifier, sent, ports } = harness({ wanted: () => false });
		notifier.catchUp("studio", [candidate(4)], none, new Map([["dm-ray", 4]]));
		await vi.advanceTimersByTimeAsync(MAX_GATHER_MS);
		expect(sent).toEqual([]);
		expect(ports.keep).toHaveBeenLastCalledWith("studio", {
			marks: new Map([["dm-ray", 4]]),
			alerted: [],
		});
	});

	it("moves and keeps the marks only once a workspace is caught up, each below what still waits", async () => {
		const { notifier, ports, names } = harness();
		const first = applied(workspace(), posted(message(1), message(2)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		// Sent before the workspace was caught up: kept as alerted only.
		expect(ports.keep).toHaveBeenLastCalledWith("studio", {
			alerted: [
				{ conversation: "dm-ray", seq: 1 },
				{ conversation: "dm-ray", seq: 2 },
			],
		});
		notifier.catchUp("studio", [], none, new Map([["dm-ray", 2]]));
		expect(ports.keep).toHaveBeenLastCalledWith("studio", {
			marks: new Map([["dm-ray", 2]]),
			alerted: [],
		});
		names.clear();
		notifier.observe(applied(first.after, posted(message(3))));
		expect(ports.keep).toHaveBeenLastCalledWith("studio", {
			marks: new Map([["dm-ray", 2]]),
			alerted: [],
		});
		names.set("ray", "Ray Kim");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(ports.keep).toHaveBeenLastCalledWith("studio", {
			marks: new Map([["dm-ray", 3]]),
			alerted: [{ conversation: "dm-ray", seq: 3 }],
		});
	});

	it("keeps nothing in a window not known to send alerts", async () => {
		const { notifier, ports } = harness({ sends: vi.fn(async () => false) });
		notifier.observe(applied(workspace(), posted(message(1))));
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(ports.keep).not.toHaveBeenCalled();
	});

	it("leaves to the catch-up what a gap let go, and what comes until it is caught up again", async () => {
		const { notifier, names } = harness();
		notifier.catchUp("studio", [], none, new Map([["dm-ray", 0]]));
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		names.clear();
		const second = applied(first.after, posted(message(2)));
		notifier.observe(second);
		const gap = { gap: true, events: [] };
		const reading = applyWatched(second.after, gap);
		notifier.observe({
			organization: "studio",
			before: second.after,
			watched: gap,
			after: reading,
		});
		expect(notifier.marks("studio")).toEqual(new Map([["dm-ray", 1]]));
		notifier.observe(applied(reading, posted(message(3))));
		notifier.observe(applied(first.after, posted(message(4))));
		expect(notifier.marks("studio")).toEqual(new Map([["dm-ray", 1]]));
		// Caught up again: through what the catch-up read, below message 3,
		// which still waits for its author's name.
		notifier.catchUp("studio", [], none, new Map([["dm-ray", 4]]));
		expect(notifier.marks("studio")).toEqual(new Map([["dm-ray", 2]]));
		names.set("ray", "Ray Kim");
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(notifier.marks("studio")).toEqual(new Map([["dm-ray", 4]]));
	});

	it("holds a conversation the catch-up could not read where it read from", async () => {
		const { notifier } = harness();
		notifier.catchUp(
			"studio",
			[],
			none,
			new Map([["dm-ray", 3]]),
			new Map([["dm-ray", 3]]),
		);
		const first = applied(listing(3), posted(message(9, { author: "mina" })));
		notifier.observe(first);
		expect(notifier.marks("studio")).toEqual(new Map([["dm-ray", 3]]));
		notifier.catchUp("studio", [], none, new Map([["dm-ray", 9]]));
		expect(notifier.marks("studio")).toEqual(new Map([["dm-ray", 9]]));
	});

	it("counts what each workspace's catch-up counted when they go out together", async () => {
		const { notifier, sent } = harness();
		notifier.catchUp(
			"studio",
			[candidate(4)],
			{ messages: 5, conversations: 2 },
			new Map(),
		);
		notifier.catchUp(
			"lab",
			[{ ...candidate(7), organization: "lab" }],
			{ messages: 3, conversations: 1 },
			new Map(),
		);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		// Two read, and 5 + 3 counted, in 2 + 2 + 1 conversations.
		expect(sent.map((notice) => notice.body)).toEqual([
			"10 new messages in 5 conversations",
		]);
	});

	it("counts with a catch-up only what that catch-up's list counted", async () => {
		const { notifier, sent, looking } = harness();
		notifier.catchUp(
			"studio",
			[candidate(4)],
			{ messages: 5, conversations: 2 },
			new Map(),
		);
		// Looked at before it goes: nothing is sent, and its count goes too.
		looking.push({ organization: "studio", conversation: "dm-ray" });
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		looking.pop();
		notifier.catchUp("studio", [candidate(9)], none, new Map());
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 9"]);
	});

	it("withdraws a delivered alert once its message is deleted, taken down, edited or purged", async () => {
		const { notifier, ports } = harness();
		const first = applied(
			workspace(),
			posted(message(1), message(2), message(3)),
		);
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		const second = applied(first.after, [
			{ event: "deleted", message: message(1, { deletedAtMs: 9, body: "" }) },
			{
				event: "edited",
				message: message(2, { body: "fixed", editedAtMs: 9 }),
			},
		]);
		notifier.observe(second);
		expect(ports.withdraw).toHaveBeenLastCalledWith([
			'team:["studio","dm-ray",1]',
			'team:["studio","dm-ray",2]',
		]);
		const third = applied(second.after, [
			{
				event: "edited",
				message: message(3, { shownAs: "removed", body: "" }),
			},
		]);
		notifier.observe(third);
		expect(ports.withdraw).toHaveBeenLastCalledWith([
			'team:["studio","dm-ray",3]',
		]);
		// Each goes once.
		notifier.observe(
			applied(third.after, [
				{ event: "purged", conversation: "dm-ray", through: 3 },
			]),
		);
		expect(ports.withdraw).toHaveBeenCalledTimes(2);
	});

	it("withdraws a summary of one conversation when its newest message changes, and never a count of several", async () => {
		const { notifier, ports } = harness();
		const first = applied(
			workspace(),
			posted(message(1), message(2), message(3), message(4)),
		);
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		// An older one of the summary: what it shows is still so.
		const second = applied(first.after, [
			{ event: "deleted", message: message(2, { deletedAtMs: 9, body: "" }) },
		]);
		notifier.observe(second);
		expect(ports.withdraw).not.toHaveBeenCalled();
		notifier.observe(
			applied(second.after, [
				{ event: "purged", conversation: "dm-ray", through: 4 },
			]),
		);
		expect(ports.withdraw).toHaveBeenLastCalledWith([
			'team-summary:["studio","dm-ray",4]',
		]);
		// Several conversations: a count, which shows no message.
		const several = applied(
			listing(4),
			posted(
				message(5),
				message(6),
				message(7, { conversation: "design", mentions: ["mina"] }),
				message(8, { conversation: "design", mentions: ["mina"] }),
			),
		);
		notifier.observe(several);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		// Not even the message it is named by and opens.
		notifier.observe(
			applied(several.after, [
				{
					event: "deleted",
					message: message(8, {
						conversation: "design",
						deletedAtMs: 9,
						body: "",
					}),
				},
			]),
		);
		expect(ports.withdraw).toHaveBeenCalledTimes(1);
	});

	it("withdraws only for the workspace whose message changed", async () => {
		const { notifier, ports } = harness();
		const first = applied(workspace(), posted(message(1)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		const lab = withAnswer(
			emptyWorkspace({ id: "lab", principal: "mina" }),
			{ answer: "conversations", items: [] },
			{ read: "conversations", replace: true },
		);
		notifier.observe({
			...applied(lab, [
				{ event: "deleted", message: message(1, { deletedAtMs: 9, body: "" }) },
			]),
			organization: "lab",
		});
		expect(ports.withdraw).not.toHaveBeenCalled();
	});

	it("withdraws delivered alerts whose read mark passes them, keeping newer unread ones", async () => {
		const { notifier, ports, states } = harness();
		states.set("studio", listing(2, { read: 0 }));
		const first = applied(workspace(), posted(message(1), message(2)));
		notifier.observe(first);
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(ports.withdraw).not.toHaveBeenCalled();

		// Reading through message 1 withdraws alert 1 and keeps unread alert 2.
		states.set("studio", listing(2, { read: 1 }));
		notifier.recheck();
		expect(ports.withdraw).toHaveBeenCalledTimes(1);
		expect(ports.withdraw).toHaveBeenLastCalledWith([
			'team:["studio","dm-ray",1]',
		]);

		// Reading through message 2 withdraws alert 2.
		states.set("studio", listing(2, { read: 2 }));
		notifier.recheck();
		expect(ports.withdraw).toHaveBeenCalledTimes(2);
		expect(ports.withdraw).toHaveBeenLastCalledWith([
			'team:["studio","dm-ray",2]',
		]);
	});

	it("drops a waiting alert if it is read before its burst sends and clears stale catch-up rests", async () => {
		const { notifier, sent, states } = harness();
		states.set("studio", listing(5, { read: 0 }));
		notifier.catchUp(
			"studio",
			[candidate(1)],
			{ messages: 4, conversations: 2 },
			new Map(),
		);
		states.set("studio", listing(5, { read: 1 }));
		notifier.recheck();
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent).toEqual([]);

		// A later catch-up must not inherit the dropped catch-up's uncounted rest.
		notifier.catchUp("studio", [candidate(2)], none, new Map());
		await vi.advanceTimersByTimeAsync(GATHER_MS);
		expect(sent.map((notice) => notice.body)).toEqual(["message 2"]);
	});
});
