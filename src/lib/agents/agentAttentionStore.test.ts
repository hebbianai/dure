import { beforeEach, describe, expect, it, vi } from "vitest";
import { isAgentUnread, listedDisplayStates, useAgentAttention } from "./agentAttentionStore";

beforeEach(() => {
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
});

describe("attention store publication", () => {
	it("keeps repeated acknowledgements, input arms, and cleanup silent", () => {
		const store = useAgentAttention.getState();
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [{ agentId: "agent", kind: "done", eventId: "turn-1" }],
			consumedArms: [],
			turns: { agent: { terminalEpoch: "terminal-1", completed: 1 } },
		});
		store.ack("agent");
		store.armCompletion("session");
		const snapshot = useAgentAttention.getState();
		const listener = vi.fn();
		const unsubscribe = useAgentAttention.subscribe(listener);
		try {
			for (let poll = 0; poll < 20; poll += 1) {
				store.ack("agent");
				store.armCompletion("session");
				store.prune(new Set(["session"]), new Set(["agent"]));
			}
			expect(listener).not.toHaveBeenCalled();
			expect(useAgentAttention.getState()).toBe(snapshot);
		} finally {
			unsubscribe();
		}
	});

	it("publishes new attention, acknowledgements, and removed sessions", () => {
		const store = useAgentAttention.getState();
		const listener = vi.fn();
		const unsubscribe = useAgentAttention.subscribe(listener);
		try {
			store.armCompletion("session");
			expect(useAgentAttention.getState().armedCompletions).toEqual({
				session: true,
			});
			store.applyAttentionResolution({
				displayStates: { agent: "waiting" },
				bumps: [{ agentId: "agent", kind: "done", eventId: "turn-1" }],
				consumedArms: ["session"],
				turns: { agent: { terminalEpoch: "terminal-1", completed: 1 } },
			});
			expect(useAgentAttention.getState().armedCompletions).toEqual({});
			expect(useAgentAttention.getState().episodes).toEqual({ agent: 1 });
			// The finish this window watched is unread until the person looks.
			expect(isAgentUnread(useAgentAttention.getState(), "agent")).toBe(true);
			store.ack("agent");
			expect(useAgentAttention.getState().readMarks).toEqual({
				agent: { "terminal-1": 1 },
			});
			expect(isAgentUnread(useAgentAttention.getState(), "agent")).toBe(false);
			store.armCompletion("retired-session");
			store.prune(new Set(), new Set());
			expect(listener).toHaveBeenCalledTimes(5);
			expect(useAgentAttention.getState()).toMatchObject({
				episodes: {},
				turns: {},
				readMarks: {},
				watchedFinishes: {},
				episodeKinds: {},
				episodeIds: {},
				displayStates: {},
				armedCompletions: {},
			});
		} finally {
			unsubscribe();
		}
	});

	it("calls only a result nobody has read unread, never a wait", () => {
		const store = useAgentAttention.getState();
		store.applyAttentionResolution({
			displayStates: { asks: "blocked", done: "waiting" },
			bumps: [
				{ agentId: "asks", kind: "approval" },
				{ agentId: "done", kind: "done" },
			],
			consumedArms: [],
			turns: {
				asks: { terminalEpoch: "terminal-1", completed: 0 },
				done: { terminalEpoch: "terminal-1", completed: 4 },
			},
		});
		const state = useAgentAttention.getState();
		expect(isAgentUnread(state, "asks")).toBe(false);
		expect(isAgentUnread(state, "done")).toBe(true);
		// A finish nobody marked and this window did not watch says nothing.
		store.applyAttentionResolution({
			displayStates: { asks: "blocked", done: "waiting" },
			bumps: [],
			consumedArms: [],
			turns: {
				asks: { terminalEpoch: "terminal-2", completed: 2 },
				done: { terminalEpoch: "terminal-1", completed: 4 },
			},
		});
		expect(isAgentUnread(useAgentAttention.getState(), "asks")).toBe(false);
		// Its backend's mark says the newest one is unread: it is.
		store.setReadMarks(new Map([["asks", { "terminal-2": 1 }]]));
		expect(isAgentUnread(useAgentAttention.getState(), "asks")).toBe(true);
	});

	it("records when episodes and waits were observed, and prunes them with the agent", () => {
		const store = useAgentAttention.getState();
		store.applyAttentionResolution({
			displayStates: { agent: "blocked" },
			bumps: [{ agentId: "agent", kind: "approval", observedAtMs: 1_000 }],
			consumedArms: [],
			waitingSince: { agent: 1_000 },
		});
		expect(useAgentAttention.getState()).toMatchObject({
			episodeAt: { agent: 1_000 },
			waitingSince: { agent: 1_000 },
		});
		const waits = useAgentAttention.getState().waitingSince;
		// A round that does not restate the waits leaves them as they were.
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [{ agentId: "agent", kind: "done", observedAtMs: 5_000 }],
			consumedArms: [],
		});
		expect(useAgentAttention.getState().waitingSince).toBe(waits);
		expect(useAgentAttention.getState().episodeAt).toEqual({ agent: 5_000 });
		// An episode met after an unobserved stretch has no time, not the old one.
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [{ agentId: "agent", kind: "done" }],
			consumedArms: [],
		});
		expect(useAgentAttention.getState().episodeAt).toEqual({});
		store.prune(new Set(), new Set());
		expect(useAgentAttention.getState()).toMatchObject({
			episodeAt: {},
			waitingSince: {},
		});
	});
});

