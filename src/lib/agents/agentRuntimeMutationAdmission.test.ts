// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runAgentRuntimePaneAction } from "@/lib/agents/agentRuntimePaneAction";
import { startStoppedAgentRuntime } from "@/lib/agents/agentRuntimeStart";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import {
	type AgentRuntimeTransitionRequest,
	switchAgentRuntimeCredential,
	transitionAgentRuntime,
} from "@/lib/agents/agentRuntimeTransitionAction";
import type { TauriCoreModule } from "@/lib/ipc/core";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendRouteV1 } from "@/lib/ipc/dureBackendRoute";
import {
	inspectAgentLaunchSelection,
	resolveAboutActionTarget,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import { durableAppStorage, useStore } from "@/store";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { createRuntimeMutationAdmissionFixture } from "@/test/agentRuntimeMutationAdmissionFixtures";
import {
	agentRuntimeBackendEnvelope,
	agentRuntimeProjectionContext,
	nativeRuntimeReceipt,
} from "@/test/dureAgentRuntimeFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const transport = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<TauriCoreModule>()),
	invoke: transport.invoke,
}));

afterEach(async () => {
	await durableAppStorage.flush();
	transport.invoke.mockReset();
});

describe("runtime changes for an agent without a folder (#3926, #4225)", () => {
	const selected = testDureBackendRouteAuthority("local", "one");
	const named = testDureBackendRouteAuthority("server", "one", "ssh-dev");
	const chatOn = (backendProfileId: string) =>
		agentFixture({
			provider: "claude",
			projectId: "agent-1",
			conversationId: "conversation-1",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId,
				interactionSessionId: "interaction-1",
			},
		});
	const agent = chatOn(named.profileId);
	const context = agentRuntimeProjectionContext();
	const projectionContext = {
		...context,
		workspace: { ...context.workspace, projectId: agent.id },
		project: { ...context.project, projectId: agent.id },
	};
	const stable = {
		...agentRuntimeBackendEnvelope().result,
		state: "stable",
		projectionContext,
	};
	const terminal = (revision: number) =>
		nativeRuntimeReceipt(stable.receipt.executionProfile, revision, "launch-1");
	const change = {
		agentId: agent.id,
		targetInteractionProfile: "preserve",
	} as const;
	const transition = vi.fn();
	const inspect = vi.fn();
	/** The logins the named backend registered on its host. */
	const logins = ["account-a", "account-b"].map((referenceId) => ({
		schemaVersion: 1,
		providerId: "claude",
		referenceId,
		credentialGeneration: `${referenceId}-9`,
	}));
	let authority = named;

	beforeEach(() => {
		useStore.setState({
			agents: [agent],
			projects: [],
			sshHosts: [
				{
					id: "ssh-dev",
					name: "Dev",
					host: "backend.example.test",
					port: 22,
					user: "dure",
					auth: "auto",
				},
			],
			agentRuntimeLaunchPresentation: {},
		});
		authority = named;
		inspect.mockReset().mockReturnValue(stable);
		transition.mockReset().mockImplementation((_, body) => ({
			schemaVersion: 1,
			receipt: {
				...stable.receipt,
				selectionRevision: 2,
				...body.targetLaunchSelection,
			},
		}));
		transport.invoke.mockImplementation(
			async (command, { route, operation, body }) => {
				const target: DureBackendRouteV1 = route;
				const profileId =
					target.kind === "exact"
						? target.authority.profileId
						: target.profileId;
				if (profileId !== named.profileId) {
					if (command === "dure_backend_route_assert") return selected;
					throw new Error("The selected backend has no such Chat");
				}
				if (command === "dure_backend_route_assert") return authority;
				if (operation === "provider_recovery.get")
					return {
						schemaVersion: 1,
						backendId: authority.backend.id,
						backendGeneration: authority.backend.generation,
						routeAuthority: authority,
						result: { schemaVersion: 1, policy: null, profiles: logins },
					};
				if (
					operation !== "agent_runtime.projection.inspect" &&
					operation !== "agent_runtime.transition"
				)
					throw new Error(`Unexpected runtime operation: ${operation}`);
				return {
					schemaVersion: 1,
					backendId: authority.backend.id,
					backendGeneration: authority.backend.generation,
					routeAuthority: authority,
					result:
						operation === "agent_runtime.transition"
							? await transition(route, body)
							: inspect(route),
				};
			},
		);
	});

	it("resumes the stopped Chat on its own backend while another is selected", async () => {
		inspect.mockReturnValue({
			schemaVersion: 1,
			state: "closed",
			agentId: agent.id,
			operationId: "close-1",
			stage: "stopped",
			closedBy: "runtime_stop",
			source: {
				selectionRevision: 1,
				interactionProfile: "structured_protocol",
				launchSelection: { permissionMode: "default" },
			},
			projectionContext,
		});
		await expect(
			startStoppedAgentRuntime(agent.id, named.profileId),
		).resolves.toBe(true);
		expect(inspect).toHaveBeenCalledTimes(2);
		expect(transition).toHaveBeenCalledExactlyOnceWith(
			{ kind: "exact", authority: named },
			expect.objectContaining({
				expectedSourceRevision: 1,
				targetInteractionProfile: "structured_protocol",
			}),
		);
		expect(useStore.getState().agents[0].started).toBe(true);
	});

	it("lets About change effort on the Chat's backend while another is selected", async () => {
		const { agents, projects, sshHosts } = useStore.getState();
		expect(
			resolveAboutActionTarget({
				agent,
				agents,
				projects,
				sshHosts,
				requireTransitionRoute: true,
			}),
		).toEqual({ kind: "resolved", backendProfileId: named.profileId });
		const source = await inspectAgentLaunchSelection(agent.id, named.profileId);
		expect(source?.routeAuthority).toEqual(named);
		await expect(
			updateAgentLaunchSelection(agent.id, "effort", "high", {
				backendProfileId: named.profileId,
				expectedRouteAuthority: source?.routeAuthority,
			}),
		).resolves.toEqual({});
		expect(transition).toHaveBeenCalledExactlyOnceWith(
			{ kind: "exact", authority: named },
			expect.objectContaining({
				expectedSourceRevision: 1,
				targetLaunchSelection: { effort: "high", permissionMode: "default" },
			}),
		);
		expect(
			useStore.getState().agentRuntimeLaunchPresentation[agent.id],
		).toMatchObject({
			routeAuthority: named,
			selectionRevision: 2,
			launchSelection: { effort: "high" },
		});
	});

	it("edits the Terminal another client already switched to on the Chat's backend", async () => {
		inspect.mockReturnValue({ ...stable, receipt: terminal(1) });
		transition.mockReturnValue({
			schemaVersion: 1,
			receipt: { ...terminal(2), effort: "high" },
		});
		await expect(
			transitionAgentRuntime({
				...change,
				targetLaunchSelectionUpdate: (source) => ({
					...source,
					effort: "high",
				}),
			}),
		).resolves.toMatchObject({
			interactionProfile: "native_cli",
			selectionRevision: 2,
		});
		expect(transition).toHaveBeenCalledExactlyOnceWith(
			{ kind: "exact", authority: named },
			expect.objectContaining({
				expectedSourceRevision: 1,
				targetInteractionProfile: "native_cli",
				targetLaunchSelection: { effort: "high", permissionMode: "default" },
			}),
		);
	});

	it("accepts a Terminal projected by pane recovery before the switch receipt arrives", async () => {
		const receipt = terminal(2);
		transition.mockImplementationOnce(async () => {
			inspect.mockReturnValue({ ...stable, receipt });
			const recovered = await createDureAgentRuntimeClient({
				profileId: named.profileId,
			}).inspectExact(agent.id, named);
			if (recovered.state !== "stable") throw new Error("Expected a Terminal");
			projectAgentRuntimeTransition(agent.id, recovered);
			return { schemaVersion: 1, receipt };
		});
		await expect(
			transitionAgentRuntime({
				...change,
				backendProfileId: named.profileId,
				targetInteractionProfile: "native_cli",
			}),
		).resolves.toMatchObject({
			interactionProfile: "native_cli",
			selectionRevision: 2,
		});
		expect(transition).toHaveBeenCalledOnce();
		expect(useStore.getState().agents[0].runtimeBinding).toMatchObject({
			backendProfileId: named.profileId,
			sessionId: "runtime-native-1",
		});
	});

	it("never falls back to the selected backend when the named profile is unknown", async () => {
		transport.invoke.mockRejectedValueOnce(new Error("unknown profile"));
		await expect(transitionAgentRuntime(change)).rejects.toThrow(
			"unknown profile",
		);
		expect(transport.invoke).toHaveBeenCalledExactlyOnceWith(
			"dure_backend_route_assert",
			{
				route: { kind: "selected", profileId: named.profileId },
			},
		);
		expect(transition).not.toHaveBeenCalled();
	});

	it("keeps an unreachable Chat on its named backend", async () => {
		inspect.mockImplementationOnce(() => {
			throw new Error("unreachable");
		});
		await expect(transitionAgentRuntime(change)).rejects.toThrow("unreachable");
		expect(inspect).toHaveBeenCalledExactlyOnceWith({
			kind: "exact",
			authority: named,
		});
		expect(transition).not.toHaveBeenCalled();
	});

	it("refuses a new generation of the named backend before dispatch", async () => {
		const onSourceProjection = vi.fn(() => {
			authority = testDureBackendRouteAuthority(
				"server",
				"two",
				named.profileId,
			);
		});
		await expect(
			transitionAgentRuntime(change, { onSourceProjection }),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(onSourceProjection).toHaveBeenCalledOnce();
		expect(transition).not.toHaveBeenCalled();
	});

	it("refuses a change by ID if the Chat now names a different backend", async () => {
		await expect(
			transitionAgentRuntime(change, {
				onSourceProjection: () => {
					useStore.setState({ agents: [chatOn(selected.profileId)] });
				},
			}),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(transition).not.toHaveBeenCalled();
	});

	describe("as a Terminal", () => {
		const terminalOn = (backendProfileId?: string) =>
			managedAgentFixture({
				provider: "claude",
				projectId: agent.id,
				sessionId: "runtime-native-1",
				sessionKind: "ssh",
				conversationId: "conversation-1",
				runtimeBinding: {
					schemaVersion: 1,
					runtime: "hmux_managed_v1",
					source: "ssh",
					hostId: "ssh-dev",
					sessionId: "runtime-native-1",
					workspaceId: "workspace-1",
					createIdempotencyKey: "launch-1",
					commandBridgeNonce: "bridge-1",
					stopFence: stopFenceFixture(),
					...(backendProfileId ? { backendProfileId } : {}),
				},
			});
		const edit: AgentRuntimeTransitionRequest = {
			...change,
			targetLaunchSelectionUpdate: (source) => ({
				...source,
				model: "sonnet",
			}),
		};

		beforeEach(() => {
			useStore.setState({ agents: [terminalOn(named.profileId)] });
			inspect.mockReturnValue({ ...stable, receipt: terminal(1) });
			transition.mockImplementation((_, body) => ({
				schemaVersion: 1,
				receipt: { ...terminal(2), ...body.targetLaunchSelection },
			}));
		});

		it.each([undefined, named.profileId])(
			"goes back to Chat on its own backend, asked for on %s",
			async (backendProfileId) => {
				transition.mockReturnValue({
					schemaVersion: 1,
					receipt: { ...stable.receipt, selectionRevision: 2 },
				});
				await expect(
					transitionAgentRuntime({
						agentId: agent.id,
						backendProfileId,
						targetInteractionProfile: "structured_protocol",
					}),
				).resolves.toMatchObject({ interactionProfile: "structured_protocol" });
				expect(transition).toHaveBeenCalledExactlyOnceWith(
					{ kind: "exact", authority: named },
					expect.objectContaining({
						expectedSourceRevision: 1,
						targetInteractionProfile: "structured_protocol",
					}),
				);
				const [chat] = useStore.getState().agents;
				expect(chat.runtimeBinding).toBeUndefined();
				expect(chat.interactionProfile).toMatchObject({
					backendProfileId: named.profileId,
				});
			},
		);

		it("lets About change the model on the Terminal's backend", async () => {
			const { agents, projects, sshHosts } = useStore.getState();
			expect(
				resolveAboutActionTarget({
					agent: agents[0],
					agents,
					projects,
					sshHosts,
					requireTransitionRoute: true,
				}),
			).toEqual({ kind: "resolved", backendProfileId: named.profileId });
			await expect(
				updateAgentLaunchSelection(agent.id, "model", "sonnet", {
					backendProfileId: named.profileId,
					expectedRouteAuthority: named,
				}),
			).resolves.toEqual({});
			expect(transition).toHaveBeenCalledExactlyOnceWith(
				{ kind: "exact", authority: named },
				expect.objectContaining({
					targetInteractionProfile: "native_cli",
					targetLaunchSelection: {
						model: "sonnet",
						permissionMode: "default",
					},
				}),
			);
		});

		it("switches to a login its own backend registered", async () => {
			const executionProfile = {
				kind: "credential_reference" as const,
				reference_id: "account-b",
				credential_generation: "account-b-9",
			};
			transition.mockReturnValue({
				schemaVersion: 1,
				receipt: nativeRuntimeReceipt(executionProfile, 2, "launch-2"),
			});
			await switchAgentRuntimeCredential(agent.id, "account-b");
			expect(transition).toHaveBeenCalledExactlyOnceWith(
				{ kind: "exact", authority: named },
				expect.objectContaining({ targetExecutionProfile: executionProfile }),
			);
			expect(useStore.getState().agents[0]).toMatchObject({
				credentialId: "account-b",
				runtimeBinding: { backendProfileId: named.profileId },
			});
		});

		it("resumes on its own backend after its person stopped it", async () => {
			inspect.mockReturnValue({
				schemaVersion: 1,
				state: "closed",
				agentId: agent.id,
				operationId: "close-1",
				stage: "stopped",
				closedBy: "runtime_stop",
				source: {
					selectionRevision: 1,
					interactionProfile: "native_cli",
					launchSelection: { permissionMode: "default" },
				},
				projectionContext,
			});
			await expect(
				startStoppedAgentRuntime(agent.id, named.profileId),
			).resolves.toBe(true);
			expect(transition).toHaveBeenCalledExactlyOnceWith(
				{ kind: "exact", authority: named },
				expect.objectContaining({ targetInteractionProfile: "native_cli" }),
			);
		});

		it("reads an older local binding on this computer's backend, whichever is selected", async () => {
			useStore.setState({
				agents: [
					managedAgentFixture({
						provider: "claude",
						projectId: agent.id,
						runtimeBinding: managedBindingFixture(),
					}),
				],
			});
			transport.invoke.mockRejectedValue(new Error("stop here"));
			await expect(transitionAgentRuntime(edit)).rejects.toThrow("stop here");
			expect(transport.invoke).toHaveBeenLastCalledWith(
				"dure_backend_route_assert",
				{ route: { kind: "selected", profileId: "local" } },
			);
		});

		it("refuses an SSH binding without a recorded backend before asking any", async () => {
			useStore.setState({ agents: [terminalOn()] });
			await expect(transitionAgentRuntime(edit)).rejects.toThrow(
				"client_agent_runtime_transition_conflict",
			);
			expect(transport.invoke).not.toHaveBeenCalled();
		});

		it("never falls back to the selected backend when the recorded profile is unknown", async () => {
			transport.invoke.mockRejectedValueOnce(new Error("unknown profile"));
			await expect(transitionAgentRuntime(edit)).rejects.toThrow(
				"unknown profile",
			);
			expect(transport.invoke).toHaveBeenCalledExactlyOnceWith(
				"dure_backend_route_assert",
				{ route: { kind: "selected", profileId: named.profileId } },
			);
		});

		it("stays on its recorded backend while that is unreachable", async () => {
			inspect.mockImplementationOnce(() => {
				throw new Error("unreachable");
			});
			await expect(transitionAgentRuntime(edit)).rejects.toThrow("unreachable");
			expect(inspect).toHaveBeenCalledExactlyOnceWith({
				kind: "exact",
				authority: named,
			});
			expect(transition).not.toHaveBeenCalled();
		});

		it("refuses a new generation of the recorded backend before dispatch", async () => {
			const onSourceProjection = vi.fn(() => {
				authority = testDureBackendRouteAuthority(
					"server",
					"two",
					named.profileId,
				);
			});
			await expect(
				transitionAgentRuntime(edit, { onSourceProjection }),
			).rejects.toThrow("client_agent_runtime_transition_conflict");
			expect(onSourceProjection).toHaveBeenCalledOnce();
			expect(transition).not.toHaveBeenCalled();
		});

		it("refuses a change if the Terminal now records a different backend", async () => {
			const onSourceProjection = vi.fn(() => {
				useStore.setState({ agents: [terminalOn("ssh-other")] });
			});
			await expect(
				transitionAgentRuntime(edit, { onSourceProjection }),
			).rejects.toThrow("client_agent_runtime_transition_conflict");
			expect(onSourceProjection).toHaveBeenCalledOnce();
			expect(transition).not.toHaveBeenCalled();
		});
	});
});

describe("runtime mutation source admission", () => {
	it.each([
		[
			"launch selection",
			() =>
				transitionAgentRuntime({
					agentId: "agent-1",
					targetInteractionProfile: "preserve",
					targetLaunchSelectionUpdate: (source) => ({
						...source,
						model: "sonnet",
					}),
				}),
		],
		[
			"named pane",
			() =>
				runAgentRuntimePaneAction((sourceStopPolicy) =>
					transitionAgentRuntime({
						agentId: "agent-1",
						targetInteractionProfile: "native_cli",
						sourceStopPolicy,
					}).then(() => undefined),
				),
		],
		[
			"credential switch",
			() => switchAgentRuntimeCredential("agent-1", null),
		],
	] as const)(
		"refuses a stale source for %s before mutation or credential preparation",
		async (_, action) => {
			const fixture = createRuntimeMutationAdmissionFixture();
			transport.invoke.mockImplementation(fixture.handleRequest);
			useStore.setState(fixture.state);
			await expect(action()).rejects.toThrow(
				"client_agent_runtime_transition_conflict",
			);
			expect(fixture.requests).toEqual(["agent_runtime.projection.inspect"]);
			expect(useStore.getState().agents[0]).toBe(fixture.agent);
			expect(
				useStore.getState().agentRuntimeLaunchPresentation["agent-1"],
			).toBe(fixture.current);
		},
	);

	it("still converges a late committed observation without erasing newer user work", async () => {
		const fixture = createRuntimeMutationAdmissionFixture();
		transport.invoke.mockImplementation(fixture.handleRequest);
		useStore.setState(fixture.state);
		const observation = await createDureAgentRuntimeClient({
			profileId: "local",
		}).inspect("agent-1");
		if (observation.state !== "stable")
			throw new Error("Expected stable fixture");
		expect(projectAgentRuntimeTransition("agent-1", observation)).toBe(
			fixture.current,
		);
		expect(useStore.getState().agents[0]).toBe(fixture.agent);
		expect(fixture.requests).toEqual(["agent_runtime.projection.inspect"]);
	});

	it.each([2, 3])(
		"admits source revision %s against revision 2",
		async (revision) => {
			const fixture = createRuntimeMutationAdmissionFixture(revision);
			transport.invoke.mockImplementation(fixture.handleRequest);
			useStore.setState(fixture.state);
			await expect(
				transitionAgentRuntime({
					agentId: "agent-1",
					targetInteractionProfile: "native_cli",
				}),
			).resolves.toMatchObject({ selectionRevision: revision + 1 });
			expect(fixture.requests).toEqual([
				"agent_runtime.projection.inspect",
				"agent_runtime.transition",
			]);
		},
	);
});
