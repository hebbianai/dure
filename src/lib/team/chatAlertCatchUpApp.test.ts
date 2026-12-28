// The catch-up as the app wires it (chatAlertService): the notifier, the
// catch-up and this computer's marks in storage, over a store whose
// workspaces a test sets and whose batches it applies.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import {
	CATCH_UP_RETRY_MS,
	startChatAlertCatchUp,
} from "@/lib/team/chatAlertCatchUp";
import { readAlertMarks, writeAlertMarks } from "@/lib/team/chatAlertMarks";
import { createChatAlertNotifier } from "@/lib/team/chatAlertNotifier";
import type { ChatAlertNotice } from "@/lib/team/chatAlerts";
import type {
	TeamAnswer,
	TeamEvent,
	TeamQuery,
	TeamRefused,
} from "@/lib/team/client/contract";
import { UNREACHABLE } from "@/lib/team/client/reads";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import {
	applyWatched,
	emptyWorkspace,
	withAnswer,
	withReadMark,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { TeamMessage } from "@/lib/team/teamModel";

type Item = Extract<TeamAnswer, { answer: "conversations" }>["items"][number];

const dmWith = (
	id: string,
	who: string,
	lastSeq: number,
	read: number,
): Item => ({
	conversation: {
		id,
		kind: "dm",
		visibility: "private",
		parties: ["mina", who],
		lastSeq,
	},
	lastReadSeq: read,
	unread: lastSeq - read,
	mentions: 0,
});
const dm = (lastSeq: number, read: number) =>
	dmWith("dm-ray", "ray", lastSeq, read);

const listed = (id: string, ...items: Item[]): WorkspaceState =>
	withAnswer(
		emptyWorkspace({ id, principal: "mina" }),
		{ answer: "conversations", items },
		{ read: "conversations", replace: true },
	);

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

function memoryPlace() {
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
	return { storage, channel: "stable" };
}

/** The app's wiring (chatAlertService) over a fake store and storage. */
function app(
	initial: WorkspaceState[],
	place: ReturnType<typeof memoryPlace>,
	opts: {
		sends?: () => Promise<boolean>;
		names?: Map<string, string>;
	} = {},
) {
	let state: TeamClientState = {
		workspaces: new Map(initial.map((each) => [each.workspace.id, each])),
		read: true,
	};
	const names = opts.names ?? new Map([["ray", "Ray Kim"]]);
	const sends = opts.sends ?? (async () => true);
	const listeners = new Set<() => void>();
	const sent: ChatAlertNotice[] = [];
	const pending: {
		query: TeamQuery;
		resolve: (answer: TeamAnswer | TeamRefused) => void;
	}[] = [];
	let answerAtOnce:
		| ((query: TeamQuery) => TeamAnswer | TeamRefused)
		| undefined;
	const notifier = createChatAlertNotifier({
		wanted: () => true,
		inView: () => false,
		sends,
		notify: async (notice) => void sent.push(notice),
		sender: (_o, author) => names.get(author),
		readPeople: () => {},
		workspace: (organization) => state.workspaces.get(organization),
		keep: (organization, { marks, alerted }) => {
			const held = state.workspaces.get(organization);
			if (!held) return;
			writeAlertMarks(
				organization,
				{ ...(held.listed.size > 0 ? { marks } : {}), alerted },
				held.listed.keys(),
				place,
			);
		},
	});
	const stop = startChatAlertCatchUp({
		state: () => state,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => void listeners.delete(listener);
		},
		query: (_organization, query) =>
			answerAtOnce
				? Promise.resolve(answerAtOnce(query))
				: new Promise((resolve) => pending.push({ query, resolve })),
		sends,
		wanted: () => true,
		stored: (organization) => readAlertMarks(organization, place),
		prune: () => {},
		notifier,
	});
	const set = (next: WorkspaceState) => {
		state = {
			...state,
			workspaces: new Map(state.workspaces).set(next.workspace.id, next),
		};
		for (const listener of listeners) listener();
	};
	const batch = (events: TeamEvent[], gap = false, id = "studio") => {
		const before = state.workspaces.get(id) as WorkspaceState;
		const watched = { gap, events };
		const after = applyWatched(before, watched);
		set(after);
		notifier.observe({ organization: id, before, watched, after });
		return after;
	};
	return {
		notifier,
		sent,
		pending,
		names,
		set,
		batch,
		get: (id = "studio") => state.workspaces.get(id) as WorkspaceState,
		answerWith: (fn: typeof answerAtOnce) => {
			answerAtOnce = fn;
		},
		stop: () => {
			stop();
			notifier.stop();
		},
	};
}

