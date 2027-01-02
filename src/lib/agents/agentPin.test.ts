import { describe, expect, it } from "vitest";
import {
	agentPinKey,
	agentPinKeyOf,
	isAgentPinKey,
	isAgentPinned,
	pinKeyOfPane,
	pinnedAgentKeys,
	pinnedAgents,
	withAgentPinCarried,
	withAgentPanePinsMoved,
	withAgentPinPlaced,
	withAgentPinned,
	withAgentPinsOrdered,
	withAgentPinsOnPanes,
	withoutPinsOfAgents,
} from "@/lib/agents/agentPin";
import { panePinKey } from "@/lib/workspace/pane/panePin";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const local = agentFixture({ id: "a", runtimeBinding: managedBindingFixture() });
const remote = agentFixture({
	id: "b",
	runtimeBinding: { ...managedBindingFixture(), backendProfileId: "office" },
});
const unmanaged = agentFixture({ id: "c" });

function layout(panes: Record<string, { component: string; params?: unknown }>) {
	return {
		panels: Object.fromEntries(
			Object.entries(panes).map(([id, pane]) => [
				id,
				{ id, contentComponent: pane.component, params: pane.params },
			]),
		),
	};
}

const agentPane = (agentId: string) => ({
	component: "agent",
	params: { agentRef: { agentId } },
});

describe("an agent's pin", () => {
	it("is kept under the backend that runs the agent and its id there", () => {
		expect(agentPinKeyOf(local)).toBe(agentPinKey("local", "a"));
		expect(agentPinKeyOf(remote)).toBe(agentPinKey("office", "b"));
		// An agent no backend runs is keyed as the local one's.
		expect(agentPinKeyOf(unmanaged)).toBe(agentPinKey("local", "c"));
		// The same id on two backends is two agents.
		expect(agentPinKey("local", "a")).not.toBe(agentPinKey("office", "a"));
	});

	it("is not read from a pane's pin, in a Space or outside one", () => {
		expect(
			pinnedAgents({
				[panePinKey("desk-1", "agent:a")]: true,
				[panePinKey(undefined, "agent:a")]: true,
			}),
		).toEqual([]);
	});

	it("pins and unpins, and an unpinned agent leaves no entry", () => {
		const pinned = withAgentPinned({}, "local", "a", true);
		expect(isAgentPinned(pinned, "local", "a")).toBe(true);
		expect(isAgentPinned(pinned, "office", "a")).toBe(false);
		expect(withAgentPinned(pinned, "local", "a", false)).toEqual({});
		expect(withAgentPinned({}, "local", "a", false)).toEqual({});
	});

	it("lists the pinned agents in the order they were pinned, among pane pins", () => {
		let pinned: Record<string, boolean> = { [panePinKey("desk", "term:1")]: true };
		pinned = withAgentPinned(pinned, "office", "b", true);
		pinned = withAgentPinned(pinned, "local", "a", true);
		expect(pinnedAgents(pinned)).toEqual([
			{ profile: "office", agentId: "b" },
			{ profile: "local", agentId: "a" },
		]);
		// Pinned again, it goes to the end.
		expect(pinnedAgents(withAgentPinned(pinned, "office", "b", true))).toEqual([
			{ profile: "local", agentId: "a" },
			{ profile: "office", agentId: "b" },
		]);
	});

	it("reads only entries that are on and name one agent", () => {
		expect(
			pinnedAgents({
				[agentPinKey("local", "a")]: false,
				"@agent:local": true,
				"@agent:local\na\nmore": true,
			}),
		).toEqual([]);
	});
});

describe("an agent that another backend runs now", () => {
	const before = agentFixture({ id: "a", runtimeBinding: managedBindingFixture() });
	const after = {
		...before,
		runtimeBinding: { ...managedBindingFixture(), backendProfileId: "office" },
	};

	it("keeps its pin, in the place it had", () => {
		const pinned = {
			[agentPinKey("local", "z")]: true,
			[agentPinKey("local", "a")]: true,
			[panePinKey("desk-1", "term:1")]: true,
		};
		expect(Object.keys(withAgentPinCarried(pinned, before, after))).toEqual([
			agentPinKey("local", "z"),
			agentPinKey("office", "a"),
			panePinKey("desk-1", "term:1"),
		]);
	});

	it("changes nothing for an agent that is not pinned or stays on its backend", () => {
		const others = { [agentPinKey("local", "z")]: true };
		expect(withAgentPinCarried(others, before, after)).toBe(others);
		const pinned = { [agentPinKey("local", "a")]: true };
		expect(withAgentPinCarried(pinned, before, { ...before, name: "renamed" })).toBe(pinned);
	});
});

