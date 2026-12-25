import { afterEach, describe, expect, it, vi } from "vitest";
import {
	AmbiguousAgentRuntimeTargetError,
	resolveBackendAgentTarget,
} from "@/lib/agents/agentBackendProfile";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	aboutKeptChange,
	inspectAgentLaunchSelection,
	resolveAboutActionTarget,
	resolveAboutLaunchFacts,
	resolveAboutSummary,
	stopAndKeepAgent,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type {
	Agent,
	AgentRuntimeBindingV1,
	DeferredCredentialSwitchIntentV1,
	Project,
} from "@/types";

type ManagedSshBinding = Extract<
	AgentRuntimeBindingV1,
	{ runtime: "hmux_managed_v1"; source: "ssh" }
>;

function sshBindingFixture(
	patch: Partial<ManagedSshBinding> = {},
): ManagedSshBinding {
	return {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: "ssh-dev",
		sessionId: "sess-remote",
		workspaceId: "ws-remote",
		createIdempotencyKey: "create-remote-1",
		commandBridgeNonce: "nonce-remote-1",
		...patch,
	};
}

const AGENT: Agent = {
	id: "agent-a",
	name: "login-fix",
	provider: "claude",
	projectId: "proj-1",
	sessionId: "sess-a",
	sessionKind: "pty",
	worktreePath: "/repo/.worktrees/login-fix",
	branch: "agent/login-fix",
};

const LOCAL_AUTHORITY = testDureBackendRouteAuthority("local", "gen-local");
const REMOTE_AUTHORITY = testDureBackendRouteAuthority(
	"ssh-dev",
	"gen-remote",
	"ssh-dev",
);

/** A change the app's queue keeps for a working agent on this computer. */
function keptIntent(
	patch: Partial<DeferredCredentialSwitchIntentV1> = {},
): DeferredCredentialSwitchIntentV1 {
	return {
		schemaVersion: 1,
		requestId: "kept-1",
		sourceSessionId: "sess-a",
		sourceWorkspaceId: "workspace-1",
		sourceConversationId: "conversation-1",
		sourceCredentialId: null,
		sourceCreateIdempotencyKey: "create-1",
		sourceCredentialGeneration: null,
		sourceTerminalEpoch: "terminal-1",
		sourceSelectionRevision: 7,
		baselineRuntimeRevision: "2",
		baselineTurnCompletedCount: "0",
		panelId: "agent:agent-a",
		requestedAtMs: 1,
		targetCredentialId: null,
		targetCredentialDirectory: null,
		targetLaunchSelection: {
			model: "claude-sonnet-4-6",
			effort: "high",
			permissionMode: "default",
		},
		...patch,
	};
}

afterEach(() => {
	useStore.setState({
		agents: [],
		projects: [],
		agentRuntimeLaunchPresentation: {},
	});
});

describe("resolveAboutSummary", () => {
	it("prefers the GitHub issue title, falls back to the claim note, and omits when unknown", () => {
		expect(
			resolveAboutSummary({
				claim: {
					repository: "/repo/.git",
					holder: "h1",
					note: "Local note",
					paths: [],
				},
				issue: {
					number: 412,
					title: "Say what went wrong when sign-in fails",
					closed: false,
				},
			}),
		).toBe("Say what went wrong when sign-in fails");

		expect(
			resolveAboutSummary({
				claim: {
					repository: "/repo/.git",
					holder: "h1",
					note: "Local note",
					paths: [],
				},
				issue: null,
			}),
		).toBe("Local note");

		expect(resolveAboutSummary({})).toBeUndefined();
	});
});

