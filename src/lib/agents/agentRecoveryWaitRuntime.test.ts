import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
	RecoveryHold,
	RecoveryWait,
	RecoveryWaits,
	SignedOutSwitch,
} from "@/lib/agents/accountRecoveryContract";
import type { AgentRecoveryFacts } from "@/lib/agents/agentAttentionStore";
import {
	endedOnError,
	type AgentRecoveryWaitRuntimeDependencies,
	type BackendAgentLists,
	type BackendRecoveryReport,
	installAgentRecoveryWaitRuntime,
	mergeRecoveryWaits,
	RECOVERY_FAILED_READS_KEPT,
	RECOVERY_WAIT_REFRESH_MS,
	recoveryWaitProfiles,
	refreshAgentRecovery,
} from "@/lib/agents/agentRecoveryWaitRuntime";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

const project: Project = {
	id: "project-1",
	name: "Project",
	path: "/workspace",
	kind: "local",
	isRepo: true,
};

function terminal(id: string, backendProfileId?: string): Agent {
	return managedAgentFixture({
		id,
		provider: "claude",
		projectId: project.id,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			...(backendProfileId ? { backendProfileId } : {}),
		}),
	});
}

function chat(id: string, backendProfileId: string): Agent {
	return {
		...terminal(id),
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
			interactionSessionId: `interaction-${id}`,
		},
	};
}

function wait(agentId: string, resumeAtMs: number): RecoveryWait {
	return { agentId, attemptId: `recovery-${agentId}`, resumeAtMs };
}

function move(agentId: string): SignedOutSwitch {
	return { agentId, terminalEpoch: `terminal-${agentId}` };
}

function lists(
	waits: RecoveryWait[],
	signedOutSwitches: SignedOutSwitch[] = [],
): RecoveryWaits {
	return { waits, signedOutSwitches };
}

function report(
	reported: RecoveryWaits & Pick<BackendAgentLists, "resting" | "heavyTurnWaits">,
	covers: readonly string[],
): BackendRecoveryReport {
	return { lists: reported, covers: new Map(covers.map((id) => [id, undefined])), failures: 0 };
}

function last<T>(values: readonly T[]): T | undefined {
	return values[values.length - 1];
}

async function settle(): Promise<void> {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
}

afterEach(() => {
	vi.useRealTimers();
});

