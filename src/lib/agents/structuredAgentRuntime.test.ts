import { describe, expect, it } from "vitest";
import {
	type AgentAttentionSource,
	deriveAttentionResolution,
} from "@/lib/agents/agentAttentionWatch";
import { resolveAgentState } from "@/lib/agents/agentStateModel";
import {
	applyStructuredAgentRuntimeUpdate,
	createChatTurnTimes,
	type StructuredAgentRuntimeTiers,
	structuredActivityDisplayState,
	structuredAgentBackendProfiles,
	structuredAgentHmuxState,
	structuredAgentTierInputs,
	structuredAgentWait,
	unlistedChatProfile,
} from "@/lib/agents/structuredAgentRuntime";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";

const activity = (
	patch: Partial<DureAgentActivityV1> = {},
): DureAgentActivityV1 => ({
	agentId: "agent-1",
	interactionSessionId: "interaction-1",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	timelineEpoch: "timeline-1",
	turnCompletedSequence: "0",
	...patch,
});

const chatAgent = {
	id: "agent-1",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-1",
	},
} as const;

describe("structuredAgentHmuxState", () => {
	it("reads a chat Agent's state as a Host's, keyed by its conversation's timeline", () => {
		expect(
			structuredAgentHmuxState(
				activity({
					attention: "approval_required",
					attentionId: "permission-1",
					attentionSinceUnixMs: 1_700_000_000_000,
					turnCompletedSequence: "12",
				}),
			),
		).toEqual({
			terminalEpoch: "interaction-1:timeline-1",
			lifecycle: "running",
			activity: "waiting",
			attention: "approval_required",
			attentionId: "permission-1",
			attentionSinceUnixMs: 1_700_000_000_000,
			source: "provider_event",
			turnCompletedCount: "12",
		});
	});

	it("resolves approval, input, error, work and exit like a Host's state", () => {
		const resolve = (patch: Partial<DureAgentActivityV1>) =>
			resolveAgentState({
				heuristic: "exited",
				hmux: structuredAgentHmuxState(activity(patch)),
				hmuxObserved: true,
			});
		expect(resolve({ attention: "approval_required" })).toBe("blocked");
		expect(resolve({ attention: "input_required" })).toBe("input");
		expect(resolve({ attention: "error" })).toBe("error");
		expect(
			resolve({
				attention: "error",
				turnFailure: { reason: "provider_error" },
			}),
		).toBe("error");
		expect(
			resolve({
				attention: "error",
				turnFailure: { reason: "usage_limit" },
			}),
		).toBe("limit");
		expect(
			resolve({
				attention: "error",
				turnFailure: { reason: "rate_limit" },
			}),
		).toBe("limit");
		expect(resolve({ activity: "working" })).toBe("working");
		expect(resolve({})).toBe("waiting");
		expect(resolve({ lifecycle: "starting" })).toBe("connecting");
		expect(resolve({ lifecycle: "exited" })).toBe("exited");
	});
});

describe("createChatTurnTimes", () => {
	it("keeps the same map until a current conversation's compaction starts, changes or ends", () => {
		const select = createChatTurnTimes();
		const agents = [chatAgent];
		const local = (reading: DureAgentActivityV1) =>
			select(agents, { local: { "agent-1": reading } });
		const reading = activity({
			activity: "working",
			compactingSinceUnixMs: 100,
		});
		const empty = select(agents, {});
		expect(empty.size).toBe(0);
		expect(select(agents, { server: { "agent-1": reading } })).toBe(empty);
		expect(local({ ...reading, interactionSessionId: "previous" })).toBe(empty);

		const started = local(reading);
		expect(started.get("agent-1")?.compactingSinceUnixMs).toBe(100);
		expect(local({ ...reading, turnCompletedSequence: "1" })).toBe(started);
		const restarted = local({ ...reading, compactingSinceUnixMs: 200 });
		expect(restarted).not.toBe(started);
		expect(restarted.get("agent-1")?.compactingSinceUnixMs).toBe(200);
		const quiet = local(activity({ activity: "working", quietSinceUnixMs: 300 }));
		expect(quiet.get("agent-1")?.quietSinceUnixMs).toBe(300);
		expect(quiet.get("agent-1")?.compactingSinceUnixMs).toBeUndefined();
		expect(local(activity()).size).toBe(0);
	});
});

