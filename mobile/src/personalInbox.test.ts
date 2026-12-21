import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { recentList } from "@/lib/team/recentConversations";
import type { HubSessions } from "./allSessions";
import type { WatchNotice } from "./ipc";
import { createPersonalInbox, type PersonalInbox } from "./personalInbox";

const LAPTOP = { id: "hub-1", label: "Laptop" };

const hub = (over: Partial<HubSessions> = {}): HubSessions => ({
	hubId: LAPTOP.id,
	hubLabel: LAPTOP.label,
	reachable: true,
	sessions: [],
	personal: true,
	...over,
});

const said = (...texts: string[]) => ({
	result: {
		answer: {
			answer: "recent",
			with: {
				organizationId: "org-1",
				items: texts.map((text, index) => ({
					conversation: `cnv-${index}`,
					kind: "dm",
					with: [],
					newest: { seq: 1, atMs: 100 - index, author: "prn-1", text, files: 0 },
					unread: 1,
					lastReadSeq: 0,
				})),
			},
		},
	},
});

/** Lets the answers that are ready land. */
const settle = () => vi.advanceTimersByTimeAsync(0);

describe("personalInbox", () => {
	const query = vi.fn();
	const stop = vi.fn();
	const changed = vi.fn();
	let notify: (notice: WatchNotice) => void;
	const watch = vi.fn(async (_id: string, onNotice: (notice: WatchNotice) => void) => {
		notify = onNotice;
		return stop;
	});
	let inbox: PersonalInbox;
	const open = (now = 5_000) => createPersonalInbox({ query, watch, storage: localStorage, changed, now: () => now });
	const texts = (from: PersonalInbox) => recentList(from.sources()).map((each) => each.row.newest.text);

	beforeEach(() => {
		vi.useFakeTimers();
		localStorage.clear();
		for (const mock of [query, stop, changed, watch]) mock.mockClear();
		query.mockReset().mockResolvedValue(said("Tests pass."));
		inbox = open();
	});
	afterEach(() => {
		inbox.dispose();
		vi.useRealTimers();
	});

	async function listen(): Promise<void> {
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		await settle();
		notify("changed");
		await settle();
	}

	it("reads as the watch is taken and whenever something was said", async () => {
		await listen();
		expect(query).toHaveBeenCalledWith(LAPTOP.id, { read: "recent", kinds: ["dm"], limit: 50 });
		expect(inbox.sources()).toMatchObject([{ id: LAPTOP.id, label: "Laptop", reachable: true, readAtMs: 5_000 }]);
		query.mockResolvedValue(said("Merged.", "Tests pass."));
		notify("changed");
		await settle();
		expect(texts(inbox)).toEqual(["Merged.", "Tests pass."]);
		expect(changed).toHaveBeenCalledTimes(2);
	});

	it("reads once more, not once each, for what is said while a read is out", async () => {
		await listen();
		let answer: (outcome: unknown) => void = () => {};
		query.mockClear().mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
		for (let notices = 0; notices < 3; notices += 1) notify("changed");
		expect(query).toHaveBeenCalledTimes(1);
		answer(said("Old."));
		await settle();
		expect(query).toHaveBeenCalledTimes(2);
		expect(texts(inbox)).toEqual(["Tests pass."]);
	});

	it("says when a read that was asked for landed, and the one asked for meanwhile", async () => {
		await listen();
		let answer: (outcome: unknown) => void = () => {};
		query.mockReturnValueOnce(new Promise((resolve) => (answer = resolve))).mockResolvedValue(said("Merged."));
		notify("changed");
		let landed = false;
		const read = inbox.read(LAPTOP.id).then(() => (landed = true));
		await settle();
		expect(landed).toBe(false);
		answer(said("Old."));
		await read;
		expect(texts(inbox)).toEqual(["Merged."]);
		// One it doesn't know, and one that is unpaired meanwhile, keep nobody waiting.
		await inbox.read("hub-9");
		query.mockReturnValueOnce(new Promise(() => {}));
		const unpaired = inbox.read(LAPTOP.id);
		inbox.observe([], {}, {});
		await unpaired;
	});

	it("asks only a computer that serves it, and one watch for each", async () => {
		const { personal: _personal, ...older } = hub();
		inbox.observe([LAPTOP], { [LAPTOP.id]: older }, {});
		await settle();
		expect(watch).not.toHaveBeenCalled();
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		await settle();
		expect(watch).toHaveBeenCalledTimes(1);
	});

	it("keeps showing what a computer said last, with when, while it can't be reached", async () => {
		await listen();
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub({ reachable: false }) }, {});
		expect(stop).toHaveBeenCalledTimes(1);
		expect(inbox.sources()).toMatchObject([{ reachable: false, readAtMs: 5_000 }]);
		expect(texts(inbox)).toEqual(["Tests pass."]);

		// The app starts again, and the computer is still away.
		inbox.dispose();
		inbox = open(9_000);
		inbox.observe([LAPTOP], {}, {});
		// Not asked yet: nothing says that it can't be reached.
		expect(inbox.sources()).toMatchObject([{ reachable: true, readAtMs: 5_000 }]);
		inbox.observe([LAPTOP], {}, { [LAPTOP.id]: "hub_unreachable" });
		expect(inbox.sources()).toMatchObject([{ reachable: false, readAtMs: 5_000 }]);
		expect(texts(inbox)).toEqual(["Tests pass."]);
	});

	it("asks again after a read that failed, and says meanwhile that the rows are old", async () => {
		await listen();
		query.mockResolvedValueOnce({ failed: "unavailable" });
		notify("changed");
		await settle();
		expect(inbox.sources()).toMatchObject([{ reachable: false }]);
		expect(texts(inbox)).toEqual(["Tests pass."]);
		query.mockResolvedValue(said("Back."));
		await vi.advanceTimersByTimeAsync(2_000);
		expect(inbox.sources()).toMatchObject([{ reachable: true }]);
		expect(texts(inbox)).toEqual(["Back."]);
	});

	it("tells that a computer went away, and calls it back only once it was read", async () => {
		await listen();
		changed.mockClear();
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub({ reachable: false }) }, {});
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub({ reachable: false }) }, {});
		await settle();
		expect(changed.mock.calls).toEqual([[LAPTOP.id]]);
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		await settle();
		expect(inbox.sources()).toMatchObject([{ reachable: false }]);
		notify("changed");
		await settle();
		expect(inbox.sources()).toMatchObject([{ reachable: true }]);
	});

	it("finds out that a computer went away when its watch ends", async () => {
		await listen();
		changed.mockClear();
		query.mockRejectedValue(new Error("no route"));
		notify("ended");
		await settle();
		expect(inbox.sources()).toMatchObject([{ reachable: false }]);
		expect(changed.mock.calls).toEqual([[LAPTOP.id]]);
	});

	it("reads a computer that answers again, though it takes no watch yet", async () => {
		await listen();
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub({ reachable: false }) }, {});
		watch.mockRejectedValueOnce(new Error("starting"));
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		await settle();
		expect(inbox.sources()).toMatchObject([{ reachable: true }]);
	});

	it("waits for the computer of an open conversation, though the census rests", async () => {
		await listen();
		inbox.dispose();
		inbox = open();
		inbox.observe([LAPTOP], {}, { [LAPTOP.id]: "hub_unreachable" });
		watch.mockClear().mockRejectedValueOnce(new Error("no route"));
		inbox.show(LAPTOP.id);
		await settle();
		expect(watch).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(2_000);
		expect(watch).toHaveBeenCalledTimes(2);
		notify("changed");
		await settle();
		expect(inbox.sources()).toMatchObject([{ reachable: true }]);

		stop.mockClear();
		inbox.show(undefined);
		expect(stop).toHaveBeenCalledTimes(1);
	});

	it("starts afresh with a computer paired again", async () => {
		await listen();
		inbox.dispose();
		inbox = open();
		inbox.observe([LAPTOP], {}, {});
		expect(texts(inbox)).toEqual(["Tests pass."]);
		inbox.observe([], {}, {});
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		expect(inbox.sources()).toEqual([]);
	});

	it("forgets a computer that is no longer paired", async () => {
		await listen();
		inbox.observe([], {}, {});
		expect(inbox.sources()).toEqual([]);
		expect(stop).toHaveBeenCalledTimes(1);
		expect(JSON.stringify({ ...localStorage })).not.toContain("Tests pass.");
	});

	it("starts with nothing from a store it can't read", () => {
		for (const broken of ["{", "7", JSON.stringify({ [LAPTOP.id]: { readAtMs: "soon" } })]) {
			localStorage.setItem("dure.phone.personal.v1", broken);
			const started = open();
			started.observe([LAPTOP], {}, {});
			expect(started.sources()).toEqual([]);
			started.dispose();
		}
	});
});