describe("recovery waits", () => {
	it("reads each backend that owns an Agent recovery can continue, once", () => {
		const state = {
			agents: [
				terminal("a"),
				terminal("b"),
				chat("c", "team"),
				// A provider without backend runtimes has no route to read.
				{ ...terminal("d"), provider: "gemini" as const },
			],
			projects: [project],
		};
		expect(recoveryWaitProfiles(state)).toEqual(["local", "team"]);
	});

	it("takes a wait or a sign-out move only from the backend that owns its Agent", () => {
		const state = {
			agents: [terminal("a"), terminal("b", "team"), chat("c", "team")],
			projects: [project],
		};
		expect(
			mergeRecoveryWaits(
				state,
				new Map([
					[
						"local",
						report(
							lists([wait("a", 10), wait("c", 20)], [move("a"), move("b")]),
							["a"],
						),
					],
					[
						"team",
						report(
							{
								...lists([wait("c", 30), wait("unknown", 40)], [move("b")]),
								// Another backend's rest never speaks for its Agent.
								resting: { since: { a: 5, b: 7 }, afterFailure: { a: true, b: true } },
							},
							["b", "c"],
						),
					],
				]),
			),
		).toEqual({
			waits: { a: 10, c: 30 },
			limitRecovery: { a: { local: 10 }, b: { team: null }, c: { team: 30 } },
			restingSince: { b: 7 },
			restingAfterFailure: { b: true },
			signedOutSwitches: { a: move("a"), b: move("b") },
			unknown: {},
		});
	});

	it("says why a waiting Agent stays, only from its backend and only while it waits", () => {
		const state = {
			agents: [terminal("a"), terminal("b", "team"), chat("c", "team")],
			projects: [project],
		};
		const held = (agentId: string, reason: RecoveryHold) => ({
			agentId,
			held: reason,
		});
		expect(
			mergeRecoveryWaits(
				state,
				new Map([
					[
						"local",
						report(
							{
								...lists([wait("a", 10)]),
								// Another backend's hold never speaks for its Agent.
								held: [held("a", "pinned"), held("c", "pinned")],
							},
							["a"],
						),
					],
					[
						"team",
						report(
							{
								...lists([wait("c", 30)]),
								// A hold without a wait says nothing a row shows.
								held: [held("b", "pinned"), held("c", "other_organization")],
							},
							["b", "c"],
						),
					],
				]),
			),
		).toEqual({
			waits: { a: 10, c: 30 },
			limitRecovery: { a: { local: 10 }, b: { team: null }, c: { team: 30 } },
			signedOutSwitches: {},
			unknown: {},
			held: { a: "pinned", c: "other_organization" },
		});
	});

	it("says that a move waits for unsent text, which is no wait of the Agent's (#2857)", () => {
		const facts = mergeRecoveryWaits(
			{ agents: [terminal("a")], projects: [project] },
			new Map([
				["local", report({ ...lists([]), held: [{ agentId: "a", held: "unsent_text" }] }, ["a"])],
			]),
		);
		expect(facts.movesHeldForText).toEqual({ a: true });
		expect(facts.held).toBeUndefined();
	});

	it("knows each Agent's pin only from a backend that lists them", () => {
		const state = {
			agents: [terminal("a"), terminal("b"), chat("c", "team")],
			projects: [project],
		};
		expect(
			mergeRecoveryWaits(
				state,
				new Map([
					[
						"local",
						// Another backend's pin never speaks for its Agent. A
						// backend that predates `kept` keeps only its pins.
						report({ ...lists([]), pinned: ["a", "c"] }, ["a", "b"]),
					],
					// A backend that predates the list says nothing either way.
					["team", report(lists([]), ["c"])],
				]),
			),
		).toEqual({
			waits: {},
			limitRecovery: { a: { local: null }, b: { local: null }, c: { team: null } },
			signedOutSwitches: {},
			unknown: {},
			kept: { a: true, b: false },
		});
	});

	it("keeps an Agent on an account not on the recovery list as its backend lists it", () => {
		const state = {
			agents: [terminal("a"), terminal("b")],
			projects: [project],
		};
		expect(
			mergeRecoveryWaits(
				state,
				new Map([
					[
						"local",
						report({ ...lists([]), pinned: ["a"], kept: ["a", "b"] }, ["a", "b"]),
					],
				]),
			),
		).toMatchObject({ kept: { a: true, b: true } });
	});

	it("shows an Antigravity Agent its limit, and no account to keep it on", () => {
		const agy = { ...terminal("agy"), provider: "antigravity" as const };
		const limit = {
			agentId: "agy",
			terminalEpoch: "terminal-agy",
			attentionId: "attention-1",
			resetsAtMs: 70,
		};
		const facts = mergeRecoveryWaits(
			{ agents: [agy, terminal("a")], projects: [project] },
			new Map([
				[
					"local",
					report({ ...lists([]), kept: [], limitsReached: [limit] }, ["agy", "a"]),
				],
			]),
		);
		expect(facts.limitsReached).toEqual({ agy: limit });
		// Recovery never moves it, so there is nothing to turn on or off.
		expect(facts.kept).toEqual({ a: false });
	});

	it("says when a limit nothing continues resets, only from the Agent's own backend", () => {
		const state = {
			agents: [terminal("a"), terminal("b", "team")],
			projects: [project],
		};
		const limit = (agentId: string, resetsAtMs: number) => ({
			agentId,
			terminalEpoch: `terminal-${agentId}`,
			attentionId: "attention-1",
			resetsAtMs,
		});
		expect(
			mergeRecoveryWaits(
				state,
				new Map([
					[
						"local",
						report(
							// Another backend's limit never speaks for its Agent.
							{ ...lists([]), limitsReached: [limit("a", 50), limit("b", 60)] },
							["a"],
						),
					],
					// A backend that predates the list reports none.
					["team", report(lists([]), ["b"])],
				]),
			),
		).toEqual({
			waits: {},
			limitRecovery: { a: { local: null }, b: { team: null } },
			signedOutSwitches: {},
			unknown: {},
			limitsReached: { a: limit("a", 50) },
		});
	});

	it.each([
		["chatLimitsReached", "chatLimits"],
		["waitedLimits", "waitedLimits"],
	] as const)("keeps %s apart, only from the Agent's own backend", (list, fact) => {
		const limit = (agentId: string, resetsAtMs: number) => ({
			agentId,
			terminalEpoch: `timeline-${agentId}`,
			attentionId: "failed-1",
			resetsAtMs,
		});
		const state = { agents: [chat("a", "local"), chat("b", "team")], projects: [project] };
		const listed = [limit("a", 50), limit("b", 60)];
		const reports = new Map([
			["local", report({ ...lists([]), [list]: listed }, ["a"])],
			["team", report(lists([]), ["b"])],
		]);
		const facts = mergeRecoveryWaits(state, reports);
		// With the failure it is of, which alone may say its time (#4740).
		expect(facts[fact]).toEqual({ a: limit("a", 50) });
		expect(facts).not.toHaveProperty("limitsReached");
	});

	it("says which wait follows a passing fault, and which error is over (#4529)", () => {
		const fault = { agentId: "a", attemptId: "attempt-1", cause: "overloaded" as const };
		const over = { agentId: "b", terminalEpoch: "terminal-b", attentionId: "cut-1", outcome: "lasts" as const };
		const state = {
			agents: [terminal("a"), terminal("b"), chat("d", "local"), terminal("c", "team")],
			projects: [project],
		};
		const facts = mergeRecoveryWaits(
			state,
			new Map([
				[
					"local",
					report(
						{
							...lists([]),
							waits: [{ agentId: "a", attemptId: "attempt-1", resumeAtMs: 9 }],
							faults: [fault],
							faultsOver: [over],
							faultProviders: ["claude"],
						},
						["a", "b", "d"],
					),
				],
				// This backend goes on after no fault.
				["team", report(lists([]), ["c"])],
			]),
		);
		expect(facts).toMatchObject({ waits: { a: 9 }, faults: { a: fault } });
		// Chat Agents settle passing faults in their own backend activity stream,
		// so terminal `faultProviders` never holds a Chat Agent's `provider_error`.
		expect(facts.faultsOver).toEqual({ a: null, b: over });
	});

	it("names the other provider a wait ends at, for that wait alone (#2857)", () => {
		const waits = ["a", "b", "c"].map((agentId) => ({ agentId, attemptId: `attempt-${agentId}`, resumeAtMs: 9 }));
		const facts = mergeRecoveryWaits(
			{ agents: [terminal("a"), terminal("b"), terminal("c")], projects: [project] },
			new Map([
				[
					"local",
					report(
						{
							...lists([]),
							waits,
							resumeOn: [
								{ agentId: "a", attemptId: "attempt-a", providerId: "codex" },
								{ agentId: "b", attemptId: "attempt-older", providerId: "codex" },
								{ agentId: "c", attemptId: "attempt-c", providerId: "not-a-provider" },
							],
						},
						["a", "b", "c"],
					),
				],
			]),
		);
		expect(facts.resumesOn).toEqual({ a: "codex" });
	});

	it("knows nothing yet for an Agent its backend has not answered for", () => {
		const state = {
			agents: [terminal("a"), terminal("b"), chat("c", "team")],
			projects: [project],
		};
		// The local backend answered before b existed; team never answered.
		expect(
			mergeRecoveryWaits(
				state,
				new Map([["local", report(lists([], [move("a")]), ["a"])]]),
			),
		).toEqual({
			waits: {},
			limitRecovery: { a: { local: null } },
			signedOutSwitches: { a: move("a") },
			unknown: { b: true, c: true },
		});
		// A backend that keeps failing says nothing, which is known.
		expect(
			mergeRecoveryWaits(
				state,
				new Map([
					[
						"local",
						{
							covers: new Map<string, string>(),
							failures: RECOVERY_FAILED_READS_KEPT + 1,
						},
					],
					["team", { covers: new Map<string, string>(), failures: 1 }],
				]),
			),
		).toEqual({ waits: {}, signedOutSwitches: {}, unknown: { c: true } });
	});

	it("projects heavyTurnWaits only for agents owned by the reporting backend", () => {
		const state = {
			agents: [terminal("a"), chat("c", "team")],
			projects: [project],
		};
		const waitA = { program: "cargo", ahead: 1, sinceMs: 1_700_000_000_000 };
		const spoofedC = { program: "pnpm", ahead: 2, sinceMs: 1_700_000_000_500 };
		const facts = mergeRecoveryWaits(
			state,
			new Map([
				[
					"local",
					report(
						{
							...lists([], []),
							heavyTurnWaits: { a: waitA, c: spoofedC },
						},
						["a"],
					),
				],
				["team", report(lists([], []), ["c"])],
			]),
		);
		expect(facts.heavyTurnWaits).toEqual({ a: waitA });
	});
});