describe("the pin of a pane", () => {
	it("is the agent's while the pane shows one of the app's agents", () => {
		expect(pinKeyOfPane("desk", "agent:a", local)).toBe(agentPinKey("local", "a"));
		expect(pinKeyOfPane("desk", "term:1", undefined)).toBe(panePinKey("desk", "term:1"));
	});

	it("reads as pinned on every pane that shows a pinned agent", () => {
		const pinned = { [agentPinKey("local", "a")]: true };
		const panes = [
			{ desktopId: "one", key: "agent:a", agentId: "a" },
			{ desktopId: "two", key: "slot", agentId: "a" },
			{ desktopId: "one", key: "agent:b", agentId: "b" },
			{ desktopId: "one", key: "term:1" },
		];
		expect(withAgentPinsOnPanes(pinned, panes, [local, remote])).toEqual({
			...pinned,
			[panePinKey("one", "agent:a")]: true,
			[panePinKey("two", "slot")]: true,
		});
	});

	it("leaves the record as it is when no pane shows a pinned agent", () => {
		const pinned = { [panePinKey("one", "term:1")]: true };
		expect(
			withAgentPinsOnPanes(pinned, [{ desktopId: "one", key: "agent:a", agentId: "a" }], [local]),
		).toBe(pinned);
	});

	it("does not read a pin of the pane's own once the pane shows an agent", () => {
		const panes = [{ desktopId: "one", key: "slot", agentId: "a" }];
		const pinned = { [panePinKey("one", "slot")]: true };
		expect(withAgentPinsOnPanes(pinned, panes, [local])).toEqual({});
		// An agent the app doesn't have: the pane's pin is still its own.
		expect(withAgentPinsOnPanes(pinned, panes, [])).toBe(pinned);
	});
});

describe("the move of a pane's pin to its agent", () => {
	const layouts = {
		one: layout({
			"agent:a": agentPane("a"),
			slot: agentPane("b"),
			"term:1": { component: "terminal" },
			"agent:gone": agentPane("gone"),
		}),
	};

	it("moves the pin of a pane that shows one of the app's agents, and only that", () => {
		const moved = withAgentPanePinsMoved(
			{
				[panePinKey("one", "agent:a")]: true,
				[panePinKey("one", "slot")]: true,
				[panePinKey("one", "term:1")]: true,
				// Its agent is not one of the app's: the pin stays the pane's.
				[panePinKey("one", "agent:gone")]: true,
			},
			layouts,
			[local, remote],
		);
		expect(moved).toEqual({
			[panePinKey("one", "term:1")]: true,
			[panePinKey("one", "agent:gone")]: true,
			[agentPinKey("local", "a")]: true,
			[agentPinKey("office", "b")]: true,
		});
	});

	it("changes nothing the second time", () => {
		const once = withAgentPanePinsMoved(
			{ [panePinKey("one", "agent:a")]: true },
			layouts,
			[local],
		);
		expect(withAgentPanePinsMoved(once, layouts, [local])).toBe(once);
	});

	it("keeps an agent pinned once when two of its panes were", () => {
		const two = { one: layout({ "agent:a": agentPane("a") }), two: layout({ slot: agentPane("a") }) };
		expect(
			withAgentPanePinsMoved(
				{ [panePinKey("one", "agent:a")]: true, [panePinKey("two", "slot")]: true },
				two,
				[local],
			),
		).toEqual({ [agentPinKey("local", "a")]: true });
	});
});

describe("removing agents", () => {
	it("removes their pins on every backend and nothing else", () => {
		const pinned = {
			[agentPinKey("local", "a")]: true,
			[agentPinKey("office", "a")]: true,
			[agentPinKey("office", "b")]: true,
			[panePinKey("one", "term:1")]: true,
		};
		expect(withoutPinsOfAgents(pinned, new Set(["a"]))).toEqual({
			[agentPinKey("office", "b")]: true,
			[panePinKey("one", "term:1")]: true,
		});
		expect(withoutPinsOfAgents(pinned, new Set(["z"]))).toBe(pinned);
	});
});

