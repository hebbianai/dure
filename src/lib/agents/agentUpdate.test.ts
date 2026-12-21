import { describe, expect, it } from "vitest";
import {
	type AgentHostBuild,
	afterRestart,
	agentUpdateCounts,
	automaticAgentUpdateStage,
	buildRelease,
	olderAgents,
	refusedForNow,
	restingState,
	updateOrder,
} from "@/lib/agents/agentUpdate";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import type { Agent } from "@/types";

const project = { id: "project-1", path: "/repo", kind: "local" as const };

function agent(id: string, name: string, patch: Partial<Agent> = {}): Agent {
	return managedAgentFixture({
		id,
		name,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			workspaceId: "workspace-1",
		}),
		...patch,
	});
}

/** What this computer's backend last listed of each agent's session. */
function reads(entries: Record<string, AgentHostBuild>) {
	return {
		local: {
			agents: Object.fromEntries(
				Object.entries(entries).map(([id, build]) => [
					id,
					{
						agentId: id,
						sessionId: `session-${id}`,
						workspaceId: "workspace-1",
						build,
					},
				]),
			),
			readAgain: false,
		},
	};
}

const running = (release: string): AgentHostBuild => ({
	kind: "running",
	release,
});
const releases = { local: "0.2.150" };

function runtime(
	patch: Partial<HmuxAgentRuntimeState> = {},
): HmuxAgentRuntimeState {
	return {
		terminalEpoch: "terminal-1",
		revision: "9",
		observedThroughOutputSeq: "0",
		lifecycle: "running",
		activity: "waiting",
		attention: "none",
		source: "provider_event",
		...patch,
	};
}

describe("olderAgents", () => {
	it("lists the terminal agents on this computer whose Host runs an older release, by name", () => {
		const agents = [
			agent("b", "Reviewer"),
			agent("a", "Builder"),
			agent("current", "Current"),
			agent("chat", "Chat", {
				interactionProfile: {
					kind: "structured_protocol",
					backendProfileId: "local",
					interactionSessionId: "interaction-1",
				} as unknown as Agent["interactionProfile"],
				runtimeBinding: undefined,
			}),
			agent("remote", "Remote", {
				runtimeBinding: {
					...managedBindingFixture({
						sessionId: "session-remote",
						workspaceId: "workspace-1",
					}),
					source: "ssh",
					hostId: "server",
				} as unknown as Agent["runtimeBinding"],
			}),
			agent("gone", "Gone"),
			agent("newer", "Newer"),
			agent("sameRelease", "Same release"),
		];
		const observed = reads({
			a: running("0.2.142"),
			b: running("0.2.136"),
			current: running("0.2.150"),
			// A newer Host, after a downgrade, isn't older.
			newer: running("0.2.151"),
			sameRelease: running("0.2.150"),
			chat: running("0.2.142"),
			remote: running("0.2.142"),
			gone: { kind: "stopped" },
		});

		expect(olderAgents(agents, [project], observed, releases)).toEqual([
			{
				agentId: "a",
				sessionId: "session-a",
				name: "Builder",
				fromVersion: "0.2.142",
				toVersion: "0.2.150",
			},
			{
				agentId: "b",
				sessionId: "session-b",
				name: "Reviewer",
				fromVersion: "0.2.136",
				toVersion: "0.2.150",
			},
		]);
	});

	it("leaves out an agent whose Host wasn't checked, that has no backend route, or whose backend's release isn't known", () => {
		const agents = [agent("a", "Builder"), agent("b", "Other")];
		const observed = reads({ a: { kind: "unprobed" }, b: running("0.2.142") });

		expect(olderAgents(agents, [project], observed, releases)).toEqual([
			{
				agentId: "b",
				sessionId: "session-b",
				name: "Other",
				fromVersion: "0.2.142",
				toVersion: "0.2.150",
			},
		]);
		expect(olderAgents(agents, [], observed, releases)).toEqual([]);
		expect(olderAgents(agents, [project], observed, {})).toEqual([]);
	});
});