describe("structuredAgentTierInputs", () => {
	it("leaves an Agent on a terminal to its Host", () => {
		expect(
			structuredAgentTierInputs({ id: "agent-1" }, { local: {} }, undefined),
		).toBeUndefined();
	});

	it("uses the backend's reading of the exact conversation", () => {
		expect(
			structuredAgentTierInputs(
				chatAgent,
				{ local: { "agent-1": activity({ attention: "input_required" }) } },
				undefined,
			),
		).toEqual({
			hmux: expect.objectContaining({ attention: "input_required" }),
			hmuxObserved: true,
		});
		// A reading of another conversation of the same Agent is not this one's.
		expect(
			structuredAgentTierInputs(
				chatAgent,
				{
					local: {
						"agent-1": activity({ interactionSessionId: "interaction-2" }),
					},
				},
				undefined,
			),
		).toEqual({ hmuxObserved: false });
	});

	it("reads unknown, never exited, without a reading or a pane, and keeps an open pane's presentation", () => {
		const unobserved = structuredAgentTierInputs(chatAgent, {}, undefined);
		expect(unobserved).toEqual({ hmuxObserved: false });
		// The watch passes the lifecycle the store holds: none here.
		expect(
			resolveAgentState({ heuristic: undefined, ...unobserved }),
		).toBe("unknown");
		// An older backend with a pane open: the pane's lifecycle shows as today.
		const paned = structuredAgentTierInputs(chatAgent, {}, "working");
		expect(paned).toEqual({ hmuxObserved: undefined });
		expect(resolveAgentState({ heuristic: "working", ...paned })).toBe(
			"working",
		);
	});
});

describe("structuredAgentWait (#3475)", () => {
	const waiting = (patch: Partial<DureAgentActivityV1> = {}) =>
		activity({
			attention: "error",
			attentionId: "wait:managed_provider_credential_stale:message-1",
			wait: { kind: "login", code: "managed_provider_credential_stale" },
			...patch,
		});

	it("is the wait of the exact conversation, with the attention that is that wait", () => {
		expect(
			structuredAgentWait(chatAgent, { local: { "agent-1": waiting() } }),
		).toEqual({
			kind: "login",
			code: "managed_provider_credential_stale",
			attentionId: "wait:managed_provider_credential_stale:message-1",
		});
		const unwaited: StructuredAgentRuntimeTiers[] = [
			{},
			{ local: {} },
			// A backend that doesn't send the wait form, or a prompt that
			// waits on nobody.
			{ local: { "agent-1": waiting({ wait: undefined }) } },
			{ local: { "agent-1": waiting({ attentionId: undefined }) } },
			// A reading of another conversation of the same Agent.
			{
				local: {
					"agent-1": waiting({ interactionSessionId: "interaction-2" }),
				},
			},
		];
		for (const tiers of unwaited) {
			expect(structuredAgentWait(chatAgent, tiers)).toBeUndefined();
		}
		// An Agent on a terminal has a Host, which says nothing of a wait.
		expect(
			structuredAgentWait(
				{ id: "agent-1" },
				{ local: { "agent-1": waiting() } },
			),
		).toBeUndefined();
	});

	it("ends with the first reading that has none", () => {
		const parked = applyStructuredAgentRuntimeUpdate(undefined, {
			kind: "snapshot",
			agents: [waiting()],
		});
		expect(structuredAgentWait(chatAgent, { local: parked })).toBeDefined();
		// A change replaces the Agent's whole reading: one without a wait
		// waits on nobody, whatever it says otherwise.
		const running = applyStructuredAgentRuntimeUpdate(parked, {
			kind: "changes",
			changes: [activity({ activity: "working" })],
			removed: [],
		});
		expect(running["agent-1"]).toEqual(activity({ activity: "working" }));
		expect(structuredAgentWait(chatAgent, { local: running })).toBeUndefined();
		// So does a snapshot after a reconnect.
		const reconnected = applyStructuredAgentRuntimeUpdate(parked, {
			kind: "snapshot",
			agents: [waiting({ wait: undefined, attentionId: "failure-1" })],
		});
		expect(
			structuredAgentWait(chatAgent, { local: reconnected }),
		).toBeUndefined();
	});
});