describe("reordering and placing agent pins (#5685)", () => {
	it("moves a pinned agent before or after another while keeping pane pins and hidden/offline pins in place", () => {
		const initial = {
			[panePinKey("desk-1", "term:1")]: true,
			[agentPinKey("local", "w")]: true, // offline before A
			[agentPinKey("local", "a")]: true,
			[agentPinKey("offline", "x")]: true, // offline between A and B
			[agentPinKey("local", "b")]: true,
			[agentPinKey("local", "y")]: true, // filtered between B and C
			[agentPinKey("local", "c")]: true,
			[agentPinKey("local", "z")]: true, // truncated after C
		};

		// Move C before A: W stays before C, X stays between A and B, Y after B, Z last.
		const cBeforeA = withAgentPinPlaced(initial, "local", "c", {
			profile: "local",
			agentId: "a",
			position: "before",
		});
		expect(pinnedAgents(cBeforeA).map(({ agentId }) => agentId)).toEqual([
			"w",
			"c",
			"a",
			"x",
			"b",
			"y",
			"z",
		]);
		expect(cBeforeA[panePinKey("desk-1", "term:1")]).toBe(true);

		// Move A after B: W stays first, X stays before B, Y stays before C, Z last.
		const aAfterB = withAgentPinPlaced(initial, "local", "a", {
			profile: "local",
			agentId: "b",
			position: "after",
		});
		expect(pinnedAgents(aAfterB).map(({ agentId }) => agentId)).toEqual([
			"w",
			"x",
			"b",
			"a",
			"y",
			"c",
			"z",
		]);
	});

	it("pins an unpinned agent directly at the chosen position", () => {
		const initial = {
			[agentPinKey("local", "a")]: true,
			[agentPinKey("local", "b")]: true,
		};
		const atTop = withAgentPinPlaced(initial, "local", "u", {
			profile: "local",
			agentId: "a",
			position: "before",
		});
		expect(pinnedAgents(atTop).map(({ agentId }) => agentId)).toEqual(["u", "a", "b"]);

		const inMiddle = withAgentPinPlaced(initial, "local", "u", {
			profile: "local",
			agentId: "b",
			position: "before",
		});
		expect(pinnedAgents(inMiddle).map(({ agentId }) => agentId)).toEqual(["a", "u", "b"]);

		const atEnd = withAgentPinPlaced(initial, "local", "u", {
			profile: "local",
			agentId: "b",
			position: "after",
		});
		expect(pinnedAgents(atEnd).map(({ agentId }) => agentId)).toEqual(["a", "b", "u"]);
	});

	it("returns the same reference for no-op placements and appends unpinned agents if the target vanished", () => {
		const initial = {
			[agentPinKey("local", "a")]: true,
			[agentPinKey("local", "b")]: true,
		};
		expect(
			withAgentPinPlaced(initial, "local", "a", {
				profile: "local",
				agentId: "a",
				position: "before",
			}),
		).toBe(initial);
		expect(
			withAgentPinPlaced(initial, "local", "a", {
				profile: "local",
				agentId: "b",
				position: "before",
			}),
		).toBe(initial);
		expect(
			withAgentPinPlaced(initial, "local", "a", {
				profile: "local",
				agentId: "missing",
				position: "before",
			}),
		).toBe(initial);
		const appended = withAgentPinPlaced(initial, "local", "u", {
			profile: "local",
			agentId: "missing",
			position: "before",
		});
		expect(pinnedAgents(appended).map(({ agentId }) => agentId)).toEqual(["a", "b", "u"]);
	});

	it("orders only surviving agent pins in place while keeping pane pins in their slots", () => {
		const pane = panePinKey("desk-1", "term:1");
		const pane2 = panePinKey("desk-1", "term:2");
		const a = agentPinKey("local", "a");
		const b = agentPinKey("local", "b");
		const c = agentPinKey("local", "c");
		const gone = agentPinKey("local", "gone");

		expect(isAgentPinKey(a)).toBe(true);
		expect(isAgentPinKey(pane)).toBe(false);
		const pins = { [a]: true, [pane]: true, [b]: true, [pane2]: true, [c]: true };
		expect(pinnedAgentKeys(pins)).toEqual([a, b, c]);

		// Already matching order returns the exact same reference (no churn).
		expect(withAgentPinsOrdered(pins, [a, b, c])).toBe(pins);

		// Pane pins stay in their slots while agent-pin slots take the new order.
		const ordered = withAgentPinsOrdered(pins, [c, gone, a]);
		expect(Object.keys(ordered)).toEqual([c, pane, a, pane2, b]);
		expect(ordered[gone]).toBeUndefined();

		// Placing A before B when only a pane pin sits between them is a no-op.
		expect(
			withAgentPinPlaced(pins, "local", "a", {
				profile: "local",
				agentId: "b",
				position: "before",
			}),
		).toBe(pins);
	});
});
