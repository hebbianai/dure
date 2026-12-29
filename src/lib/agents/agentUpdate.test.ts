import { publishConversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { canResumeEndedAgent } from "@/lib/sessions/managed/endedAgentResumability";
import { describe, expect, it } from "vitest";
import {
	type AgentHostBuild,
	afterRestart,
	agentRestart,
	agentUpdateCounts,
	agentUpdateListOrder,
	agentUpdateReleases,
	automaticAgentUpdateStage,
	buildRelease,
	olderAgents,
	oneRelease,
	refusedForNow,
	restingState,
	uncheckedServers,
	updateOrder,
} from "@/lib/agents/agentUpdate";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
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
				profileId: "local",
				fromVersion: "0.2.142",
				toVersion: "0.2.150",
			},
			{
				agentId: "b",
				sessionId: "session-b",
				name: "Reviewer",
				profileId: "local",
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
				profileId: "local",
				fromVersion: "0.2.142",
				toVersion: "0.2.150",
			},
		]);
		expect(olderAgents(agents, [], observed, releases)).toEqual([]);
		expect(olderAgents(agents, [project], observed, {})).toEqual([]);
	});

	it("counts a server's agent against the release that server starts Hosts on, as that server listed it", () => {
		const remoteProject = {
			id: "project-2",
			path: "/srv/repo",
			kind: "ssh" as const,
			sshHostId: "host-build",
		};
		const onServer = agent("s", "Server", {
			projectId: "project-2",
			runtimeBinding: {
				...managedBindingFixture({
					sessionId: "session-s",
					workspaceId: "workspace-1",
				}),
				source: "ssh",
				hostId: "host-build",
				backendProfileId: "build",
				commandBridgeNonce: "nonce-1",
			} as unknown as Agent["runtimeBinding"],
		});
		const agents = [agent("a", "Builder"), onServer];
		const server = (build: AgentHostBuild, readAgain = false) => ({
			...reads({ a: running("0.2.142") }),
			build: {
				agents: {
					s: {
						agentId: "s",
						sessionId: "session-s",
						workspaceId: "workspace-1",
						build,
					},
				},
				readAgain,
			},
		});
		const both = { local: "0.2.153", build: "0.2.150" };

		expect(
			olderAgents(
				agents,
				[project, remoteProject],
				server(running("0.2.148")),
				both,
			),
		).toEqual([
			{
				agentId: "a",
				sessionId: "session-a",
				name: "Builder",
				profileId: "local",
				fromVersion: "0.2.142",
				toVersion: "0.2.153",
			},
			{
				agentId: "s",
				sessionId: "session-s",
				name: "Server",
				profileId: "build",
				hostId: "host-build",
				fromVersion: "0.2.148",
				toVersion: "0.2.150",
			},
		]);
		// Its server runs its release already, though this computer's is newer.
		expect(
			olderAgents(
				[onServer],
				[remoteProject],
				server(running("0.2.150")),
				both,
			),
		).toEqual([]);
		// What this computer's backend listed of the same session says nothing
		// of it.
		expect(
			olderAgents(
				[onServer],
				[remoteProject],
				{
					local: {
						agents: {
							s: {
								agentId: "s",
								sessionId: "session-s",
								workspaceId: "workspace-1",
								build: running("0.2.140"),
							},
						},
						readAgain: false,
					},
				},
				both,
			),
		).toEqual([]);

		// A server is checked once its last read listed every agent asked.
		expect(
			uncheckedServers(
				agents,
				[project, remoteProject],
				server(running("0.2.148")),
				both,
			),
		).toEqual([]);
		expect(
			uncheckedServers(
				agents,
				[project, remoteProject],
				server({ kind: "unprobed" }, true),
				both,
			),
		).toEqual(["host-build"]);
		// No read yet, or no release a restart reaches there.
		expect(
			uncheckedServers(
				agents,
				[project, remoteProject],
				reads({ a: running("0.2.142") }),
				both,
			),
		).toEqual(["host-build"]);
		expect(
			uncheckedServers(
				agents,
				[project, remoteProject],
				server(running("0.2.148")),
				{ local: "0.2.153" },
			),
		).toEqual(["host-build"]);
		// This computer isn't a server: its agents aren't named here.
		expect(
			uncheckedServers([agent("a", "Builder")], [project], {}, {}),
		).toEqual([]);
	});
});