describe("resolveAboutLaunchFacts", () => {
	it("returns editable Model and Effort pickers from backend selection and catalog without a pane", () => {
		const facts = resolveAboutLaunchFacts({
			provider: "claude",
			selection: { model: "claude-opus-4-6", effort: "high" },
			catalog: {
				models: [
					{
						value: "claude-opus-4-6",
						displayName: "Opus 4.6",
						supportsEffort: true,
						supportedEffortLevels: ["low", "medium", "high"],
					},
					{
						value: "claude-sonnet-4-6",
						displayName: "Sonnet 4.6",
						supportsEffort: true,
						supportedEffortLevels: ["low", "medium", "high"],
					},
				],
			},
			editable: true,
		});
		expect(facts.model).toMatchObject({
			display: "Opus 4.6",
			editable: true,
			checkedValue: "claude-opus-4-6",
		});
		expect(facts.model?.options.map((option) => option.label)).toEqual([
			t("agents.quickDispatch.autoModel"),
			"Opus 4.6",
			"Sonnet 4.6",
		]);
		expect(facts.effort).toMatchObject({
			display: "High",
			editable: true,
			checkedValue: "high",
		});
	});

	it("renders read-only plain text when not backend-editable and omits unknown facts", () => {
		const facts = resolveAboutLaunchFacts({
			provider: "claude",
			selection: { model: "claude-opus-4-6", effort: "high" },
			editable: false,
		});
		expect(facts.model).toMatchObject({
			display: "Opus 4.6",
			editable: false,
		});
		expect(facts.effort).toMatchObject({
			display: "High",
			editable: false,
		});

		expect(
			resolveAboutLaunchFacts({ provider: "claude", editable: false }),
		).toEqual({});
	});
});