describe("restingState", () => {
	it("waits for a change the person queued before what the Host reports", () => {
		const resting = runtime();

		expect(
			restingState(resting, { pendingCredentialSwitch: {} as never }),
		).toMatchObject({ reason: "account_switch_pending" });
		expect(
			restingState(resting, { pendingChatHandover: {} as never }),
		).toMatchObject({ reason: "chat_move_pending" });
		expect(restingState(resting, {})).toEqual({
			kind: "ready",
			scheduled: false,
		});
	});

	it("reads the Host's report as the backend's admission does", () => {
		expect(restingState(undefined)).toEqual({
			kind: "ready",
			scheduled: false,
		});
		expect(restingState(runtime())).toEqual({
			kind: "ready",
			scheduled: false,
		});
		expect(
			restingState(runtime({ activity: "working", scheduledOnly: true })),
		).toEqual({ kind: "ready", scheduled: true });
		expect(restingState(runtime({ activity: "working" }))).toMatchObject({
			reason: "agent_working",
		});
		expect(
			restingState(runtime({ activity: "working", backgroundWork: true })),
		).toMatchObject({ reason: "agent_background_work" });
		expect(
			restingState(runtime({ attention: "approval_required" })),
		).toMatchObject({ reason: "agent_attention_required" });
		expect(restingState(runtime({ lifecycle: "starting" }))).toMatchObject({
			reason: "agent_starting",
		});
	});
});

describe("refusedForNow", () => {
	it("keeps the backend's reason, and waits with none for a reason it does not know", () => {
		expect(refusedForNow("agent_provider_limit")).toEqual({
			kind: "waiting",
			reason: "agent_provider_limit",
			message: "",
		});
		expect(refusedForNow("agent_observation_changed")).toMatchObject({
			reason: "agent_working",
		});
		expect(refusedForNow("agent_new_reason")).toEqual({
			kind: "waiting",
			reason: null,
			message: "",
		});
	});

	it("says when a Host too old to tell holds scheduled work beside what may run", () => {
		const scheduled = {
			items: [],
			counts: {},
			scheduled: [{ id: "57137911" }],
		};

		expect(refusedForNow("agent_working", scheduled)).toMatchObject({
			reason: "scheduled_beside_unknown",
		});
		expect(
			refusedForNow("agent_working", {
				...scheduled,
				scheduledOnly: false,
			}),
		).toMatchObject({ reason: "agent_working" });
		expect(refusedForNow("agent_attention_required", scheduled)).toMatchObject({
			reason: "agent_attention_required",
		});
	});

	it("says scheduled tasks beside other work hold a restart that waits for them, so the agent isn't asked", () => {
		const beside = {
			items: [],
			counts: {},
			scheduled: [{ id: "57137911" }],
			scheduledOnly: false,
		};

		expect(refusedForNow("agent_background_work", beside, true)).toMatchObject({
			reason: "scheduled_tasks",
		});
		expect(refusedForNow("agent_background_work", beside)).toMatchObject({
			reason: "agent_background_work",
		});
	});

	it("says when only scheduled tasks hold a restart that waits for them", () => {
		const only = {
			items: [],
			counts: {},
			scheduled: [{ id: "57137911" }],
			scheduledOnly: true,
		};

		expect(refusedForNow("agent_background_work", only, true)).toEqual({
			kind: "waiting",
			reason: "scheduled_tasks",
			message: "",
		});
		// Its Host says so, though the records name none.
		expect(
			refusedForNow("agent_background_work", { ...only, scheduled: [] }, true),
		).toMatchObject({ reason: "scheduled_tasks" });
		expect(refusedForNow("agent_attention_required", only, true)).toMatchObject(
			{ reason: "agent_attention_required" },
		);
		// A person's restart carries scheduled tasks over, so they hold
		// nothing it asked for: it waits as the backend says.
		expect(refusedForNow("agent_background_work", only)).toMatchObject({
			reason: "agent_background_work",
		});
	});
});

