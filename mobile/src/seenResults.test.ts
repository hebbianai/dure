import { describe, expect, it } from "vitest";
import {
	type FinishedCard,
	RECENTLY_FINISHED_WINDOW_MS,
} from "./homeProjection";
import { agentOnScreen, createSeenResults } from "./seenResults";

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

const card = (id: string, activityAt: number) =>
	({ key: keyOf(id), view: { activityAt } }) as unknown as FinishedCard;

describe("agentOnScreen", () => {
	it("is the card key of the agent an agent's screen shows", () => {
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

	it("sees a dismissed card's result, or up to now when that is later", () => {
		const seen = createSeenResults(memory(), () => now);
		// A computer a little ahead of the phone dates its turn later than now.
		seen.dismiss(card("ahead", now + 5_000));
		seen.dismiss(card("older", now - 60_000));
		expect([...seen.current()]).toEqual([
			[keyOf("ahead"), now + 5_000],
			[keyOf("older"), now],
		]);
		const before = seen.current();
		seen.dismiss(card("older", now - 60_000));
		expect(seen.current()).toBe(before);
	});

	it("is read again at the next launch, without what the section's window left behind", () => {
		const storage = memory();
		let clock = now - 10_000;
		createSeenResults(storage, () => clock).dismiss(card("old", 0));
		clock = now;
		createSeenResults(storage, () => clock).dismiss(card("new", 0));
		clock = now + RECENTLY_FINISHED_WINDOW_MS - 5_000;
		expect([...createSeenResults(storage, () => clock).current()]).toEqual([
			[keyOf("new"), now],
		]);
	});

	it("forgets it all with the phone, and brings none of it back", () => {
		const storage = memory();
		const seen = createSeenResults(storage, () => now);
		seen.dismiss(card("before", now));
		// Forget this phone clears every key the origin holds.
		storage.items.clear();
		expect([...seen.current()]).toEqual([]);
		seen.dismiss(card("after", now));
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
		seen.dismiss(card("a", now));
		expect(seen.current().get(keyOf("a"))).toBe(now);
		// Writes refused, reads allowed: the run still keeps what it saw.
		const readOnly = { getItem: () => null, setItem: refusing.setItem };
		const held = createSeenResults(readOnly, () => now);
		held.look(agent("a"));
		expect(held.current().get(keyOf("a"))).toBe(now);
	});
});