describe("read marks", () => {
	const turns = (terminalEpoch: string, completed: number) => ({
		agent: { terminalEpoch, completed },
	});

	it("an acknowledgement reads the agent's turns through the newest the watcher read", () => {
		const store = useAgentAttention.getState();
		// Nothing counted yet: the acknowledgement reads no turn.
		store.ack("agent");
		expect(useAgentAttention.getState().readMarks).toEqual({});
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [],
			consumedArms: [],
			turns: turns("terminal-1", 3),
		});
		store.ack("agent");
		expect(useAgentAttention.getState().readMarks).toEqual({
			agent: { "terminal-1": 3 },
		});
		// Looking again at the same turn publishes nothing.
		const snapshot = useAgentAttention.getState();
		store.ack("agent");
		expect(useAgentAttention.getState()).toBe(snapshot);
		// A new Host counts from zero: its turns have their own mark.
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [],
			consumedArms: [],
			turns: turns("terminal-2", 1),
		});
		store.ack("agent");
		expect(useAgentAttention.getState().readMarks).toEqual({
			agent: { "terminal-1": 3, "terminal-2": 1 },
		});
	});

	it("reads a new Host's starting result when the count before was read through its end", () => {
		const store = useAgentAttention.getState();
		const resolve = (terminalEpoch: string, completed: number) =>
			store.applyAttentionResolution({
				displayStates: { agent: "waiting" },
				bumps: [],
				consumedArms: [],
				turns: turns(terminalEpoch, completed),
			});
		resolve("terminal-1", 2);
		store.ack("agent");
		resolve("terminal-2", 0);
		expect(useAgentAttention.getState().readMarks).toEqual({
			agent: { "terminal-1": 2, "terminal-2": 0 },
		});
		// A turn the person did not see before the next Host is still unread.
		resolve("terminal-2", 1);
		resolve("terminal-3", 0);
		expect(useAgentAttention.getState().readMarks.agent).not.toHaveProperty(
			"terminal-3",
		);
	});

	it("keeps a result nobody read unread when a new Host takes over", () => {
		const store = useAgentAttention.getState();
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [{ agentId: "agent", kind: "done" }],
			consumedArms: [],
			turns: turns("terminal-1", 2),
		});
		expect(isAgentUnread(useAgentAttention.getState(), "agent")).toBe(true);
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [],
			consumedArms: [],
			turns: turns("terminal-2", 0),
		});
		expect(isAgentUnread(useAgentAttention.getState(), "agent")).toBe(true);
		// Looking at it reads the new Host's starting result.
		store.ack("agent");
		expect(isAgentUnread(useAgentAttention.getState(), "agent")).toBe(false);
	});

	it("takes the backend's marks without lowering any, and knows whose it read", () => {
		const store = useAgentAttention.getState();
		store.applyAttentionResolution({
			displayStates: { agent: "waiting" },
			bumps: [],
			consumedArms: [],
			turns: turns("terminal-1", 5),
		});
		store.ack("agent");
		store.setReadMarks(
			new Map<string, Record<string, number>>([
				["agent", { "terminal-1": 2, "terminal-0": 7 }],
				["quiet", {}],
			]),
		);
		expect(useAgentAttention.getState()).toMatchObject({
			readMarks: { agent: { "terminal-1": 5, "terminal-0": 7 } },
			readMarksKnown: { agent: true, quiet: true },
		});
		const snapshot = useAgentAttention.getState();
		store.setReadMarks(new Map([["agent", { "terminal-1": 4 }]]));
		expect(useAgentAttention.getState()).toBe(snapshot);
		store.forgetReadMarks(["agent", "unknown"]);
		expect(useAgentAttention.getState().readMarksKnown).toEqual({ quiet: true });
		// What this window read stays, for its backend to be told.
		expect(useAgentAttention.getState().readMarks.agent).toEqual({
			"terminal-1": 5,
			"terminal-0": 7,
		});
		store.prune(new Set(), new Set());
		expect(useAgentAttention.getState()).toMatchObject({
			turns: {},
			readMarks: {},
			readMarksKnown: {},
		});
	});
});

describe("listedDisplayStates", () => {
	it("counts a resting agent as idle, or as failed after a failed turn, one that asks its lead first as waiting, an exit as ended only once its backend answered, any other as it is, and is one map while the facts stay", () => {
		useAgentAttention.setState({
			displayStates: { resting: "exited", failed: "exited", ended: "exited", woken: "working", unheard: "exited", busy: "working", asks: "blocked" },
			waitsForLead: { asks: true },
			restingSince: { resting: 5, failed: 5, woken: 5, unseen: 5 },
			restingAfterFailure: { failed: true },
			recoveryUnknown: { unheard: true, busy: true },
		});
		const states = listedDisplayStates(useAgentAttention.getState());
		expect(states).toEqual({ resting: "waiting", failed: "error", ended: "exited", woken: "working", unseen: "waiting", unheard: "unknown", busy: "working", asks: "waiting" });
		expect(listedDisplayStates(useAgentAttention.getState())).toBe(states);
	});

	it("counts a waiting agent queued on a heavy command as working unless resting or recovering (#4860)", () => {
		const wait = { program: "cargo", ahead: 1, sinceMs: 1_700_000_000_000 };
		useAgentAttention.setState({
			displayStates: {
				queued: "waiting",
				recovering: "waiting",
				resting: "exited",
				blocked: "blocked",
			},
			heavyTurnWaits: {
				queued: wait,
				recovering: wait,
				resting: wait,
				blocked: wait,
			},
			recoveryWaits: { recovering: 1_800_000_000_000 },
			restingSince: { resting: 5 },
		});
		const states = listedDisplayStates(useAgentAttention.getState());
		expect(states).toEqual({
			queued: "working",
			recovering: "waiting",
			resting: "waiting",
			blocked: "blocked",
		});
		expect(listedDisplayStates(useAgentAttention.getState())).toBe(states);
	});
});