describe("the run's order and count", () => {
	it("takes the agents in a focused pane last", () => {
		expect(updateOrder(["a", "b", "c"], new Set(["a"]))).toEqual([
			"b",
			"c",
			"a",
		]);
	});

	it("counts the updated, the ones waiting until they rest and the ones waiting for the person", () => {
		expect(
			agentUpdateCounts([
				{ kind: "updated" },
				{ kind: "updating" },
				{ kind: "ready", scheduled: false },
				{ kind: "waiting", reason: "agent_working", message: "" },
				{ kind: "waiting", reason: "agent_provider_limit", message: "" },
				{ kind: "waiting", reason: "scheduled_tasks", message: "" },
				{ kind: "waiting", reason: "controller_input_pending", message: "" },
				{ kind: "waiting", reason: "agent_attention_required", message: "" },
				{ kind: "refused", message: "no" },
			]),
		).toEqual({ total: 9, updated: 1, waiting: 2, waitingForYou: 3 });
	});

	it("tells where a run started by itself stands: going, left to the person, or done", () => {
		const forYou = {
			kind: "waiting",
			reason: "scheduled_tasks",
			message: "",
		} as const;
		const rests = {
			kind: "waiting",
			reason: "agent_working",
			message: "",
		} as const;
		expect(automaticAgentUpdateStage([{ kind: "updated" }, rests])).toBe(
			"going",
		);
		expect(
			automaticAgentUpdateStage([forYou, { kind: "ready", scheduled: true }]),
		).toBe("going");
		expect(automaticAgentUpdateStage([{ kind: "updating" }, forYou])).toBe(
			"going",
		);
		expect(automaticAgentUpdateStage([{ kind: "updated" }, forYou])).toBe(
			"left",
		);
		expect(
			automaticAgentUpdateStage([
				{ kind: "updated" },
				{ kind: "refused", message: "no" },
			]),
		).toBe("left");
		expect(
			automaticAgentUpdateStage([{ kind: "updated" }, { kind: "updated" }]),
		).toBe("done");
	});

	it("names a build by its release", () => {
		expect(buildRelease("0.2.136+f384a6bb3981")).toBe("0.2.136");
		expect(buildRelease("0.2.150")).toBe("0.2.150");
	});
});

describe("afterRestart", () => {
	const observed = (patch: Record<string, unknown>) =>
		patch as unknown as DureAgentRuntimeProjectionInspectResultV1;
	const stable = (selectionRevision: number) =>
		observed({ state: "stable", selectionRevision });

	it("reads the runtime it was asked to leave as not updated, and a newer one as updated", () => {
		expect(afterRestart(stable(4), 4, "timed out")).toEqual({
			kind: "refused",
			message: "timed out",
		});
		expect(afterRestart(stable(5), 4, "timed out")).toEqual({
			kind: "updated",
		});
		// After a start, any running runtime is a new one.
		expect(afterRestart(stable(4), null, "")).toEqual({ kind: "updated" });
	});

	it("reads a stopped or parked agent as not running, with the cause its pane shows", () => {
		const parked = (failureKind: string) =>
			afterRestart(observed({ state: "repair_required", failureKind }), 4, "");

		expect(afterRestart(observed({ state: "dormant" }), 4, "")).toEqual({
			kind: "start_failed",
			cause: null,
		});
		expect(parked("credential_stale")).toEqual({
			kind: "start_failed",
			cause: "sign_in",
		});
		expect(parked("launch_failed")).toEqual({
			kind: "start_failed",
			cause: "start",
		});
		expect(parked("target_invalid")).toEqual({
			kind: "start_failed",
			cause: null,
		});
		expect(afterRestart(observed({ state: "closed" }), 4, "")).toEqual({
			kind: "start_failed",
			cause: "cannot_restart",
		});
	});

	it("waits on an agent still changing, keeping what it was asked to leave", () => {
		expect(
			afterRestart(observed({ state: "transitioning" }), 4, "lost"),
		).toEqual({ kind: "checking", sourceRevision: 4, message: "lost" });
	});
});