describe("applyStructuredAgentRuntimeUpdate", () => {
	it("replaces the tier with a snapshot and applies changes on top", () => {
		const first = activity();
		const second = activity({ agentId: "agent-2" });
		const snapshot = applyStructuredAgentRuntimeUpdate(
			{ stale: activity({ agentId: "stale" }) },
			{ kind: "snapshot", agents: [first, second] },
		);
		expect(Object.keys(snapshot).sort()).toEqual(["agent-1", "agent-2"]);
		const changed = applyStructuredAgentRuntimeUpdate(snapshot, {
			kind: "changes",
			changes: [activity({ activity: "working" })],
			removed: ["agent-2"],
		});
		expect(changed).toEqual({ "agent-1": activity({ activity: "working" }) });
		expect(snapshot["agent-2"]).toBe(second);
	});
});

describe("structuredAgentBackendProfiles", () => {
	it("names each backend that hosts a chat Agent once", () => {
		expect(
			structuredAgentBackendProfiles([
				chatAgent,
				{
					interactionProfile: {
						...chatAgent.interactionProfile,
						interactionSessionId: "interaction-2",
					},
				},
				{
					interactionProfile: {
						...chatAgent.interactionProfile,
						backendProfileId: "ssh-build",
					},
				},
				{},
			]),
		).toEqual(new Set(["local", "ssh-build"]));
	});

	it("includes backends that host live unlisted Work conversations and skips listed or departed ones (#5195)", () => {
		const dm = (profile: string, agentId: string, here?: boolean) => ({
			kind: "dm" as const,
			source: { profile },
			with: [{ principal: `p-${agentId}`, kind: "agent" as const, agentId, ...(here === undefined ? {} : { here }) }],
		});
		expect(
			structuredAgentBackendProfiles(
				[{ id: "listed-terminal" }],
				[
					dm("local", "listed-terminal"),
					dm("local", "gone-agent", false),
					dm("ssh-box", "headless-chat"),
				],
			),
		).toEqual(new Set(["ssh-box"]));
		expect(structuredActivityDisplayState(activity({ attention: "approval_required" }))).toBe("blocked");
		expect(structuredActivityDisplayState(activity({ lifecycle: "exited", attention: "approval_required" }))).toBe("exited");
		expect(unlistedChatProfile("ssh-box", { interactionSessionId: "int-1" })).toEqual({
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "ssh-box",
			interactionSessionId: "int-1",
		});
	});
});

describe("a chat Agent's finished turns", () => {
	const source = (patch: Partial<DureAgentActivityV1>): AgentAttentionSource => ({
		agentId: "agent-1",
		sessionId: "session-1",
		seatKey: "agent-1",
		tiers: {
			heuristic: "exited",
			...structuredAgentTierInputs(
				chatAgent,
				{ local: { "agent-1": activity(patch) } },
				undefined,
			),
		},
	});

	it("are one completed-turn episode each, however long the turn ran", () => {
		let display = new Map();
		let counts: ReadonlyMap<string, string> = new Map();
		const round = (patch: Partial<DureAgentActivityV1>, baseline = false) => {
			const resolution = deriveAttentionResolution(display, [source(patch)], {}, {
				baseline,
				turnCompletedCounts: counts,
			});
			display = new Map(Object.entries(resolution.displayStates));
			counts = resolution.turnCompletedCounts;
			return resolution.bumps.map((bump) => bump.kind);
		};
		// A new Run's first turn: nothing has finished yet.
		expect(round({ activity: "working" }, true)).toEqual([]);
		expect(round({ attention: "approval_required", attentionId: "p-1" })).toEqual([
			"approval",
		]);
		expect(round({ activity: "working" })).toEqual([]);
		expect(round({ turnCompletedSequence: "57" })).toEqual(["done"]);
		// Read again (a reconnect's snapshot): no second episode.
		expect(round({ turnCompletedSequence: "57" })).toEqual([]);
		expect(round({ activity: "working", turnCompletedSequence: "57" })).toEqual([]);
		expect(round({ turnCompletedSequence: "93" })).toEqual(["done"]);
	});
});