describe("inspectAgentLaunchSelection & updateAgentLaunchSelection", () => {
	it("reads committed launchSelection and routeAuthority from a stable or closed backend runtime", async () => {
		const inspect = vi
			.fn()
			.mockResolvedValueOnce({
				state: "stable",
				routeAuthority: LOCAL_AUTHORITY,
				launchSelection: {
					model: "claude-opus-4-6",
					effort: "high",
					permissionMode: "default",
				},
			})
			.mockResolvedValueOnce({
				state: "closed",
				routeAuthority: REMOTE_AUTHORITY,
				source: {
					selectionRevision: 2,
					interactionProfile: "native_cli",
					launchSelection: {
						model: "claude-sonnet-4-6",
						effort: null,
						permissionMode: "default",
					},
				},
			});
		const createClient = vi.fn().mockReturnValue({ inspect });

		expect(
			await inspectAgentLaunchSelection("agent-a", "local", createClient as never),
		).toEqual({
			routeAuthority: LOCAL_AUTHORITY,
			launchSelection: {
				model: "claude-opus-4-6",
				effort: "high",
				permissionMode: "default",
			},
		});
		expect(
			await inspectAgentLaunchSelection(
				"agent-a",
				"ssh-dev",
				createClient as never,
			),
		).toEqual({
			routeAuthority: REMOTE_AUTHORITY,
			launchSelection: {
				model: "claude-sonnet-4-6",
				effort: null,
				permissionMode: "default",
			},
		});
	});

	const remoteProject: Project = {
		id: "proj-remote",
		name: "dure-remote",
		kind: "ssh",
		sshHostId: "ssh-dev",
		path: "/srv/repo",
		isRepo: true,
	};
	const remoteAgent: Agent = {
		...AGENT,
		projectId: remoteProject.id,
		runtimeBinding: sshBindingFixture({
			backendProfileId: "ssh-dev",
			sessionId: AGENT.sessionId,
		}),
	};
	const localProject: Project = {
		id: AGENT.projectId,
		name: "dure",
		kind: "local",
		path: "/repo",
		isRepo: true,
	};
	const localAgent: Agent = {
		...AGENT,
		runtimeBinding: managedBindingFixture({
			backendProfileId: "local",
			sessionId: AGENT.sessionId,
		}),
	};

	it("asks the launch selection change every surface shares, with the agent's backend, route and pane, and changes only the picked field", async () => {
		useStore.setState({ projects: [remoteProject], agents: [remoteAgent] });
		const request = vi.fn().mockResolvedValue({ outcome: "applied" });
		const outcome = await updateAgentLaunchSelection(
			"agent-a",
			"model",
			"claude-sonnet-4-6",
			{
				backendProfileId: "ssh-dev",
				expectedRouteAuthority: REMOTE_AUTHORITY,
			},
			request as never,
		);
		expect(outcome).toEqual({});
		expect(request).toHaveBeenCalledTimes(1);
		const asked = request.mock.calls[0][0];
		expect(asked).toMatchObject({
			agentId: "agent-a",
			backendProfileId: "ssh-dev",
			expectedRouteAuthority: REMOTE_AUTHORITY,
			panelId: "agent:agent-a",
		});
		expect(
			asked.update({
				model: "claude-opus-4-6",
				effort: "high",
				permissionMode: "default",
			}),
		).toEqual({
			model: "claude-sonnet-4-6",
			effort: "high",
			permissionMode: "default",
		});
	});

	it("reports no failure when a working agent's change is kept for later", async () => {
		useStore.setState({ projects: [localProject], agents: [localAgent] });
		const request = vi.fn().mockResolvedValue({ outcome: "pending" });
		expect(
			await updateAgentLaunchSelection(
				"agent-a",
				"effort",
				"low",
				{ backendProfileId: "local" },
				request as never,
			),
		).toEqual({});
	});

	it("says the session is active only when the change could be neither applied nor kept", async () => {
		useStore.setState({ projects: [remoteProject], agents: [remoteAgent] });
		const busy = new DureAgentRuntimeSourceActiveError(
			new DureBackendRequestError("agent_runtime_source_busy", "busy", {
				kind: "operation",
				disposition: "terminal",
			}),
			4,
		);
		const outcome = await updateAgentLaunchSelection(
			"agent-a",
			"model",
			"claude-sonnet-4-6",
			{ backendProfileId: "ssh-dev" },
			vi.fn().mockRejectedValue(busy) as never,
		);
		expect(outcome.error).toBe(t("agents.runtime.sourceActive"));
	});

	it.each([undefined, "source_terminal_epoch_changed"])(
		"never drops a kept change itself, waiting or not applied (%s): the shared change builds on it",
		async (lastError) => {
			const waiting = keptIntent({
				targetCredentialId: "account-b",
				targetCredentialDirectory: "/account-b",
				...(lastError ? { lastError } : {}),
			});
			useStore.setState({
				projects: [localProject],
				agents: [{ ...localAgent, pendingCredentialSwitch: waiting }],
			});
			const request = vi.fn(async () => {
				// Its model and its account are still there for the change to build on.
				expect(useStore.getState().agents[0].pendingCredentialSwitch).toBe(
					waiting,
				);
				return { outcome: "pending" as const };
			});
			expect(
				await updateAgentLaunchSelection(
					"agent-a",
					"effort",
					"low",
					{ backendProfileId: "local" },
					request as never,
				),
			).toEqual({});
			expect(request).toHaveBeenCalledTimes(1);
			expect(useStore.getState().agents[0].pendingCredentialSwitch).toBe(
				waiting,
			);
		},
	);

	it("surfaces a clear message when the change declines an ambiguous target", async () => {
		useStore.setState({ projects: [remoteProject], agents: [remoteAgent] });
		const outcome = await updateAgentLaunchSelection(
			"agent-a",
			"model",
			"claude-sonnet-4-6",
			{ backendProfileId: "ssh-dev" },
			vi.fn().mockRejectedValue(new AmbiguousAgentRuntimeTargetError()) as never,
		);
		expect(outcome).toEqual({
			error: t("work.side.about.duplicateTarget"),
			errorTitle: "client_agent_runtime_transition_conflict",
		});
	});

	it("surfaces a clear message when two entries match the agent on one computer", async () => {
		useStore.setState({
			projects: [remoteProject],
			agents: [remoteAgent, { ...remoteAgent, sessionId: "sess-a-2" }],
		});
		const request = vi.fn();
		const outcome = await updateAgentLaunchSelection(
			"agent-a",
			"model",
			"claude-sonnet-4-6",
			{ backendProfileId: "ssh-dev" },
			request as never,
		);
		expect(outcome).toEqual({
			error: t("work.side.about.duplicateTarget"),
			errorTitle: "client_agent_runtime_transition_conflict",
		});
		expect(request).not.toHaveBeenCalled();
	});
});

