import { describe, expect, it } from "vitest";
import type { HubSessions } from "./allSessions";
import {
	type FinishedCard,
	RECENTLY_FINISHED_WINDOW_MS,
} from "./homeProjection";
import type { HubProbeSession } from "./ipc";
import { createSeenResults, resultOnScreen } from "./seenResults";

const now = 1_700_000_000_000;
const keyOf = (id: string) =>
	JSON.stringify(["qa-hub", "this-laptop", "qa", id]);

function listed(id: string, activityAt: number | undefined): HubProbeSession {
	return {
		session_id: id,
		session_name: id,
		workspace_id: "qa",
		session_class: "managed",
		lifecycle: "ready",
		provider_id: "claude",
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: "t",
		capabilities: [],
		ready: true,
		box_id: "this-laptop",
		box_label: "QA Mac",
		presentation: { displayState: "waiting", activityAt },
	};
}

const hubs = (
	sessions: HubProbeSession[],
	reachable = true,
): Record<string, HubSessions> => ({
	"qa-hub": { hubId: "qa-hub", hubLabel: "QA Mac", reachable, sessions },
});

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

const card = (id: string, activityAt: number | undefined) =>
	({ key: keyOf(id), view: { activityAt } }) as unknown as FinishedCard;

describe("resultOnScreen", () => {
	it("is the listed turn of the agent an agent screen shows", () => {
		const listing = hubs([listed("a", now - 1_000), listed("b", now - 2_000)]);
		expect(resultOnScreen(agent("a"), listing)).toEqual({
			key: keyOf("a"),
			turnAt: now - 1_000,
		});
		expect(resultOnScreen(agent("b", "agent-chat"), listing)).toEqual({
			key: keyOf("b"),
			turnAt: now - 2_000,
		});
	});

	it("is nothing on other screens, for a server's session, or for a row with no date", () => {
		const listing = hubs([
			listed("a", now - 1_000),
			listed("undated", undefined),
		]);
		expect(resultOnScreen({ kind: "home" }, listing)).toBeUndefined();
		expect(
			resultOnScreen({ ...agent("a"), kind: "source-control" }, listing),
		).toBeUndefined();
		expect(
			resultOnScreen(
				{
					kind: "terminal",
					source: { kind: "ssh", id: "qa-hub" },
					session: agent("a").session,
				},
				listing,
			),
		).toBeUndefined();
		expect(resultOnScreen(agent("undated"), listing)).toBeUndefined();
		expect(resultOnScreen(agent("missing"), listing)).toBeUndefined();
		// A computer that does not answer now vouches for no turn.
		expect(
			resultOnScreen(agent("a"), hubs([listed("a", now)], false)),
		).toBeUndefined();
	});
});

describe("createSeenResults", () => {
	it("keeps the turn the person looked at or dismissed, and only a later one", () => {
		const storage = memory();
		const seen = createSeenResults(storage, () => now);
		seen.look(agent("a"), hubs([listed("a", now - 5_000)]));
		seen.dismiss(card("b", now - 3_000));
		expect([...seen.current()]).toEqual([
			[keyOf("a"), now - 5_000],
			[keyOf("b"), now - 3_000],
		]);
		const before = seen.current();
		// The same turn again, or an older one, changes nothing.
		seen.look(agent("a"), hubs([listed("a", now - 6_000)]));
		seen.dismiss(card("b", now - 3_000));
		expect(seen.current()).toBe(before);
		// A later turn the person sees too.
		seen.look(agent("a"), hubs([listed("a", now - 1_000)]));
		expect(seen.current().get(keyOf("a"))).toBe(now - 1_000);
		// Nothing to name an undated card by.
		seen.dismiss(card("c", undefined));
		expect(seen.current().has(keyOf("c"))).toBe(false);
	});

	it("is read again at the next launch, without what the section's window left behind", () => {
		const storage = memory();
		let clock = now;
		const first = createSeenResults(storage, () => clock);
		first.dismiss(card("old", now - 10_000));
		first.dismiss(card("new", now - 1_000));
		clock = now + RECENTLY_FINISHED_WINDOW_MS - 5_000;
		const next = createSeenResults(storage, () => clock);
		expect([...next.current()]).toEqual([[keyOf("new"), now - 1_000]]);
		// A turn already out of the window is not worth keeping.
		next.dismiss(card("stale", now - 20_000));
		expect(next.current().has(keyOf("stale"))).toBe(false);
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
	});
});