describe("agentUpdateReleases", () => {
	it("takes this computer's release while it is current, and a server's while it reports one and declares what Update agents asks of it", () => {
		const status = (
			profileId: string,
			kind: "current" | "behind",
			version: string,
		): BackendStatus => ({ profileId, remote: null, kind, version });
		const profiles = [
			testDureBackendProfile("local", "local"),
			testDureBackendProfile("current", "ssh"),
			testDureBackendProfile("behind", "ssh"),
			testDureBackendProfile("old", "ssh", {
				missingCapabilities: ["agent_runtime.hibernate.wake_after_stop.v1"],
			}),
			testDureBackendProfile("unsorted", "ssh", {
				missingCapabilities: ["sessions.list.bounded_catalog_v1"],
			}),
			testDureBackendProfile("foreign", "ssh", { protocolSupported: false }),
			testDureBackendProfile("away", "ssh"),
		];
		const servers: BackendStatus[] = [
			status("current", "current", "0.2.153"),
			status("behind", "behind", "0.2.150"),
			status("old", "current", "0.2.153"),
			status("unsorted", "current", "0.2.153"),
			status("foreign", "current", "0.2.153"),
			{ profileId: "away", remote: null, kind: "unreachable" },
			status("unlisted", "current", "0.2.153"),
		];

		expect(
			agentUpdateReleases(
				status("local", "current", "0.2.153"),
				servers,
				profiles,
			),
		).toEqual({ local: "0.2.153", current: "0.2.153", behind: "0.2.150" });
		// This computer's backend, older than the app, restarts nothing on the
		// installed release yet.
		expect(
			agentUpdateReleases(status("local", "behind", "0.2.150"), [], profiles),
		).toEqual({});
	});
});

describe("agentUpdateListOrder", () => {
	it("puts this computer's agents first, then each server's by the server's name, two servers of one name apart, and the agents by name within each", () => {
		const names: Record<string, string> = {
			"host-b": "alpha",
			"host-a": "beta",
			"host-c": "beta",
		};
		const rows = [
			{ name: "Zed", hostId: "host-a" },
			{ name: "Ann", hostId: "host-c" },
			{ name: "Yan" },
			{ name: "Bob", hostId: "host-b" },
			{ name: "Amy", hostId: "host-a" },
			{ name: "Kim" },
		];

		expect(
			agentUpdateListOrder(rows, (hostId) => names[hostId] ?? hostId).map(
				(row) => row.name,
			),
		).toEqual(["Kim", "Yan", "Bob", "Amy", "Zed", "Ann"]);
		// The rows given keep their order.
		expect(rows.map((row) => row.name)).toEqual([
			"Zed",
			"Ann",
			"Yan",
			"Bob",
			"Amy",
			"Kim",
		]);
	});
});

describe("oneRelease", () => {
	it("names the release only when every row goes to it", () => {
		expect(
			oneRelease([{ toVersion: "0.2.150" }, { toVersion: "0.2.150" }]),
		).toBe("0.2.150");
		expect(
			oneRelease([{ toVersion: "0.2.150" }, { toVersion: "0.2.153" }]),
		).toBe(null);
		expect(oneRelease([])).toBe(null);
	});
});