describe("a change kept for a working agent", () => {
	it("is the settings change the pane's pills show, with its failure", () => {
		expect(aboutKeptChange({})).toBeUndefined();
		expect(aboutKeptChange({ pendingCredentialSwitch: keptIntent() })).toEqual(
			{
				requestId: "kept-1",
				selection: {
					model: "claude-sonnet-4-6",
					effort: "high",
					permissionMode: "default",
				},
				error: undefined,
			},
		);
		expect(
			aboutKeptChange({
				pendingCredentialSwitch: keptIntent({
					lastError: "source_terminal_epoch_changed",
				}),
			})?.error,
		).toBe("source_terminal_epoch_changed");
	});

	it("leaves an account switch alone to the account row", () => {
		expect(
			aboutKeptChange({
				pendingCredentialSwitch: keptIntent({
					targetLaunchSelection: undefined,
					targetCredentialId: "account-1",
					targetCredentialDirectory: "/account-1",
				}),
			}),
		).toBeUndefined();
	});

	it("leaves a change the backend already admitted to the account row", () => {
		expect(
			aboutKeptChange({
				pendingCredentialSwitch: keptIntent({
					lastError: "account_switch_under_way: It finishes once signed in.",
				}),
			}),
		).toBeUndefined();
	});

	it("shows the kept choice on the rows it changes, and only on those", () => {
		const facts = resolveAboutLaunchFacts({
			provider: "claude",
			selection: { model: "claude-opus-4-6", effort: "high" },
			kept: { model: "claude-sonnet-4-6", effort: "high" },
			editable: true,
		});
		expect(facts.model).toMatchObject({
			display: t("agents.account.switchTarget", { name: "Sonnet 4.6" }),
			checkedValue: "claude-sonnet-4-6",
			kept: true,
		});
		expect(facts.effort).toMatchObject({ display: "High" });
		expect(facts.effort?.kept).toBeUndefined();
		// Without a kept change no row is marked.
		expect(
			resolveAboutLaunchFacts({
				provider: "claude",
				selection: { model: "claude-opus-4-6", effort: "high" },
				editable: true,
			}).model?.kept,
		).toBeUndefined();
	});

	it("marks no row while what the agent runs on is unknown", () => {
		const kept = { model: "claude-sonnet-4-6", effort: "high" };
		expect(
			resolveAboutLaunchFacts({ provider: "claude", kept, editable: true }),
		).toEqual(resolveAboutLaunchFacts({ provider: "claude", editable: true }));
	});
});

