import { describe, expect, it } from "vitest";
import type { AgentRuntimeActionProjectionV1 } from "@/lib/agents/agentRuntimeProfileSwitch";
import { agentRuntimeTransitionStatePatch } from "@/lib/agents/agentRuntimeStoreProjection";
import { useStore } from "@/store";
import { agentPinKey } from "@/lib/agents/agentPin";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { DeferredCredentialSwitchIntentV1 } from "@/types";

function transition(sessionId: string, selectionRevision: number) {
	return {
		routeAuthority: testDureBackendRouteAuthority("backend-a", "generation-a"),
		interactionProfile: "native_cli",
		sessionId,
		selectionRevision,
		launchSelection: { model: null, effort: null, permissionMode: "default" },
	} as AgentRuntimeActionProjectionV1;
}

describe("agent runtime store projection", () => {
	it("keeps the restart on the current presentation alone", () => {
		const agent = agentFixture({ runtimeBinding: managedBindingFixture() });
		const pendingNativeRehost = { state: "applying", operationId: "held-1" } as const;
		const projection = { ...transition(agent.sessionId, 4), state: "stable", pendingNativeRehost } as AgentRuntimeActionProjectionV1;
		const state = { ...useStore.getState(), agents: [agent] };
		const patch = agentRuntimeTransitionStatePatch(state, agent, agent, projection);
		expect(patch.agentRuntimeLaunchPresentation?.[agent.id]).toMatchObject({ pendingNativeRehost });
		expect(patch.agents?.[0]).not.toHaveProperty("pendingNativeRehost");
		const edited = { ...agent, pendingCmd: "next explicit command" };
		const cleared = agentRuntimeTransitionStatePatch(
			{ ...state, ...patch, agents: [edited] }, edited, agent, transition(agent.sessionId, 4),
		);
		expect(cleared.agents?.[0].pendingCmd).toBe(edited.pendingCmd);
		expect(cleared.agentRuntimeLaunchPresentation?.[agent.id].pendingNativeRehost).toBeUndefined();
	});

	// The change a backend keeps for an agent's rest (#3902).
	describe("the change that waits for the agent's rest", () => {
		const kept = {
			changeId: "change-1",
			askedRevision: 4,
			choice: { model: { id: "gpt-6-nova" } },
			askedAtMs: 1_000,
			deadlineMs: 2_000,
		};
		const read = (atRest?: typeof kept) =>
			({
				...transition("session-1", 4),
				state: "stable",
				...(atRest && { atRest }),
			}) as AgentRuntimeActionProjectionV1;
		const projectedAgent = (
			current: ReturnType<typeof agentFixture>,
			projection: AgentRuntimeActionProjectionV1,
		) => {
			const state = {
				...useStore.getState(),
				agents: [current],
				agentRuntimeLaunchPresentation: {},
			};
			// What the projection makes of the agent names no change itself.
			const { atRest: _, ...projected } = current;
			return agentRuntimeTransitionStatePatch(
				state,
				current,
				projected,
				projection,
			).agents?.[0];
		};

		it("is what a read of the backend's projection names", () => {
			const agent = agentFixture({ sessionId: "session-1" });
			expect(projectedAgent(agent, read(kept))?.atRest).toEqual(kept);
		});

		it("is gone when a read names none: it applied, or was removed", () => {
			const agent = agentFixture({ sessionId: "session-1", atRest: kept });
			expect(projectedAgent(agent, read())?.atRest).toBeUndefined();
		});

		it("stays over a receipt, which says nothing of it", () => {
			const agent = agentFixture({ sessionId: "session-1", atRest: kept });
			expect(
				projectedAgent(agent, transition("session-1", 5))?.atRest,
			).toEqual(kept);
		});
	});

	it("keeps the whole Agent snapshot with the newer backend selection", () => {
		const old = agentFixture({ sessionId: "session-old" });
		const current = { ...old, sessionId: "session-new" };
		const state = {
			...useStore.getState(),
			agents: [old],
			agentRuntimeLaunchPresentation: {},
		};
		const committed = {
			...state,
			...agentRuntimeTransitionStatePatch(
				state,
				old,
				current,
				transition("session-new", 4),
			),
		};
		const late = agentRuntimeTransitionStatePatch(
			committed,
			current,
			old,
			transition("session-old", 3),
		);
		expect({ ...committed, ...late }).toEqual(committed);
	});

	it("takes the agent's pin along when another backend runs it now", () => {
		const current = agentFixture({
			id: "a",
			sessionId: "session-old",
			runtimeBinding: managedBindingFixture({ sessionId: "session-old" }),
		});
		const moved = {
			...current,
			sessionId: "session-new",
			runtimeBinding: {
				...managedBindingFixture({ sessionId: "session-new" }),
				backendProfileId: "office",
			},
		};
		const state = {
			...useStore.getState(),
			agents: [current],
			agentRuntimeLaunchPresentation: {},
			pinnedPanes: {
				"desk:term:1": true,
				[agentPinKey("local", "a")]: true,
				[agentPinKey("local", "b")]: true,
			},
		};

		const patch = agentRuntimeTransitionStatePatch(
			state,
			current,
			moved,
			transition("session-new", 4),
		);
		// In the place it had among the pins.
		expect(Object.entries(patch.pinnedPanes ?? {})).toEqual([
			["desk:term:1", true],
			[agentPinKey("office", "a"), true],
			[agentPinKey("local", "b"), true],
		]);

		// The same backend, or an agent that is not pinned: the pins stay as they are.
		expect(
			agentRuntimeTransitionStatePatch(
				state,
				current,
				{ ...current, sessionId: "session-new" },
				transition("session-new", 4),
			),
		).not.toHaveProperty("pinnedPanes");
		expect(
			agentRuntimeTransitionStatePatch(
				{ ...state, pinnedPanes: { "desk:term:1": true } },
				current,
				moved,
				transition("session-new", 4),
			),
		).not.toHaveProperty("pinnedPanes");
	});

	it("clears the change parked for repair when a runtime commits", () => {
		const current = agentFixture({ sessionId: "session-old" });
		const routeAuthority = testDureBackendRouteAuthority(
			"backend-a",
			"generation-a",
		);
		const state = {
			...useStore.getState(),
			agents: [current],
			agentRuntimeLaunchPresentation: {},
			agentRuntimeRepair: {
				[current.id]: {
					operationId: "switch-1",
					failureKind: "credential_unavailable" as const,
					providerCode: "codex_app_server_credential_unavailable",
					routeAuthority,
				},
				"agent-other": {
					operationId: "switch-2",
					failureKind: "launch_failed" as const,
					providerCode: "launch_failed",
					routeAuthority,
				},
			},
		};
		const patch = agentRuntimeTransitionStatePatch(
			state,
			current,
			{ ...current, sessionId: "session-new" },
			transition("session-new", 4),
		);
		expect(Object.keys(patch.agentRuntimeRepair ?? {})).toEqual([
			"agent-other",
		]);
	});

	it("does not replay a committed snapshot over later user choices", () => {
		const current = agentFixture({ sessionId: "session-new" });
		const state = {
			...useStore.getState(),
			agents: [current],
			agentRuntimeLaunchPresentation: {},
		};
		const committed = {
			...state,
			...agentRuntimeTransitionStatePatch(
				state,
				current,
				current,
				transition("session-new", 4),
			),
		};
		const edited = {
			...current,
			pendingCmd: "next explicit command",
			skipPermissions: true,
		};
		const newer = {
			...committed,
			agents: [edited],
			agentActivity: { "agent-1": "working" as const },
		};
		const replay = agentRuntimeTransitionStatePatch(
			newer,
			edited,
			current,
			transition("session-new", 4),
		);
		expect({ ...newer, ...replay }).toEqual(newer);
	});

	it("accepts newly observed conversation identity at the same runtime revision", () => {
		const current = agentFixture({ sessionId: "session-new" });
		const state = {
			...useStore.getState(),
			agents: [current],
			agentRuntimeLaunchPresentation: {},
		};
		const committed = {
			...state,
			...agentRuntimeTransitionStatePatch(
				state,
				current,
				current,
				transition("session-new", 4),
			),
		};
		const observed = { ...current, conversationId: "conversation-learned" };
		const patch = agentRuntimeTransitionStatePatch(
			committed,
			current,
			observed,
			transition("session-new", 4),
		);
		expect({ ...committed, ...patch }.agents[0].conversationId).toBe(
			"conversation-learned",
		);
	});

	it("retires the old terminal records when a replacement generation commits", () => {
		const current = agentFixture({
			id: "agent-1",
			sessionId: "session-old",
			worktreePath: "/repo/.worktrees/agent-1",
		});
		const projected = { ...current, sessionId: "session-new" };
		const state = {
			...useStore.getState(),
			agents: [current],
			sessionCwd: { "session-old": "/repo/old" },
			sessionTitle: { "session-old": "Old generation" },
		};
		const transition = {
			routeAuthority: testDureBackendRouteAuthority(
				"backend-a",
				"generation-a",
			),
			interactionProfile: "native_cli",
			sessionId: "session-new",
			selectionRevision: 4,
			launchSelection: {
				model: "gpt-5.6-sol",
				effort: "high",
				permissionMode: "auto_edit",
			},
		} as AgentRuntimeActionProjectionV1;

		const patch = agentRuntimeTransitionStatePatch(
			state,
			current,
			projected,
			transition,
		);

		expect(patch.agents).toEqual([projected]);
		expect(patch.sessionCwd).toEqual({
			"session-new": "/repo/.worktrees/agent-1",
		});
		expect(patch.sessionTitle).toEqual({});
		expect(patch.agentActivity).toMatchObject({ "agent-1": "connecting" });
		expect(patch.agentRuntimeLaunchPresentation).toEqual({
			"agent-1": {
				ownerKey: expect.any(String),
				routeAuthority: transition.routeAuthority,
				selectionRevision: 4,
				launchSelection: transition.launchSelection,
			},
		});
	});
});

describe("hydrated deferred runtime request", () => {
	it.each([
		[4, "session-old", true],
		[5, "session-old", false],
		[4, "session-new", false],
	] as const)(
		"projects revision %s and %s with pending=%s",
		(revision, sessionId, preserved) => {
			const pendingCredentialSwitch = {
				sourceSelectionRevision: 4,
				requestId: "queued-1",
			} as DeferredCredentialSwitchIntentV1;
			const current = agentFixture({
				sessionId: "session-old",
				pendingCredentialSwitch,
			});
			const projected = {
				...current,
				sessionId,
				pendingCredentialSwitch: undefined,
			};
			const state = {
				...useStore.getState(),
				agents: [current],
				agentRuntimeLaunchPresentation: {},
			};
			const patch = agentRuntimeTransitionStatePatch(
				state,
				current,
				projected,
				transition(sessionId, revision),
			);
			expect(patch.agents?.[0].pendingCredentialSwitch).toEqual(
				preserved ? pendingCredentialSwitch : undefined,
			);
		},
	);
});