describe("installAgentRecoveryWaitRuntime", () => {
	function harness(initial: { agents: Agent[]; projects: Project[] }) {
		let state = initial;
		const listeners = new Set<() => void>();
		const refreshes = new Set<(profileId: string) => void>();
		const published: AgentRecoveryFacts[] = [];
		const readWaits = vi.fn<(profileId: string) => Promise<RecoveryWaits>>();
		const awaited = new Set<string>();
		const deps: AgentRecoveryWaitRuntimeDependencies = {
			awaited: (profileId) => awaited.has(profileId),
			readState: () => state,
			subscribe: (listener) => {
				listeners.add(listener);
				return () => listeners.delete(listener);
			},
			readWaits,
			publish: (facts) => published.push(facts),
			subscribeRefresh: (listener) => {
				refreshes.add(listener);
				return () => refreshes.delete(listener);
			},
			setInterval: (listener, ms) => setInterval(listener, ms),
			clearInterval: (timer) => clearInterval(timer),
		};
		return {
			deps,
			awaited,
			readWaits,
			published,
			change(next: typeof initial) {
				state = next;
				for (const listener of listeners) listener();
			},
			refresh(profileId: string) {
				for (const listener of refreshes) listener(profileId);
			},
		};
	}

	it("keeps equal IDs on two servers distinct and drops stale evidence on a failed refresh", async () => {
		vi.useFakeTimers();
		const run = harness({ agents: [chat("a", "local"), chat("a", "team")], projects: [project] });
		run.readWaits.mockImplementation(async (profile) =>
			profile === "local" ? lists([wait("a", 10)]) : {
				...lists([]),
				chatLimitsReached: [{ agentId: "a", terminalEpoch: "epoch", attentionId: "turn", resetsAtMs: 30 }],
			},
		);
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		try {
			await settle();
			expect(run.readWaits.mock.calls).toEqual([["local"], ["team"]]);
			expect(last(run.published)?.limitRecovery).toEqual({ a: { local: 10, team: null } });
			await vi.advanceTimersByTimeAsync(30000);
			expect(last(run.published)?.limitRecovery).toEqual({ a: { local: 10, team: "stopped" } });
			run.readWaits.mockRejectedValueOnce(new Error("offline"));
			run.refresh("local");
			await settle();
			expect(last(run.published)?.limitRecovery).toEqual({ a: { team: "stopped" } });
		} finally {
			stop();
		}
	});

	it.each(["limitsReached", "chatLimitsReached"] as const)(
		"gives each stop reported in %s its own decision window",
		async (list) => {
			vi.useFakeTimers();
			const run = harness({ agents: [terminal("a")], projects: [project] });
			// A new failed turn can replace a previous one without a display change.
			if (list === "limitsReached") {
				const read = run.deps.readState;
				run.deps.readState = () => ({ ...read(), displayStates: { a: "limit" } });
			}
			let attentionId = "first";
			run.readWaits.mockImplementation(async () => ({
				...lists([]),
				[list]: [{ agentId: "a", terminalEpoch: "session", attentionId, resetsAtMs: 400000 }],
			}));
			const stop = installAgentRecoveryWaitRuntime(run.deps);
			try {
				await settle();
				const status = () => last(run.published)?.limitRecovery?.a.local;
				expect(status()).toBeNull();
				await vi.advanceTimersByTimeAsync(29999);
				expect(status()).toBeNull();
				await vi.advanceTimersByTimeAsync(1);
				expect(status()).toBe("stopped");
				attentionId = "second";
				await vi.advanceTimersByTimeAsync(15000);
				expect(status()).toBeNull();
				run.readWaits.mockResolvedValue(lists([wait("a", 500000)]));
				await vi.advanceTimersByTimeAsync(15000);
				expect(status()).toBe(500000);
			} finally {
				stop();
			}
		},
	);

	it("does not combine unscoped facts from different servers", () => {
		const facts = mergeRecoveryWaits(
			{ agents: [chat("a", "local"), chat("a", "team")], projects: [project] },
			new Map([
				["local", report(lists([wait("a", 20)]), ["a"])],
				["team", report(lists([]), ["a"])],
			]),
		);
		expect(facts.limitRecovery).toEqual({ a: { local: 20, team: null } });
		expect(facts.waits).toEqual({});
	});

	it("reads the new login before attributing a wait to a manually moved agent", async () => {
		const agent = chat("a", "team");
		const run = harness({ agents: [agent], projects: [project] });
		run.readWaits.mockResolvedValueOnce(lists([wait("a", 10)])).mockResolvedValue(lists([]));
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		try {
			await settle();
			expect(last(run.published)?.limitRecovery).toEqual({ a: { team: 10 } });
			run.change({ agents: [{ ...agent, credentialId: "other" }], projects: [project] });
			expect(last(run.published)?.limitRecovery).toBeUndefined();
			await settle();
			expect(run.readWaits.mock.calls).toEqual([["team"], ["team"]]);
			expect(last(run.published)?.limitRecovery).toEqual({ a: { team: null } });
		} finally {
			stop();
		}
	});

	it("publishes every backend's waits and follows them as they end", async () => {
		vi.useFakeTimers();
		const run = harness({
			agents: [terminal("a"), chat("c", "team")],
			projects: [project],
		});
		run.readWaits.mockImplementation(async (profileId) =>
			profileId === "local"
				? lists([wait("a", 10)], [move("a")])
				: lists([wait("c", 30)]),
		);
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		// Before any backend answers, nothing about them is known.
		expect(run.published[0]).toEqual({
			waits: {},
			signedOutSwitches: {},
			unknown: { a: true, c: true },
		});
		await settle();
		expect(last(run.published)).toEqual({
			waits: { a: 10, c: 30 },
			limitRecovery: { a: { local: 10 }, c: { team: 30 } },
			signedOutSwitches: { a: move("a") },
			unknown: {},
		});
		// The local wait ended (continued, or a person answered first), and
		// its backend no longer moves the Agent's sign-out (no usable login).
		run.readWaits.mockImplementation(async (profileId) =>
			profileId === "local" ? lists([]) : lists([wait("c", 30)]),
		);
		await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
		expect(last(run.published)).toEqual({
			waits: { c: 30 },
			limitRecovery: { a: { local: null }, c: { team: 30 } },
			signedOutSwitches: {},
			unknown: {},
		});
		stop();
		expect(last(run.published)).toEqual({
			waits: {},
			signedOutSwitches: {},
			unknown: {},
		});
		run.readWaits.mockClear();
		await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
		expect(run.readWaits).not.toHaveBeenCalled();
	});

	/** #976 review: one failed poll, a busy backend or one switching
	 * generations must not drop a move it reported, or the moving Agent reads
	 * Signed out and calls a person, then flips back. */
	it("keeps a backend's last lists through failed reads, then says nothing", async () => {
		vi.useFakeTimers();
		const run = harness({ agents: [terminal("a")], projects: [project] });
		run.readWaits.mockResolvedValueOnce(lists([wait("a", 10)], [move("a")]));
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		await settle();
		const reported = {
			waits: { a: 10 },
			signedOutSwitches: { a: move("a") },
			unknown: {},
		};
		expect(last(run.published)).toEqual({ ...reported, limitRecovery: { a: { local: 10 } } });
		run.readWaits.mockRejectedValue(new Error("recovering"));
		for (let read = 0; read < RECOVERY_FAILED_READS_KEPT; read += 1) {
			await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
			expect(last(run.published)).toEqual(reported);
		}
		await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
		expect(last(run.published)).toEqual({
			waits: {},
			signedOutSwitches: {},
			unknown: {},
		});
		expect(run.readWaits).toHaveBeenCalledTimes(RECOVERY_FAILED_READS_KEPT + 2);
		stop();
	});

	it("does not count reads asked for between two refreshes as failures in a row", async () => {
		vi.useFakeTimers();
		const run = harness({ agents: [terminal("a")], projects: [project] });
		run.readWaits.mockResolvedValueOnce(lists([wait("a", 10)]));
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		await settle();
		run.readWaits.mockRejectedValue(new Error("reconnecting"));
		for (let read = 0; read < RECOVERY_FAILED_READS_KEPT + 2; read += 1) {
			run.refresh("local");
			await settle();
		}
		expect(run.readWaits).toHaveBeenCalledTimes(RECOVERY_FAILED_READS_KEPT + 3);
		expect(last(run.published)?.waits).toEqual({ a: 10 });
		stop();
	});

	/** #976 review: a backend still starting fails its first reads; its
	 * Agents stay unknown meanwhile, and one that never answers says nothing
	 * after as many failures as a known list would outlive. */
	it("knows nothing yet from a backend that has not answered, until it keeps failing", async () => {
		vi.useFakeTimers();
		const run = harness({ agents: [terminal("a")], projects: [project] });
		run.readWaits.mockRejectedValue(new Error("unreachable"));
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		await settle();
		for (let read = 1; read <= RECOVERY_FAILED_READS_KEPT; read += 1) {
			expect(last(run.published)?.unknown).toEqual({ a: true });
			await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
		}
		expect(last(run.published)).toEqual({
			waits: {},
			signedOutSwitches: {},
			unknown: {},
		});
		// It answers at last.
		run.readWaits.mockResolvedValue(lists([], [move("a")]));
		await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
		expect(last(run.published)?.signedOutSwitches).toEqual({ a: move("a") });
		stop();
	});

	/** #4418: an Agent that rests has ended its session, and only its backend
	 * says that it rests. */
	it("knows nothing from a backend that isn't there yet, however often it is asked", async () => {
		vi.useFakeTimers();
		const run = harness({ agents: [terminal("a")], projects: [project] });
		run.awaited.add("local");
		run.readWaits.mockRejectedValue(new Error("not started yet"));
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		for (let read = 0; read < RECOVERY_FAILED_READS_KEPT + 3; read += 1) {
			await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
			expect(last(run.published)?.unknown).toEqual({ a: true });
		}
		// It is there now, and keeps failing all the same: as before.
		run.awaited.clear();
		await vi.advanceTimersByTimeAsync(RECOVERY_WAIT_REFRESH_MS);
		expect(last(run.published)?.unknown).toEqual({});
		stop();
	});

	/** #976 review: an Agent started since the last read, on an expired
	 * login, is not in that read; it is unknown until the backend answers
	 * for it, and that read happens now rather than at the next refresh. */
	it("reads again when an Agent its backend has not answered for arrives", async () => {
		const run = harness({ agents: [terminal("a")], projects: [project] });
		run.readWaits.mockResolvedValue(lists([wait("a", 10)]));
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		await settle();
		expect(run.readWaits).toHaveBeenCalledTimes(1);
		// Records that change for the same Agents merge the lists in hand.
		run.change({ agents: [terminal("a")], projects: [project] });
		await settle();
		expect(run.readWaits).toHaveBeenCalledTimes(1);
		run.readWaits.mockResolvedValue(lists([wait("a", 10)], [move("b")]));
		run.change({ agents: [terminal("a"), terminal("b")], projects: [project] });
		expect(last(run.published)?.unknown).toEqual({ b: true });
		await settle();
		expect(last(run.published)).toEqual({
			waits: { a: 10 },
			limitRecovery: { a: { local: 10 }, b: { local: null } },
			signedOutSwitches: { b: move("b") },
			unknown: {},
		});
		run.change({
			agents: [terminal("a"), terminal("b"), chat("c", "team")],
			projects: [project],
		});
		await settle();
		expect(run.readWaits.mock.calls.map(([profileId]) => profileId)).toEqual([
			"local",
			"local",
			"team",
		]);
		stop();
	});

	/** #1329: a pin set from the phone shows on its row and switch at once,
	 * not at the next refresh. */
	it("reads a backend again when asked, after a read already under way", async () => {
		vi.useFakeTimers();
		const run = harness({
			agents: [terminal("a"), chat("c", "team")],
			projects: [project],
		});
		run.readWaits.mockResolvedValue({ ...lists([]), pinned: [] });
		const stop = installAgentRecoveryWaitRuntime(run.deps);
		await settle();
		expect(last(run.published)?.kept).toEqual({ a: false, c: false });
		run.readWaits.mockClear();

		run.readWaits.mockResolvedValue({ ...lists([]), pinned: ["a"] });
		run.refresh("local");
		await settle();
		expect(run.readWaits.mock.calls).toEqual([["local"]]);
		expect(last(run.published)?.kept).toEqual({ a: true, c: false });

		// A read that began before the change may carry the old pin, so one
		// more follows it; a backend that owns no Agent here is not read.
		run.readWaits.mockClear();
		run.readWaits.mockResolvedValue({ ...lists([]), pinned: [] });
		let answer: (lists: RecoveryWaits) => void = () => {};
		run.readWaits.mockImplementationOnce(
			() => new Promise((resolve) => (answer = resolve)),
		);
		run.refresh("local");
		run.refresh("local");
		run.refresh("elsewhere");
		await settle();
		// The read under way answers with the pin as it was before.
		answer({ ...lists([]), pinned: ["a"] });
		await settle();
		expect(run.readWaits.mock.calls).toEqual([["local"], ["local"]]);
		await settle();
		expect(last(run.published)?.kept).toEqual({ a: false, c: false });

		stop();
		run.readWaits.mockClear();
		refreshAgentRecovery("local");
		run.refresh("local");
		expect(run.readWaits).not.toHaveBeenCalled();
	});
});