describe("same agent ID across local and remote hosts", () => {
	const localProject: Project = {
		id: "proj-local",
		name: "dure-local",
		kind: "local",
		path: "/repo",
		isRepo: true,
	};
	const remoteProject: Project = {
		id: "proj-remote",
		name: "dure-remote",
		kind: "ssh",
		sshHostId: "ssh-dev",
		path: "/srv/repo",
		isRepo: true,
	};
	const localAgent = agentFixture({
		id: "shared-id",
		name: "local-worker",
		provider: "claude",
		projectId: localProject.id,
		sessionId: "sess-local",
		runtimeBinding: managedBindingFixture({
			source: "local",
			hostId: "local",
			backendProfileId: "local",
			sessionId: "sess-local",
		}),
	});
	const remoteAgent = agentFixture({
		id: "shared-id",
		name: "remote-worker",
		provider: "claude",
		projectId: remoteProject.id,
		sessionId: "sess-remote",
		runtimeBinding: sshBindingFixture({
			hostId: "ssh-dev",
			backendProfileId: "ssh-dev",
			sessionId: "sess-remote",
		}),
	});

	it("resolves by both backend profile and agent ID, and flags ambiguity otherwise", () => {
		expect(
			resolveBackendAgentTarget(
				[localAgent, remoteAgent],
				[localProject, remoteProject],
				"shared-id",
				"ssh-dev",
			),
		).toEqual({ kind: "match", agent: remoteAgent });
		expect(
			resolveBackendAgentTarget(
				[localAgent, remoteAgent],
				[localProject, remoteProject],
				"shared-id",
				"local",
			),
		).toEqual({ kind: "match", agent: localAgent });
		expect(
			resolveBackendAgentTarget(
				[localAgent, remoteAgent],
				[localProject, remoteProject],
				"shared-id",
			),
		).toEqual({ kind: "ambiguous", candidates: [localAgent, remoteAgent] });
	});

	it("asks for the computer when profile is missing and distinct candidate computers exist, and declines true duplicates", () => {
		const sshHosts = [{ id: "ssh-dev", name: "Dev Box", host: "dev.example" }];
		const missingProfileAgent: Agent = {
			...remoteAgent,
			runtimeBinding: sshBindingFixture({
				hostId: "ssh-dev",
				sessionId: "sess-missing",
				workspaceId: "ws-remote",
			}),
		};

		// Missing profile + distinct candidate computers -> ask the person which computer in Work.
		expect(
			resolveAboutActionTarget({
				agent: missingProfileAgent,
				agents: [localAgent, remoteAgent, missingProfileAgent],
				projects: [localProject, remoteProject],
				sshHosts,
				requireTransitionRoute: true,
			}),
		).toEqual({
			kind: "choose_computer",
			choices: [
				{
					backendProfileId: "local",
					label: t("common.backend.thisComputer"),
				},
				{ backendProfileId: "ssh-dev", label: "Dev Box" },
			],
		});

		// Choosing one of those computers resolves uniquely to that computer.
		expect(
			resolveAboutActionTarget({
				agent: missingProfileAgent,
				agents: [localAgent, remoteAgent, missingProfileAgent],
				projects: [localProject, remoteProject],
				sshHosts,
				overrideBackendProfileId: "ssh-dev",
				requireTransitionRoute: true,
			}),
		).toEqual({ kind: "resolved", backendProfileId: "ssh-dev" });

		// True duplicate of the same (backendProfileId, agentId) pair -> decline without first match.
		expect(
			resolveAboutActionTarget({
				agent: remoteAgent,
				agents: [
					localAgent,
					remoteAgent,
					{ ...remoteAgent, sessionId: "sess-remote-2" },
				],
				projects: [localProject, remoteProject],
				sshHosts,
				requireTransitionRoute: true,
			}),
		).toEqual({ kind: "duplicate_target" });

		// Unique legacy local agent with no runtimeBinding: non-editable for transitions,
		// yet uniquely resolved to "local" for read-only cached facts.
		const legacyLocal: Agent = {
			...AGENT,
			id: "legacy-local-1",
			projectId: localProject.id,
		};
		expect(
			resolveAboutActionTarget({
				agent: legacyLocal,
				agents: [legacyLocal],
				projects: [localProject, remoteProject],
				sshHosts,
				requireTransitionRoute: true,
			}),
		).toEqual({ kind: "unavailable" });
		expect(
			resolveAboutActionTarget({
				agent: legacyLocal,
				agents: [legacyLocal],
				projects: [localProject, remoteProject],
				sshHosts,
				requireTransitionRoute: false,
			}),
		).toEqual({ kind: "resolved", backendProfileId: "local" });

		// Missing profile when candidates include a same-computer duplicate -> still decline.
		expect(
			resolveAboutActionTarget({
				agent: missingProfileAgent,
				agents: [
					localAgent,
					remoteAgent,
					{ ...remoteAgent, sessionId: "sess-remote-2" },
					missingProfileAgent,
				],
				projects: [localProject, remoteProject],
				sshHosts,
				requireTransitionRoute: true,
			}),
		).toEqual({ kind: "duplicate_target" });
	});

	it("projects a remote transition without overwriting the local agent sharing the same ID", () => {
		useStore.setState({
			agents: [localAgent, remoteAgent],
			projects: [localProject, remoteProject],
			agentRuntimeLaunchPresentation: {},
		});

		projectAgentRuntimeTransition(
			"shared-id",
			{
				agentId: "shared-id",
				providerId: "claude",
				interactionProfile: "native_cli",
				executionProfile: { kind: "provider_default" },
				selectionRevision: 4,
				sessionId: "sess-remote-2",
				workspaceId: "ws-remote",
				launchIdempotencyKey: "launch-remote-2",
				stopFence: stopFenceFixture({ terminalEpoch: "epoch-remote-2" }),
				providerConversationRef: null,
				launchSelection: {
					model: "claude-sonnet-4-6",
					effort: "low",
					permissionMode: "default",
				},
				backend: { id: "ssh-dev", generation: "gen-remote" },
				backendProfileId: "ssh-dev",
				routeAuthority: REMOTE_AUTHORITY,
			},
			"ssh-dev",
		);

		const agents = useStore.getState().agents;
		expect(agents).toHaveLength(2);
		expect(agents[0]).toBe(localAgent);
		expect(agents[0].sessionId).toBe("sess-local");
		expect(agents[1].sessionId).toBe("sess-remote-2");
		expect(agents[1].runtimeBinding).toMatchObject({
			source: "ssh",
			hostId: "ssh-dev",
			backendProfileId: "ssh-dev",
		});
	});
});

