import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { recentList } from "@/lib/team/recentConversations";
import type { HubSessions } from "./allSessions";
import type { WatchNotice } from "./ipc";
import { createPersonalInbox, type PersonalInbox } from "./personalInbox";
import { keepDraft, keptDraft, putBack } from "./personalKept";
import { isServer, placeId, placeOf } from "./personalPlaces";

const LAPTOP = { id: "hub-1", hubId: "hub-1", label: "Laptop" };
/** A server the laptop asks for this phone. */
const SERVER = { id: placeId("hub-1", "gate"), hubId: "hub-1", label: "build-01" };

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

/** Lets the answers that are ready land, and those asked for as they do. */
const drain = async () => {
	for (let round = 0; round < 12; round += 1) await settle();
};

/** A watch stand-in that keeps, for each place watched now, what tells it. */
function watches() {
	const held = new Map<string, (notice: WatchNotice) => void>();
	const watch = vi.fn(async (place: string, onNotice: (notice: WatchNotice) => void) => {
		held.set(place, onNotice);
		return () => {
			held.delete(place);
		};
	});
	return { held, watch };
}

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

	it("keeps the first timestamp for the same message from a fast server, as Work does", async () => {
		await listen();
		const next = said("Tests pass.");
		const newest = next.result.answer.with.items[0].newest;
		newest.atMs = 200;
		query.mockResolvedValue(next);
		await inbox.read(LAPTOP.id);
		expect(inbox.sources()[0].rows[0].newest.atMs).toBe(100);
		newest.seq++;
		await inbox.read(LAPTOP.id);
		expect(inbox.sources()[0].rows[0].newest.atMs).toBe(200);
	});

	it("adopts the server's real time once a message is more than a minute old", async () => {
		const time = 1_797_760_000_000;
		let now = time;
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch, storage: localStorage, changed, now: () => now });
		query.mockImplementation(async () => {
			const answer = said("Tests pass.");
			answer.result.answer.with.items[0].newest.atMs = Math.min(now, time + 300);
			return answer;
		});
		await listen();
		const shown = () => inbox.sources()[0].rows[0].newest.atMs;
		expect(shown()).toBe(time);
		now += 60_300;
		await inbox.read(LAPTOP.id);
		expect(shown()).toBe(time);
		now++;
		await inbox.read(LAPTOP.id);
		expect(shown()).toBe(time + 300);
	});

	it("keeps a failed start in memory across a timeout and a broken receipt until a good watch answer", async () => {
		const failedStart = { stage: "runtime_launch", startFailedAtMs: 45 };
		const answer = (value?: unknown) => {
			const result = said("First note");
			Object.assign(result.result.answer.with.items[0], { failedStart: value, with: [
				{ principal: "prn-a", kind: "agent", agentId: "a", name: "Notes" },
			] });
			return result;
		};
		const current = () => recentList(inbox.sources())[0]?.row.failedStart;
		await listen();
		query.mockResolvedValue(answer(failedStart));
		notify("changed");
		await settle();
		expect(current()).toEqual(failedStart);
		expect(JSON.stringify(localStorage)).not.toContain("failedStart");
		query.mockRejectedValueOnce(new Error("timed out"));
		await inbox.read(LAPTOP.id);
		expect(current()).toEqual(failedStart);
		query.mockResolvedValueOnce(answer(null));
		await inbox.read(LAPTOP.id);
		expect(current()).toEqual(failedStart);
		query.mockResolvedValueOnce(answer());
		await inbox.read(LAPTOP.id);
		expect(current()).toBeUndefined();
		query.mockResolvedValue(said());
		notify("changed");
		await settle();
		expect(texts(inbox)).toEqual([]);
	});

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

	/** Each watch opened since the last look says it was taken, as a computer's does. */
	async function taken(): Promise<void> {
		await settle();
		for (const [, onNotice] of watch.mock.calls.splice(0)) onNotice("changed");
		await settle();
	}

	it("shows a server's conversations under its name, through the computer that asks it", async () => {
		query.mockImplementation(async (place: string) => (place === SERVER.id ? said("Ready on the server.") : said()));
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		await settle();
		expect(watch.mock.calls.map(([place]) => place)).toEqual([LAPTOP.id, SERVER.id]);
		await taken();
		const shown = recentList(inbox.sources()).map((each) => [each.source.label, each.row.newest.text]);
		expect(shown).toEqual([["build-01", "Ready on the server."]]);
	});

	it("tells whether each place it asks answers, also one never read, but not one set aside", async () => {
		const other = { id: placeId("hub-1", "old"), hubId: "hub-1", label: "old-01" };
		query.mockImplementation(async (place: string) =>
			place === SERVER.id ? Promise.reject(new Error("no app")) : place === other.id ? { failed: "remote_unsupported" } : said("Tests pass."),
		);
		inbox.observe([LAPTOP, SERVER, other], { [LAPTOP.id]: hub() }, {});
		await taken();
		await drain();
		expect(inbox.sources().map((source) => source.id)).toEqual([LAPTOP.id]);
		expect(inbox.reach()).toEqual([
			{ id: LAPTOP.id, label: "Laptop", reachable: true, readAtMs: 5_000 },
			{ id: SERVER.id, label: "build-01", reachable: false },
		]);
	});

	/** Lists the places every two seconds, as the census does while home shows, for `ms`. */
	async function listFor(places: readonly { readonly id: string; readonly hubId: string; readonly label: string }[], ms: number) {
		for (let waited = 0; waited < ms; waited += 2_000) {
			inbox.observe(places, { [LAPTOP.id]: hub() }, {});
			await vi.advanceTimersByTimeAsync(2_000);
		}
	}

	/**
	 * A computer or an app from before servers says a server keeps nothing
	 * (`remote_unsupported`): the phone shows what it shows without servers, with
	 * no notice and no watch of it, and asks again once a minute, never sooner.
	 */
	it("sets a place that keeps no messages aside, unwatched, and asks it again once a minute, never sooner", async () => {
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch, storage: localStorage, changed, now: () => Date.now() });
		let keeps = false;
		query.mockImplementation(async (place: string) =>
			place !== SERVER.id ? said("Tests pass.") : keeps ? said("Ready on the server.") : { failed: "remote_unsupported" },
		);
		const asked = () => query.mock.calls.filter(([place]) => place === SERVER.id).length;
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		await taken();
		expect(texts(inbox)).toEqual(["Tests pass."]);
		expect(inbox.sources().map((source) => source.id)).toEqual([LAPTOP.id]);
		expect(stop).toHaveBeenCalledTimes(1);
		await listFor([LAPTOP, SERVER], 58_000);
		expect(asked()).toBe(1);
		expect(watch.mock.calls.filter(([place]) => place === SERVER.id)).toHaveLength(0);
		expect(inbox.sources().map((source) => source.id)).toEqual([LAPTOP.id]);
		await listFor([LAPTOP, SERVER], 4_000);
		expect(asked()).toBe(2);
		keeps = true;
		await listFor([LAPTOP, SERVER], 56_000);
		expect(asked()).toBe(2);
		await listFor([LAPTOP, SERVER], 6_000);
		expect(asked()).toBe(3);
		expect([...texts(inbox)].sort()).toEqual(["Ready on the server.", "Tests pass."]);
	});

	it("leaves an empty computer out of Work and Computers and stops its refused watch", async () => {
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch, storage: localStorage, changed, now: Date.now });
		query.mockResolvedValue({ failed: "remote_unsupported" });
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		notify("ended");
		await settle();
		await listFor([LAPTOP], 60_000);
		expect(watch).toHaveBeenCalledTimes(1);
		expect(query).toHaveBeenCalledTimes(1);
		expect(inbox.sources()).toEqual([]);
		expect(inbox.reach()).toEqual([]);
		await listFor([LAPTOP], 2_000);
		expect(query).toHaveBeenCalledTimes(2);
		expect(watch).toHaveBeenCalledTimes(1);

		// Opening a conversation explicitly refreshes even before the next poll.
		query.mockResolvedValue(said());
		await inbox.read(LAPTOP.id);
		expect(watch).toHaveBeenCalledTimes(2);
		query.mockResolvedValue(said("First message"));
		notify("changed");
		await settle();
		expect(texts(inbox)).toEqual(["First message"]);
	});

	it("refreshes after open even if an earlier empty poll lands late", async () => {
		let finish: (outcome: unknown) => void = () => {};
		query.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		notify("ended");
		const refreshed = inbox.read(LAPTOP.id);
		finish({ failed: "remote_unsupported" });
		await refreshed;
		expect(watch).toHaveBeenCalledTimes(2);
		expect(query).toHaveBeenCalledTimes(2);
		expect(texts(inbox)).toEqual(["Tests pass."]);
	});

	it.each(["unavailable", "disconnected"])("keeps the read after open when a probe fails (%s)", async (failure) => {
		inbox.dispose();
		let now = 5_000;
		inbox = createPersonalInbox({ query, watch, storage: localStorage, changed, now: () => now });
		const list = () => inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		query.mockResolvedValueOnce({ failed: "remote_unsupported" });
		list();
		notify("ended");
		await settle();

		now += 60_000;
		if (failure === "unavailable") query.mockResolvedValueOnce({ failed: "unavailable" });
		else query.mockRejectedValueOnce(new Error("connection dropped"));
		list();
		expect(query).toHaveBeenCalledTimes(2);
		// Open before the probe's promise settles. Even a failed refresh must stop here.
		query.mockResolvedValueOnce({ failed: "unavailable" });
		await inbox.read(LAPTOP.id);
		await settle();
		expect(query).toHaveBeenCalledTimes(3);
		expect(watch).toHaveBeenCalledTimes(1);
		expect(inbox.reach()).toEqual([]);

		await inbox.read(LAPTOP.id);
		expect(query).toHaveBeenCalledTimes(4);
		expect(watch).toHaveBeenCalledTimes(2);
		expect(texts(inbox)).toEqual(["Tests pass."]);
	});

	it("keeps what it read of a place that says it has nothing, and shows it once it answers", async () => {
		let now = 5_000;
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch, storage: localStorage, changed, now: () => now });
		let server: unknown = said("Ready on the server.");
		query.mockImplementation(async (place: string) => (place === SERVER.id ? server : said("Tests pass.")));
		const both = ["Ready on the server.", "Tests pass."];
		const shown = () => [...texts(inbox)].sort();
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		await taken();
		expect(shown()).toEqual(both);
		// The app had not learned its servers yet.
		server = { failed: "remote_unsupported" };
		await inbox.read(SERVER.id);
		expect(shown()).toEqual(["Tests pass."]);
		expect(JSON.stringify({ ...localStorage })).toContain("Ready on the server.");
		// Asked again while out of reach, it is still not shown as such.
		server = { failed: "unavailable" };
		now += 120_000;
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		await settle();
		expect(inbox.sources().map((source) => source.id)).toEqual([LAPTOP.id]);
		server = said("Ready on the server.");
		now += 120_000;
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		await settle();
		expect(shown()).toEqual(both);
	});

	it("keeps a server its computer no longer lists, with what was typed to it, until the computer is unpaired", async () => {
		query.mockImplementation(async (place: string) => (place === SERVER.id ? said("Ready on the server.") : said("Tests pass.")));
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		await taken();
		keepDraft(localStorage, SERVER.id, "cnv-0", { text: "B, please." });
		// The app closed, and the server is no longer listed: it leaves the list.
		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		expect(texts(inbox)).toEqual(["Tests pass."]);
		expect(keptDraft(localStorage, SERVER.id, "cnv-0")?.text).toBe("B, please.");
		// It is listed again: what was read of it shows before it is asked.
		query.mockImplementation(() => new Promise(() => {}));
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		expect([...texts(inbox)].sort()).toEqual(["Ready on the server.", "Tests pass."]);
		inbox.observe([], {}, {});
		expect(keptDraft(localStorage, SERVER.id, "cnv-0")).toBeUndefined();
		expect(JSON.stringify({ ...localStorage })).not.toContain("Ready on the server.");
	});

	it("keeps a server draft when the server disappears before its first list arrives", async () => {
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		// Opening through the agent gives the conversation before the recent list.
		query.mockReturnValueOnce(new Promise(() => {}));
		const reading = inbox.read(SERVER.id);
		const paired = (id: string) => inbox.reach().some((place) => place.id === id);
		const draft = () => keptDraft(localStorage, SERVER.id, "cnv-new");
		keepDraft(localStorage, SERVER.id, "cnv-new", { text: "Check the build." }, paired);
		expect(draft()?.text).toBe("Check the build.");

		inbox.observe([LAPTOP], { [LAPTOP.id]: hub() }, {});
		await reading;
		// It can be sent meanwhile: what was sent must not come back as unsent.
		keepDraft(localStorage, SERVER.id, "cnv-new", { text: "" }, paired);
		expect(draft()).toBeUndefined();
		keepDraft(localStorage, SERVER.id, "cnv-new", { text: "And the tests." }, paired);
		inbox.observe([LAPTOP, SERVER], { [LAPTOP.id]: hub() }, {});
		expect(draft()?.text).toBe("And the tests.");
		inbox.observe([], {}, {});
		expect(draft()).toBeUndefined();
		keepDraft(localStorage, SERVER.id, "cnv-new", { text: "Too late." }, paired);
		expect(draft()).toBeUndefined();
	});

	it("keeps an answer put back for a paired computer it holds no list of yet", async () => {
		const other = { id: "hub-2", hubId: "hub-2", label: "Studio" };
		putBack(localStorage, other.id, "cnv-1", { text: "B, please.", clientId: "alert-1" });
		// The other computer hasn't listed yet; the laptop's first read is kept.
		inbox.observe([LAPTOP, other], { [LAPTOP.id]: hub() }, {});
		await taken();
		expect(texts(inbox)).toEqual(["Tests pass."]);
		expect(keptDraft(localStorage, other.id, "cnv-1")?.text).toBe("B, please.");
	});

	it("watches the three servers of a computer with the newest messages, and reads the others now and then", async () => {
		let now = 5_000;
		/** The watches held now, and those already told they were taken. */
		const held = new Map<string, (notice: WatchNotice) => void>();
		const told = new Set<string>();
		const watching = vi.fn(async (place: string, onNotice: (notice: WatchNotice) => void) => {
			held.set(place, onNotice);
			return () => {
				held.delete(place);
				told.delete(place);
			};
		});
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch: watching, storage: localStorage, changed, now: () => now });
		const servers = [0, 1, 2, 3, 4].map((n) => ({ id: placeId("hub-1", `s-${n}`), hubId: "hub-1", label: `s-${n}` }));
		// The last said something last.
		query.mockImplementation(async (place: string) => {
			const answer = said(`From ${place}.`);
			answer.result.answer.with.items[0].newest.atMs = 1_000 + servers.findIndex((server) => server.id === place);
			return answer;
		});
		const observe = async () => {
			inbox.observe([LAPTOP, ...servers], { [LAPTOP.id]: hub() }, {});
			await settle();
			for (const [place, onNotice] of held)
				if (!told.has(place)) {
					told.add(place);
					onNotice("changed");
				}
			await settle();
		};
		const reads = () => servers.map((server) => query.mock.calls.filter(([asked]) => asked === server.id).length);
		await observe();
		expect(reads()).toEqual([1, 1, 1, 1, 1]);
		// What each said is known now.
		await observe();
		expect(servers.map((server) => held.has(server.id))).toEqual([false, false, true, true, true]);
		expect(held.has(LAPTOP.id)).toBe(true);
		expect(reads()).toEqual([1, 1, 1, 2, 2]);
		now += 120_000;
		await observe();
		expect(reads()).toEqual([2, 2, 1, 2, 2]);
	});

	it("reads a server it doesn't watch as soon as its computer answers again", async () => {
		let now = 5_000;
		const held = new Map<string, (notice: WatchNotice) => void>();
		const told = new Set<string>();
		const watching = vi.fn(async (place: string, onNotice: (notice: WatchNotice) => void) => {
			held.set(place, onNotice);
			return () => {
				held.delete(place);
				told.delete(place);
			};
		});
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch: watching, storage: localStorage, changed, now: () => now });
		const servers = [0, 1, 2, 3].map((n) => ({ id: placeId("hub-1", `s-${n}`), hubId: "hub-1", label: `s-${n}` }));
		// The first said something first, so it is the one not watched.
		query.mockImplementation(async (place: string) => {
			const answer = said(`From ${place}.`);
			answer.result.answer.with.items[0].newest.atMs = 1_000 + servers.findIndex((server) => server.id === place);
			return answer;
		});
		const observe = async (reachable: boolean) => {
			inbox.observe([LAPTOP, ...servers], { [LAPTOP.id]: hub({ reachable }) }, {});
			await settle();
			for (const [place, onNotice] of held)
				if (!told.has(place)) {
					told.add(place);
					onNotice("changed");
				}
			await drain();
		};
		const first = servers[0].id;
		const reads = () => query.mock.calls.filter(([asked]) => asked === first).length;
		const answers = () => inbox.reach().find((place) => place.id === first)?.reachable;
		await observe(true);
		await observe(true);
		expect(held.has(first)).toBe(false);
		const before = reads();
		now += 10_000;
		await observe(false);
		expect(answers()).toBe(false);
		now += 10_000;
		await observe(true);
		expect(reads()).toBe(before + 1);
		expect(answers()).toBe(true);
	});

	it("reads one server of a computer at a time, the one waiting longest first, and watches three of each", async () => {
		const DESK = { id: "hub-2", hubId: "hub-2", label: "Desk" };
		const servers = [LAPTOP, DESK].flatMap(({ hubId }) =>
			["a", "b", "c", "d"].map((box) => ({ id: placeId(hubId, box), hubId, label: box })),
		);
		const { held, watch: watching } = watches();
		const answers = new Map<string, () => void>();
		query.mockImplementation(
			(place: string) =>
				new Promise((resolve) =>
					answers.set(place, () => {
						answers.delete(place);
						resolve(said(`From ${place}.`));
					}),
				),
		);
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch: watching, storage: localStorage, changed, now: () => 5_000 });
		inbox.observe([LAPTOP, DESK, ...servers], { [LAPTOP.id]: hub(), [DESK.id]: hub({ hubId: DESK.id }) }, {});
		await drain();
		const heldServers = () => [...held.keys()].filter(isServer);
		expect(heldServers().map((place) => placeOf(place).hubId).sort()).toEqual(["hub-1", "hub-1", "hub-1", "hub-2", "hub-2", "hub-2"]);
		for (const onNotice of [...held.values()]) onNotice("changed");
		await drain();
		const order = new Map<string, string[]>();
		const outNow = () => [...answers.keys()].filter((place) => servers.some((server) => server.id === place));
		expect(outNow().map((place) => placeOf(place).hubId).sort()).toEqual(["hub-1", "hub-2"]);
		while (outNow().length) {
			const out = outNow();
			expect(new Set(out.map((place) => placeOf(place).hubId)).size).toBe(out.length);
			for (const place of out) {
				order.set(placeOf(place).hubId, [...(order.get(placeOf(place).hubId) ?? []), placeOf(place).boxId]);
				answers.get(place)?.();
			}
			await drain();
		}
		// The unwatched one was asked at once; the watched ones as they were told, in turn.
		expect(Object.fromEntries(order)).toEqual({ "hub-1": ["d", "a", "b", "c"], "hub-2": ["d", "a", "b", "c"] });
		for (const server of servers) expect(query.mock.calls.filter(([place]) => place === server.id)).toHaveLength(1);
	});

	it("watches a server out of reach after those that answer, and the one whose conversation is open", async () => {
		const [a, b, c, d] = ["a", "b", "c", "d"].map((box) => ({ id: placeId("hub-1", box), hubId: "hub-1", label: box }));
		const { held, watch: watching } = watches();
		let reachable = true;
		query.mockImplementation(async (place: string) => {
			if (place !== a.id) return said(`From ${place}.`);
			if (!reachable) throw new Error("out of reach");
			const answer = said("Newest.");
			answer.result.answer.with.items[0].newest.atMs = 2_000;
			return answer;
		});
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch: watching, storage: localStorage, changed, now: () => 5_000 });
		const observe = async () => {
			inbox.observe([LAPTOP, d, c, b, a], { [LAPTOP.id]: hub() }, {});
			await drain();
		};
		const watched = () => [a, b, c, d].filter((server) => held.has(server.id)).map((server) => server.label);
		await observe();
		for (const onNotice of [...held.values()]) onNotice("changed");
		await drain();
		await observe();
		expect(watched()).toEqual(["a", "c", "d"]);
		reachable = false;
		held.get(a.id)?.("changed");
		await drain();
		await observe();
		expect(watched()).toEqual(["b", "c", "d"]);
		inbox.show(a.id);
		expect(watched()).toEqual(["a", "b", "c", "d"]);
	});

	it("reads a watched server that said something before the unwatched ones that wait", async () => {
		let now = 5_000;
		const servers = ["a", "b", "c", "d", "e"].map((box) => ({ id: placeId("hub-1", box), hubId: "hub-1", label: box }));
		const [a, , , d, e] = servers.map((server) => server.id);
		const { held, watch: watching } = watches();
		const answers = new Map<string, () => void>();
		query.mockImplementation(
			(place: string) =>
				new Promise((resolve) =>
					answers.set(place, () => {
						answers.delete(place);
						resolve(said(`From ${place}.`));
					}),
				),
		);
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch: watching, storage: localStorage, changed, now: () => now });
		const observe = async () => {
			inbox.observe([LAPTOP, ...servers], { [LAPTOP.id]: hub() }, {});
			await drain();
		};
		const out = () => [...answers.keys()].filter(isServer);
		const answerAll = async () => {
			while (out().length) {
				for (const place of out()) answers.get(place)?.();
				await drain();
			}
		};
		await observe();
		for (const onNotice of [...held.values()]) onNotice("changed");
		await drain();
		await answerAll();
		expect(servers.filter((server) => held.has(server.id)).map((server) => server.label)).toEqual(["a", "b", "c"]);
		// Something was said on a, which was read then.
		now = 30_000;
		held.get(a)?.("changed");
		await drain();
		await answerAll();
		// d and e come due; e waits behind d, and a says something meanwhile.
		now = 65_000;
		await observe();
		expect(out()).toEqual([d]);
		held.get(a)?.("changed");
		await drain();
		answers.get(d)?.();
		await drain();
		expect(out()).toEqual([a]);
		answers.get(a)?.();
		await drain();
		expect(out()).toEqual([e]);
	});

	/**
	 * Nothing drops: a computer that follows eight servers for its phones
	 * refuses to watch one more, and a phone watches three of a computer's.
	 * Each of nine servers whose watches are all refused that way still shows,
	 * is read at least once a minute as the list lands, and says nothing of it.
	 */
	it("shows the ninth server of a computer that refuses its watch, and reads it at least once a minute, with no notice", async () => {
		const servers = Array.from({ length: 9 }, (_, n) => ({ id: placeId("hub-1", `s-${n + 1}`), hubId: "hub-1", label: `s-${n + 1}` }));
		const ninth = servers[8].id;
		// A refused watch ends at once, never taken, as the phone's native side tells it.
		const refusing = vi.fn(async (place: string, onNotice: (notice: WatchNotice) => void) => {
			if (isServer(place)) queueMicrotask(() => onNotice("ended"));
			return () => {};
		});
		const readAt = new Map<string, number[]>();
		let words = "Waiting for review.";
		query.mockImplementation(async (place: string) => {
			readAt.set(place, [...(readAt.get(place) ?? []), Date.now()]);
			return said(place === ninth ? words : `From ${placeOf(place).boxId}.`);
		});
		inbox.dispose();
		inbox = createPersonalInbox({ query, watch: refusing, storage: localStorage, changed, now: () => Date.now() });
		await listFor([LAPTOP, ...servers], 5 * 60_000);
		const shown = () => inbox.sources().filter((source) => isServer(source.id));
		expect(shown().map((source) => source.label).sort()).toEqual(servers.map((server) => server.label).sort());
		expect(inbox.sources().every((source) => source.reachable)).toBe(true);
		for (const server of servers) {
			const times = readAt.get(server.id) ?? [];
			const waits = times.slice(1).map((at, index) => at - times[index]);
			expect(Math.max(...waits), server.label).toBeLessThanOrEqual(60_000 + 2_000);
			// Not every time the list lands: once a minute, after the first waits of a refused watch.
			expect(times.length, server.label).toBeLessThanOrEqual(11);
		}
		words = "Merged.";
		await listFor([LAPTOP, ...servers], 62_000);
		const ninthSays = recentList(inbox.sources()).filter((each) => each.source.id === ninth);
		expect(ninthSays.map((each) => each.row.newest.text)).toEqual(["Merged."]);
	});
});
