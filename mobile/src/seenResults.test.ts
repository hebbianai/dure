import { describe, expect, it, vi } from "vitest";
import {
	agentOnScreen,
	createSeenResults,
	SEEN_WINDOW_MS,
	SHOWN_SETTLE_MS,
} from "./seenResults";

const now = 1_700_000_000_000;
const keyOf = (id: string) =>
	JSON.stringify(["qa-hub", "this-laptop", "qa", id]);

const hub = {
	kind: "hub",
	id: "qa-hub",
	label: "QA Mac",
	boxId: "this-laptop",
};
const agent = (id: string, kind = "terminal") => ({
	kind,
	source: hub,
	session: { session_id: id, workspace_id: "qa" },
});
const home = { kind: "home" };

/** A page whose visibility a test sets, telling its listeners as a document would. */
function fakePage() {
	const listeners = new Set<() => void>();
	const page = {
		visibilityState: "visible" as DocumentVisibilityState,
		addEventListener: (_type: string, listener: () => void) =>
			void listeners.add(listener),
		removeEventListener: (_type: string, listener: () => void) =>
			void listeners.delete(listener),
		set(state: DocumentVisibilityState) {
			page.visibilityState = state;
			for (const listener of listeners) listener();
		},
	};
	return page as typeof page &
		Pick<Document, "addEventListener" | "removeEventListener">;
}

/** A storage that keeps what it is given, as localStorage would. */
function memory(initial?: string) {
	const items = new Map<string, string>(
		initial === undefined ? [] : [["dure.homeSeenResults.v1", initial]],
	);
	return {
		items,
		getItem: (key: string) => items.get(key) ?? null,
		setItem: (key: string, value: string) => void items.set(key, value),
	};
}

describe("agentOnScreen", () => {
	it("is the key of the agent an agent's screen shows", () => {
		expect(agentOnScreen(agent("a"))).toBe(keyOf("a"));
		expect(agentOnScreen(agent("b", "agent-chat"))).toBe(keyOf("b"));
	});

	it("is nothing on other screens or for a server's session", () => {
		expect(agentOnScreen(home)).toBeUndefined();
		expect(
			agentOnScreen({ ...agent("a"), kind: "source-control" }),
		).toBeUndefined();
		expect(
			agentOnScreen({
				kind: "terminal",
				source: { kind: "ssh", id: "qa-hub" },
				session: agent("a").session,
			}),
		).toBeUndefined();
	});
});

describe("createSeenResults", () => {
	it("sees an agent's results up to now while its screen is up, and up to when the person leaves", () => {
		let clock = now;
		const seen = createSeenResults(memory(), () => clock);
		seen.look(agent("a"));
		expect(seen.current().get(keyOf("a"))).toBe(now);
		// A result that lands while the person watches is seen when they leave,
		// though no catalog came in meanwhile.
		clock = now + 30_000;
		seen.look(home);
		expect(seen.current().get(keyOf("a"))).toBe(now + 30_000);
		// Away from it, nothing more is seen.
		clock = now + 60_000;
		seen.look(home);
		expect(seen.current().get(keyOf("a"))).toBe(now + 30_000);
		// From one agent straight to another.
		seen.look(agent("a", "agent-chat"));
		clock = now + 90_000;
		seen.look(agent("b"));
		expect(seen.current().get(keyOf("a"))).toBe(now + 90_000);
		expect(seen.current().get(keyOf("b"))).toBe(now + 90_000);
	});

	it("is read again at the next launch, without what is older than a day", () => {
		const storage = memory();
		createSeenResults(storage, () => now - 10_000).look(agent("old"));
		createSeenResults(storage, () => now).look(agent("new"));
		const later = now + SEEN_WINDOW_MS - 5_000;
		expect([...createSeenResults(storage, () => later).current()]).toEqual([
			[keyOf("new"), now],
		]);
	});

	it("sees nothing while the app is hidden, nor on a screen it only passes through on showing", () => {
		let clock = now;
		const page = fakePage();
		const seen = createSeenResults(memory(), () => clock, page);
		seen.look(agent("a"));
		clock = now + 10_000;
		page.set("hidden");
		expect(seen.current().get(keyOf("a"))).toBe(now + 10_000);
		// The agent finishes while the phone is locked; a screen write meanwhile sees nothing.
		clock = now + 300_000;
		seen.look(agent("a"));
		expect(seen.current().get(keyOf("a"))).toBe(now + 10_000);
		// An alert brings the app back and goes straight to another agent.
		clock = now + 600_000;
		page.set("visible");
		clock += SHOWN_SETTLE_MS / 4;
		seen.look(agent("b"));
		expect(seen.current().get(keyOf("a"))).toBe(now + 10_000);
		expect(seen.current().get(keyOf("b"))).toBe(clock);
	});

	it("leaves the agent on screen as soon as another one starts opening, however long that takes", () => {
		let clock = now;
		const page = fakePage();
		const seen = createSeenResults(memory(), () => clock, page);
		seen.look(agent("a"));
		page.set("hidden");
		clock = now + 600_000;
		page.set("visible");
		// An alert opens B; its terminal takes a while to attach.
		clock += SHOWN_SETTLE_MS / 4;
		seen.look(agent("a"), "b");
		clock += SHOWN_SETTLE_MS * 2;
		seen.look(agent("b"), "b");
		expect(seen.current().get(keyOf("a"))).toBe(now);
		expect(seen.current().get(keyOf("b"))).toBe(clock);
		// Reconnecting the agent on screen is no leaving.
		clock += SHOWN_SETTLE_MS;
		seen.look(agent("b"), "b");
		expect(seen.current().get(keyOf("b"))).toBe(clock);
	});

	it("sees what landed while hidden once the screen stays up after the app shows", () => {
		let clock = now;
		const page = fakePage();
		const seen = createSeenResults(memory(), () => clock, page);
		seen.look(agent("a"));
		page.set("hidden");
		clock = now + 600_000;
		page.set("visible");
		clock += SHOWN_SETTLE_MS;
		seen.look(home);
		expect(seen.current().get(keyOf("a"))).toBe(clock);
	});

	it("stops following the page once disposed", () => {
		let clock = now;
		const page = fakePage();
		const seen = createSeenResults(memory(), () => clock, page);
		seen.look(agent("a"));
		seen.dispose();
		clock = now + 10_000;
		page.set("hidden");
		expect(seen.current().get(keyOf("a"))).toBe(now);
	});

	it("forgets it all with the phone, and brings none of it back", () => {
		const storage = memory();
		const seen = createSeenResults(storage, () => now);
		seen.look(agent("before"));
		seen.look(home);
		// Forget this phone clears every key the origin holds.
		storage.items.clear();
		expect([...seen.current()]).toEqual([]);
		seen.look(agent("after"));
		expect([...seen.current()]).toEqual([[keyOf("after"), now]]);
		expect(storage.items.get("dure.homeSeenResults.v1")).toBe(
			JSON.stringify([[keyOf("after"), now]]),
		);
	});

	it("reads past what is malformed, and holds for the run when storage refuses", () => {
		const kept = createSeenResults(
			memory(
				JSON.stringify([
					[keyOf("a"), now],
					["bad"],
					[keyOf("b"), "soon"],
					7,
					[3, now],
				]),
			),
			() => now,
		);
		expect([...kept.current()]).toEqual([[keyOf("a"), now]]);
		expect([
			...createSeenResults(memory("{not json"), () => now).current(),
		]).toEqual([]);
		expect([
			...createSeenResults(memory(JSON.stringify({})), () => now).current(),
		]).toEqual([]);

		const refusing = {
			getItem: () => {
				throw new Error("blocked");
			},
			setItem: () => {
				throw new Error("blocked");
			},
		};
		const seen = createSeenResults(refusing, () => now);
		seen.look(agent("a"));
		expect(seen.current().get(keyOf("a"))).toBe(now);
		// Writes refused, reads allowed: the run still keeps what it saw.
		const readOnly = { getItem: () => null, setItem: refusing.setItem };
		const held = createSeenResults(readOnly, () => now);
		held.look(agent("a"));
		expect(held.current().get(keyOf("a"))).toBe(now);
	});
});