describe("the App", () => {
	/** #976 review: every window resolves display state, so every window
	 * reads the facts that decide it, beside its attention watch; a window
	 * that had none read a sign-out recovery is moving as Signed out. */
	it("reads every backend's recovery facts once in every window", () => {
		const source = (path: string) =>
			readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
		const app = source("../../App.tsx");
		expect(app).toMatch(
			/\n\s+useEffect\(\(\) => installAgentRecoveryWaitRuntime\(\), \[\]\);\n/,
		);
		expect(app.match(/installAgentRecoveryWaitRuntime\(/g)).toHaveLength(1);
		expect(source("../workspace/mainWindowGlobalServices.ts")).not.toContain(
			"installAgentRecoveryWaitRuntime",
		);
	});
});

it("offers server groups absent from this window only on a fresh read", () => {
	const state = { agents: [], projects: [], workProfiles: ["server"] };
	const lists = { waits: [], signedOutSwitches: [], limitMoves: [{
		id: "a".repeat(32), profileId: "server", target: "Home",
		authority: testDureBackendRouteAuthority("server", "process-1", "server"),
		limit: { count: 3, account: "Work", window: "weekly" as const, resetsAtMs: Date.now() + 60000 },
	}] };
	const report = { lists, failures: 0, covers: new Map<string, string>() };
	const facts = () => mergeRecoveryWaits(state, new Map([["server", report]]));
	expect(recoveryWaitProfiles(state)).toEqual(["server"]);
	expect(facts().limitMoves).toEqual(lists.limitMoves);
	report.failures++;
	expect(facts().limitMoves).toBeUndefined();
});

/** #3928: only its backend's list says that a session ended for a rest. */
describe("endedOnError", () => {
	it("asks for a read when a session that showed an error ends, and at no other change", () => {
		expect(endedOnError({ a: "error" }, { a: "exited" })).toBe(true);
		expect(endedOnError({ a: "waiting" }, { a: "exited" })).toBe(false);
		expect(endedOnError({ a: "exited" }, { a: "exited", b: "error" })).toBe(false);
	});
});