const page = (...messages: TeamMessage[]): TeamAnswer => ({
	answer: "messages",
	messages,
	more: false,
});

beforeEach(() => {
	setLang("en");
	vi.useFakeTimers();
});
afterEach(() => vi.useRealTimers());

const kept = (organization: string, place: ReturnType<typeof memoryPlace>) =>
	readAlertMarks(organization, place)?.marks;
const keep = (
	organization: string,
	place: ReturnType<typeof memoryPlace>,
	seq: number,
) =>
	writeAlertMarks(
		organization,
		{ marks: new Map([["dm-ray", seq]]) },
		["dm-ray"],
		place,
	);
const reads =
	(...seqs: number[]) =>
	(query: TeamQuery) =>
		"conversation" in query
			? page(...seqs.map((seq) => message(seq)))
			: UNREACHABLE;
/** A gap, then the workspace read whole again at `after`. */
function gapThenRead(a: ReturnType<typeof app>, after: WorkspaceState) {
	a.batch([], true);
	a.set({ ...after, stale: true });
	a.set({ ...after, stale: false });
}

describe("the catch-up as the app wires it", () => {
	it("alerts once for a mention in a thread reply that came while the app was closed, and opens its thread", async () => {
		const place = memoryPlace();
		const design: Item = {
			conversation: {
				id: "design",
				kind: "channel",
				visibility: "open",
				name: "design",
				lastSeq: 6,
			},
			lastReadSeq: 3,
			unread: 3,
			mentions: 1,
		};
		writeAlertMarks(
			"studio",
			{ marks: new Map([["design", 3]]) },
			["design"],
			place,
		);
		const inDesign = { conversation: "design" };
		const posted = [
			message(4, inDesign),
			message(5, { ...inDesign, threadRoot: 2, mentions: ["mina"] }),
			message(6, { ...inDesign, threadRoot: 4 }),
		];
		/** A host's answers: its timeline holds only the top level. */
		const host = (query: TeamQuery) =>
			query.read === "messages"
				? page(...posted)
				: page(...posted.filter((each) => each.threadRoot === undefined));
		const a = app([listed("studio", design)], place);
		a.answerWith(host);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent).toMatchObject([
			{
				title: "Ray Kim in #design",
				body: "message 5",
				opens: { conversation: "design", seq: 5, thread: 2 },
			},
		]);
		a.stop();
		// The next start: nothing more.
		const again = app([listed("studio", design)], place);
		again.answerWith(host);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(again.sent).toEqual([]);
		again.stop();
	});

	it("skips a live alert read in another window while it gathers", async () => {
		const place = memoryPlace();
		const a = app([listed("studio", dm(3, 3))], place);
		await vi.advanceTimersByTimeAsync(0);
		a.batch([{ event: "posted", message: message(4) }]);
		a.set(withReadMark(a.get(), "dm-ray", 4));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent).toEqual([]);
		expect(kept("studio", place)).toEqual(new Map([["dm-ray", 4]]));
		a.stop();
	});

	it("leaves messages read in another window out of a waiting alert", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const a = app([listed("studio", dm(5, 3))], place);
		a.answerWith(reads(4, 5));
		await vi.advanceTimersByTimeAsync(500);
		a.set(withReadMark(a.get(), "dm-ray", 4));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 5"]);
		expect(kept("studio", place)).toEqual(new Map([["dm-ray", 5]]));
		a.stop();
	});

	it("leaves a workspace's kept marks alone until its list is in", async () => {
		const place = memoryPlace();
		keep("lab", place, 5);
		keep("studio", place, 3);
		const a = app(
			[
				listed("studio", dm(3, 3)),
				emptyWorkspace({ id: "lab", principal: "mina" }),
			],
			place,
		);
		a.answerWith(() => UNREACHABLE);
		await vi.advanceTimersByTimeAsync(0);
		a.batch(
			[{ event: "posted", message: message(1, { conversation: "dm-zoe" }) }],
			false,
			"lab",
		);
		expect(kept("lab", place)).toEqual(new Map([["dm-ray", 5]]));
		a.answerWith(reads(4, 5, 6, 7, 8, 9));
		a.set(listed("lab", dm(9, 3)));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 9\n3 more"]);
		a.stop();
	});

	it("takes a workspace joined meanwhile as a first run, which alerts nothing", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const a = app([listed("studio", dm(3, 3))], place);
		a.answerWith(() => UNREACHABLE);
		await vi.advanceTimersByTimeAsync(0);
		a.set(emptyWorkspace({ id: "lab", principal: "mina" }));
		a.batch([], true, "lab");
		expect(readAlertMarks("lab", place)).toBeUndefined();
		a.answerWith(reads(1, 2, 3, 4));
		a.set(listed("lab", dm(4, 0)));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent).toEqual([]);
		expect(kept("lab", place)).toEqual(new Map([["dm-ray", 4]]));
		a.stop();
	});

	it("keeps the marks where they are while a catch-up reads, and alerts what it read", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const a = app([listed("studio", dm(3, 3))], place);
		await vi.advanceTimersByTimeAsync(0);
		gapThenRead(a, listed("studio", dm(8, 3)));
		await vi.advanceTimersByTimeAsync(0);
		expect(a.pending).toHaveLength(1);
		a.batch([{ event: "posted", message: message(9, { author: "mina" }) }]);
		expect(kept("studio", place)).toEqual(new Map([["dm-ray", 3]]));
		a.pending[0].resolve(page(...[4, 5, 6, 7, 8].map((seq) => message(seq))));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 8\n4 more"]);
		expect(kept("studio", place)).toEqual(new Map([["dm-ray", 8]]));
		a.stop();
	});

	it("lets go what a catch-up read once a gap comes meanwhile, and reads again after it", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const a = app([listed("studio", dm(3, 3))], place);
		await vi.advanceTimersByTimeAsync(0);
		gapThenRead(a, listed("studio", dm(8, 3)));
		await vi.advanceTimersByTimeAsync(0);
		expect(a.pending).toHaveLength(1);
		// Another gap while it reads: message 5 was deleted meanwhile.
		a.batch([], true);
		a.set({ ...a.get(), stale: true });
		a.pending[0].resolve(page(...[4, 5, 6, 7, 8].map((seq) => message(seq))));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent).toEqual([]);
		a.answerWith(reads(4, 6, 7, 8));
		a.set({ ...a.get(), stale: false });
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 8\n3 more"]);
		a.stop();
	});

	it("holds a conversation it could not read until a catch-up reads it", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const a = app([listed("studio", dm(8, 3))], place);
		a.answerWith(() => UNREACHABLE);
		await vi.advanceTimersByTimeAsync(0);
		expect(kept("studio", place)).toEqual(new Map([["dm-ray", 3]]));
		a.batch([{ event: "posted", message: message(9, { author: "mina" }) }]);
		expect(kept("studio", place)).toEqual(new Map([["dm-ray", 3]]));
		a.answerWith(reads(4, 5, 6, 7, 8));
		gapThenRead(a, a.get());
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 8\n4 more"]);
		a.stop();
	});

	it("never alerts again after a restart what alerted before its workspace was caught up", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const first = app([listed("studio", dm(3, 3))], place);
		await vi.advanceTimersByTimeAsync(0);
		// A gap; while it is read again, Ray writes, and it alerts at once.
		first.batch([], true);
		first.set({ ...first.get(), stale: true });
		first.batch([{ event: "posted", message: message(4) }]);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(first.sent.map((notice) => notice.body)).toEqual(["message 4"]);
		// The app quits before the reread is done.
		first.stop();
		const again = app([listed("studio", dm(5, 3))], place);
		again.answerWith(reads(4, 5));
		await vi.advanceTimersByTimeAsync(3_000);
		expect(again.sent.map((notice) => notice.body)).toEqual(["message 5"]);
		again.stop();
	});

	it("alerts in the catch-up after a gap what the gap let go while it gathered or waited for a name", async () => {
		for (const waiting of ["gathering", "unnamed"] as const) {
			const place = memoryPlace();
			keep("studio", place, 3);
			const a = app([listed("studio", dm(3, 3))], place, {
				names: waiting === "unnamed" ? new Map() : undefined,
			});
			a.answerWith(reads());
			await vi.advanceTimersByTimeAsync(0);
			a.batch([{ event: "posted", message: message(4) }]);
			await vi.advanceTimersByTimeAsync(500);
			a.batch([], true);
			a.names.set("ray", "Ray Kim");
			a.answerWith(reads(4));
			a.set({ ...a.get(), stale: false });
			await vi.advanceTimersByTimeAsync(15_000);
			expect(a.sent.map((notice) => notice.body)).toEqual(["message 4"]);
			expect(kept("studio", place)).toEqual(new Map([["dm-ray", 4]]));
			a.stop();
		}
	});

	it("drops a catch-up a gap interrupts while it asks whether this window sends", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		let answer: ((sends: boolean) => void) | undefined;
		let gate: Promise<boolean> | undefined = new Promise((resolve) => {
			answer = resolve;
		});
		const a = app([listed("studio", dm(5, 3))], place, {
			sends: () => gate ?? Promise.resolve(true),
		});
		a.answerWith(reads(4, 5));
		a.batch([], true);
		gate = undefined;
		answer?.(true);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(a.sent).toEqual([]);
		a.answerWith(reads(4, 5, 6, 7));
		a.set({ ...listed("studio", dm(7, 3)), stale: false });
		await vi.advanceTimersByTimeAsync(15_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 7\n3 more"]);
		a.stop();
	});

	it("catches up in a window that becomes the one sending alerts, so nothing alerts twice after a restart", async () => {
		const place = memoryPlace();
		writeAlertMarks(
			"studio",
			{
				marks: new Map([
					["dm-ray", 3],
					["dm-zoe", 0],
				]),
			},
			["dm-ray", "dm-zoe"],
			place,
		);
		const names = new Map([
			["ray", "Ray Kim"],
			["zoe", "Zoe Park"],
		]);
		const both = (ray: number, zoe: number) =>
			listed(
				"studio",
				dmWith("dm-ray", "ray", ray, 3),
				dmWith("dm-zoe", "zoe", zoe, 0),
			);
		let mainOpen = true;
		const torn = app([both(3, 0)], place, {
			sends: async () => !mainOpen,
			names,
		});
		torn.answerWith(() => UNREACHABLE);
		await vi.advanceTimersByTimeAsync(0);
		// Main closes: this window sends now, and catches up soon after.
		mainOpen = false;
		await vi.advanceTimersByTimeAsync(CATCH_UP_RETRY_MS);
		torn.batch([
			{
				event: "posted",
				message: message(1, { conversation: "dm-zoe", author: "zoe" }),
			},
		]);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(torn.sent.map((notice) => notice.body)).toEqual(["message 1"]);
		expect(kept("studio", place)).toEqual(
			new Map([
				["dm-ray", 3],
				["dm-zoe", 1],
			]),
		);
		torn.stop();
		const again = app([both(3, 1)], place, { names });
		again.answerWith((query) =>
			"conversation" in query && query.conversation === "dm-zoe"
				? page(message(1, { conversation: "dm-zoe", author: "zoe" }))
				: UNREACHABLE,
		);
		await vi.advanceTimersByTimeAsync(15_000);
		expect(again.sent).toEqual([]);
		again.stop();
	});

	it("tries a conversation it could not read again soon, not only at the next gap", async () => {
		const place = memoryPlace();
		keep("studio", place, 3);
		const a = app([listed("studio", dm(5, 3))], place);
		a.answerWith(() => UNREACHABLE);
		await vi.advanceTimersByTimeAsync(0);
		expect(a.sent).toEqual([]);
		a.answerWith(reads(4, 5));
		await vi.advanceTimersByTimeAsync(CATCH_UP_RETRY_MS + 3_000);
		expect(a.sent.map((notice) => notice.body)).toEqual(["message 5\n1 more"]);
		a.stop();
	});
});