describe("telling the computer what was seen", () => {
	it("names each agent whose results the person saw", () => {
		const heard: string[] = [];
		let clock = now;
		const seen = createSeenResults(memory(), () => clock, fakePage(), (key) =>
			heard.push(key),
		);
		seen.look(agent("a"));
		seen.look(agent("b"));
		seen.look(home);
		clock += 1_000;
		seen.look(home);
		expect(heard).toEqual([keyOf("a"), keyOf("a"), keyOf("b"), keyOf("b")]);
		seen.dispose();
	});

	it("looks once when SHOWN_SETTLE_MS ends after returning to an open agent screen, and cancels on hide or dispose", () => {
		vi.useFakeTimers();
		vi.setSystemTime(now);
		const heard: string[] = [];
		const page = fakePage();
		const seen = createSeenResults(memory(), Date.now, page, (key) =>
			heard.push(key),
		);
		try {
			seen.look(agent("a"));
			vi.advanceTimersByTime(10_000);
			page.set("hidden");
			heard.length = 0;

			// Returning with agent A already up: nothing fires inside SHOWN_SETTLE_MS,
			// then one look fires when the settle window ends even with no new list.
			vi.advanceTimersByTime(60_000);
			page.set("visible");
			vi.advanceTimersByTime(SHOWN_SETTLE_MS - 1);
			expect(heard).toEqual([]);
			expect(seen.current().get(keyOf("a"))).toBe(now + 10_000);

			vi.advanceTimersByTime(1);
			expect(heard).toEqual([keyOf("a")]);
			expect(seen.current().get(keyOf("a"))).toBe(Date.now());

			// Hiding inside SHOWN_SETTLE_MS cancels the timer and marks nothing.
			vi.advanceTimersByTime(5_000);
			page.set("hidden");
			const hiddenAt = Date.now();
			heard.length = 0;
			vi.advanceTimersByTime(60_000);
			page.set("visible");
			vi.advanceTimersByTime(SHOWN_SETTLE_MS / 2);
			page.set("hidden");
			vi.advanceTimersByTime(SHOWN_SETTLE_MS * 2);
			expect(heard).toEqual([]);
			expect(seen.current().get(keyOf("a"))).toBe(hiddenAt);

			// Disposing inside SHOWN_SETTLE_MS also cancels the timer.
			vi.advanceTimersByTime(60_000);
			page.set("visible");
			vi.advanceTimersByTime(SHOWN_SETTLE_MS / 2);
			seen.dispose();
			vi.advanceTimersByTime(SHOWN_SETTLE_MS * 2);
			expect(heard).toEqual([]);
			expect(seen.current().get(keyOf("a"))).toBe(hiddenAt);
		} finally {
			seen.dispose();
			vi.useRealTimers();
		}
	});
});