describe("restingState", () => {
	it("waits for a change the person asked for before what the Host reports", () => {
		const resting = runtime();
		const kept = (
			choice: AgentRuntimeAtRestV1["choice"],
			cause?: string,
		): { atRest: AgentRuntimeAtRestV1 } => ({
			atRest: {
				changeId: "change-1",
				askedRevision: 7,
				choice,
				askedAtMs: 1,
				deadlineMs: 2,
				...(cause !== undefined && { cause }),
			},
		});

		expect(
			restingState(resting, { pendingCredentialSwitch: {} as never }),
		).toMatchObject({ reason: "account_switch_pending" });
		expect(
			restingState(resting, kept({ effort: { id: "low" } })),
		).toMatchObject({ reason: "account_switch_pending" });
		expect(
			restingState(
				resting,
				kept({ interactionProfile: "structured_protocol" }),
			),
		).toMatchObject({ reason: "chat_move_pending" });
		// One that ended without applying no longer waits.
		expect(
			restingState(resting, kept({ effort: { id: "low" } }, "deadline_passed")),
		).toEqual({ kind: "ready", scheduled: false });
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
		// A login that can't be used names the check of its folder, when the
		// app words it, and the account it ran on; a stale one doesn't (#2662).
		const checked = (failureKind: string, failureCheck: string) =>
			afterRestart(
				observed({
					state: "repair_required",
					failureKind,
					failureCheck,
					targetExecutionProfile: {
						kind: "credential_reference",
						reference_id: "work",
						credential_generation: "generation-1",
					},
				}),
				4,
				"",
			);
		expect(
			checked("credential_unavailable", "credential_overlay_unwritable"),
		).toEqual({
			kind: "start_failed",
			cause: "sign_in",
			check: "credential_overlay_unwritable",
			account: "work",
		});
		for (const [kind, check] of [
			["credential_unavailable", "credential_overlay_new_check"],
			["credential_stale", "credential_overlay_unwritable"],
		])
			expect(checked(kind, check)).toEqual({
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

describe("agentRestart", () => {
	const chat = agent("c", "Chat", {
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-c",
		},
	});

	it("offers Resume and Restart only for cloud Chats that can reattach", () => {
		publishConversationPlace(chat.id, "cloud");
		try {
			for (const provider of ["codex", "claude", "antigravity"] as const) {
				const one = { ...chat, provider };
				const supported = provider !== "antigravity";
				expect(!!agentRestart(one, project, releases)).toBe(supported);
				expect(canResumeEndedAgent(one, [project])).toBe(supported);
			}
			publishConversationPlace(chat.id, "cloud", true);
			expect(canResumeEndedAgent({ ...chat, provider: "codex" }, [project])).toBe(false);
		} finally {
			publishConversationPlace(chat.id, undefined);
		}
	});

	it("restarts a terminal agent and a Chat on their backend's release, however new they are", () => {
		for (const one of [agent("a", "Builder"), chat]) {
			expect(agentRestart(one, project, releases)).toEqual({
				agentId: one.id,
				sessionId: one.sessionId,
				name: one.name,
				profileId: "local",
				fromVersion: "0.2.150",
				toVersion: "0.2.150",
				restart: true,
			});
		}
	});

	it("names a renamed agent as the person does", () => {
		const renamed = agent("a", "builder-1", { displayName: "Builder" });
		expect(agentRestart(renamed, project, releases)?.name).toBe("Builder");
		expect(
			olderAgents(
				[renamed],
				[project],
				reads({ a: running("0.2.142") }),
				releases,
			).map(({ name }) => name),
		).toEqual(["Builder"]);
	});

	it("offers none where no restart reaches the backend, or a queued change restarts the agent", () => {
		expect(agentRestart(chat, project, {})).toBeUndefined();
		expect(agentRestart(chat, undefined, releases)).toBeUndefined();
		for (const queued of [
			{ pendingCredentialSwitch: {} as never },
			{
				atRest: {
					changeId: "change-1",
					askedRevision: 7,
					choice: { interactionProfile: "structured_protocol" as const },
					askedAtMs: 1,
					deadlineMs: 2,
				},
			},
		]) {
			expect(
				agentRestart(agent("a", "Builder", queued), project, releases),
			).toBeUndefined();
		}
	});
});

it("does not restart or update a saved agent after shutdown", () => {
	const saved = agent("old", "Old", { provider: "codebuff", conversationId: "conv-1" });
	expect(agentRestart(saved, project, releases)).toBeUndefined();
	expect(olderAgents([saved], [project], reads({ old: running("0.2.136") }), releases)).toEqual([]);
	expect(canResumeEndedAgent(saved, [project])).toBe(false);
});