describe("stopAndKeepAgent", () => {
	it("inspects the backend runtime and calls agent_runtime.stop with the exact route authority", async () => {
		const inspect = vi.fn().mockResolvedValue({
			state: "active",
			routeAuthority: LOCAL_AUTHORITY,
		});
		const stop = vi.fn().mockResolvedValue(undefined);
		const createClient = vi.fn().mockReturnValue({ inspect, stop });

		const result = await stopAndKeepAgent(AGENT, createClient as never);

		expect(result).toEqual({ alreadyStopped: false });
		expect(createClient).toHaveBeenCalledWith({ profileId: "local" });
		expect(inspect).toHaveBeenCalledWith("agent-a");
		expect(stop).toHaveBeenCalledWith("agent-a", LOCAL_AUTHORITY);
	});

	it("targets the remote backend when stopping a remote agent and refuses an SSH agent with no backend profile", async () => {
		const inspect = vi.fn().mockResolvedValue({
			state: "active",
			routeAuthority: REMOTE_AUTHORITY,
		});
		const stop = vi.fn().mockResolvedValue(undefined);
		const createClient = vi.fn().mockReturnValue({ inspect, stop });

		const remoteWithProfile: Agent = {
			...AGENT,
			runtimeBinding: sshBindingFixture({
				hostId: "ssh-dev",
				backendProfileId: "ssh-dev",
				sessionId: "sess-remote",
			}),
		};
		await stopAndKeepAgent(remoteWithProfile, createClient as never);
		expect(createClient).toHaveBeenCalledWith({ profileId: "ssh-dev" });
		expect(stop).toHaveBeenCalledWith("agent-a", REMOTE_AUTHORITY);

		const remoteWithoutProfile: Agent = {
			...AGENT,
			runtimeBinding: sshBindingFixture({
				hostId: "ssh-dev",
				sessionId: "sess-remote",
				workspaceId: "ws-remote",
			}),
		};
		await expect(
			stopAndKeepAgent(remoteWithoutProfile, createClient as never),
		).rejects.toThrow(AmbiguousAgentRuntimeTargetError);
	});

	it("no-ops when the runtime is already closed", async () => {
		const inspect = vi.fn().mockResolvedValue({ state: "closed" });
		const stop = vi.fn();
		const createClient = vi.fn().mockReturnValue({ inspect, stop });

		const result = await stopAndKeepAgent(AGENT, createClient as never);
		expect(result).toEqual({ alreadyStopped: true });
		expect(stop).not.toHaveBeenCalled();
	});
});
