import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CanonicalAddAgentRunPolicy } from "@/lib/agents/addAgentCanonicalRun";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	runCanonicalAddAgentPresenting: vi.fn(),
	ensureManagedAgentRuntime: vi.fn(),
	openAgentPanel: vi.fn(),
	resolveOwnership: vi.fn(),
	resumeExactManagedAgentPane: vi.fn(),
	assertPermit: vi.fn(),
	revalidatePermit: vi.fn(),
	inspectSelectedProjection: vi.fn(),
	inspectStructuredProjectionContext: vi.fn(),
	startFreshManagedAgentPane: vi.fn(),
	ensureRemoteManagedAgentRuntime: vi.fn(),
	resolveRemoteSession: vi.fn(),
	appendPaneRecoveryDiagnostic: vi.fn(),
}));
vi.mock("@/lib/ipc/paneRecoveryDiagnostics", () => ({
	appendPaneRecoveryDiagnostic: mocks.appendPaneRecoveryDiagnostic,
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main-window" }),
}));
vi.mock("@/lib/agents/addAgentCanonicalRun", () => ({
	runCanonicalAddAgentPresenting: mocks.runCanonicalAddAgentPresenting,
}));
vi.mock("@/lib/workspace/dock", () => ({
	resolvePaneById: async (panelId: string) => ({ desktopId: "desktop-1", panelId }),
	openAgentPanel: mocks.openAgentPanel,
}));
vi.mock("@/lib/sessions/managed/managedAgentRuntime", () => ({
	ensureManagedAgentRuntime: mocks.ensureManagedAgentRuntime,
	MANAGED_BOOTSTRAP_GEOMETRY: { columns: 120, rows: 30 },
}));
vi.mock("@/lib/sessions/managed/managedExactConversationResume", () => ({
	resumeExactManagedAgentPane: mocks.resumeExactManagedAgentPane,
}));
vi.mock("@/lib/sessions/managed/managedAgentFreshStart", () => ({
	startFreshManagedAgentPane: mocks.startFreshManagedAgentPane,
}));
vi.mock("@/lib/sessions/launch/remoteManagedAgentRuntime", () => ({
	ensureRemoteManagedAgentRuntime: mocks.ensureRemoteManagedAgentRuntime,
}));
vi.mock("@/lib/hmux/remote/remoteHmuxControllerResolution", () => ({
	resolveRemoteHmuxStandaloneController: mocks.resolveRemoteSession,
}));
vi.mock("@/lib/sessions/managed/managedConversationOwnership", () => ({
	ManagedConversationOwnershipUnavailableError: class extends Error {
		constructor(readonly reason: string) {
			super(reason);
		}
	},
	resolveManagedConversationOwnership: mocks.resolveOwnership,
	assertManagedConversationLaunchPermit: mocks.assertPermit,
	revalidateManagedConversationLaunchPermit: mocks.revalidatePermit,
}));
vi.mock("@/lib/agents/agentRuntimeProjectionRecovery", () => ({
	inspectSelectedAgentRuntimeProjection: mocks.inspectSelectedProjection,
	inspectStructuredAgentRuntimeProjectionContext:
		mocks.inspectStructuredProjectionContext,
}));

import { HmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import { ProviderPreflightError } from "@/lib/agents/providerPreflight";
import {
	launchManagedConversationPane,
	launchManagedConversationTargetInSibling,
	launchPreparedManagedConversationPane,
	ManagedConversationAlreadyActiveError,
	ManagedConversationPresentedInBackgroundError,
	managedConversationLaunchFailureMessage,
	recoverExitedManagedConversationPane,
} from "@/lib/sessions/managed/managedConversationLaunch";
import { ManagedConversationOwnershipUnavailableError } from "@/lib/sessions/managed/managedConversationOwnership";
import { useContinuedConversations } from "@/lib/sessions/recovery/continuedConversations";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const routeAuthority = testDureBackendRouteAuthority(
	"dure-local",
	"generation-1",
	"local",
);

function sourceAgent(patch: Partial<Agent> = {}): Agent {
	return managedAgentFixture({
		id: "agent-source",
		name: "pixel",
		displayName: "Pixel",
		provider: "codex",
		projectId: "project-1",
		worktreePath: "/repo/.worktrees/pixel",
		branch: "agent/pixel",
		sessionId: "hmux-source",
		runtimeBinding: managedBindingFixture({
			sessionId: "hmux-source",
			workspaceId: "workspace-source",
			createIdempotencyKey: "source-create",
			backendProfileId: "local",
			credentialId: "credential-crispy",
			credentialGeneration: 4,
			stopFence: stopFenceFixture(),
		}),
		executionProfile: {
			kind: "credential_reference",
			reference_id: "credential-crispy",
			credential_generation: "credential-generation-4",
		},
		conversationId: "conversation-live",
		accountId: "credential-crispy",
		credentialId: "credential-crispy",
		started: true,
		...patch,
	});
}

function structuredSource(patch: Partial<Agent> = {}): Agent {
	return sourceAgent({
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-source",
		},
		...patch,
	});
}

function projectionContext(source: Agent) {
	return {
		schemaVersion: 1 as const,
		identity: { kind: "registered" as const },
		agent: {
			agentId: source.id,
			workspaceId: "workspace-source",
			providerId: source.provider,
		},
		workspace: {
			workspaceId: "workspace-source",
			projectId: "project-1",
			rootPath: source.worktreePath,
		},
		project: { projectId: "project-1", rootPath: "/repo" },
	};
}

function stableStructuredProjection(source: Agent) {
	const profile = source.interactionProfile;
	if (profile?.kind !== "structured_protocol") {
		throw new Error("expected structured source");
	}
	return {
		state: "stable" as const,
		agentId: source.id,
		backend: routeAuthority.backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
		selectionRevision: 4,
		providerId: source.provider,
		executionProfile: source.executionProfile ?? {
			kind: "provider_default" as const,
		},
		providerConversationRef: source.conversationId ?? null,
		launchSelection: {
			model: "gpt-5.6-sol",
			effort: "high",
			permissionMode: "skip_permissions" as const,
		},
		interactionProfile: "structured_protocol" as const,
		interactionSessionId: profile.interactionSessionId,
		projectionContext: projectionContext(source),
	};
}

function stableNativeProjection(source: Agent) {
	const binding = source.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || !binding.stopFence) {
		throw new Error("expected fenced native source");
	}
	return {
		state: "stable" as const,
		agentId: source.id,
		backend: routeAuthority.backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
		selectionRevision: 4,
		providerId: source.provider,
		executionProfile: source.executionProfile ?? {
			kind: "provider_default" as const,
		},
		providerConversationRef: source.conversationId ?? null,
		launchSelection: {
			model: null,
			effort: null,
			permissionMode: "default" as const,
		},
		interactionProfile: "native_cli" as const,
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
		launchIdempotencyKey: binding.createIdempotencyKey ?? null,
		stopFence: binding.stopFence,
		projectionContext: projectionContext(source),
	};
}

async function presentCanonicalRun(
	input: CanonicalAddAgentRunPolicy,
	disposition: "pane" | "background" = "pane",
): Promise<{
	run: { agentId: string };
	disposition: "pane" | "background";
}> {
	const source = useStore
		.getState()
		.agents.find(
			(agent) => agent.id === input.existingWorkspace?.sourceAgentId,
		);
	if (!source || !input.existingWorkspace) {
		throw new Error("missing existing workspace source");
	}
	const id = `agent-history-${mocks.runCanonicalAddAgentPresenting.mock.calls.length}`;
	const launched: Agent = {
		...source,
		id,
		name: input.agentName,
		displayName: undefined,
		sessionId: id,
		started: true,
		runtimeBinding: undefined,
		executionProfile: input.existingWorkspace.executionProfile,
		conversationId:
			input.existingWorkspace.providerConversationRef ?? undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: input.existingWorkspace.routeAuthority.profileId,
			interactionSessionId: `interaction-${id}`,
		},
	};
	useStore.setState((state) => ({ agents: [...state.agents, launched] }));
	return { run: { agentId: id }, disposition };
}

beforeEach(() => {
	for (const mock of Object.values(mocks)) mock.mockReset();
	mocks.openAgentPanel.mockReturnValue(true);
	mocks.revalidatePermit.mockResolvedValue(undefined);
	const source = structuredSource();
	useContinuedConversations.setState({ continued: {} });
	useStore.setState({
		projects: [
			{
				id: "project-1",
				name: "repo",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		agents: [source],
		agentActivity: { [source.id]: "working" },
		activeSpaceId: "desktop-1",
		stats: {
			agentsStarted: 4,
			prsCreated: 0,
			activeMs: 0,
			since: 1,
		},
	});
	mocks.resolveOwnership.mockResolvedValue({
		state: "vacant",
		permit: {
			schemaVersion: 1,
			providerId: "codex",
			conversationId: "conversation-history",
			candidateFingerprints: [],
		},
	});
	mocks.inspectStructuredProjectionContext.mockResolvedValue(
		stableStructuredProjection(source),
	);
	mocks.inspectSelectedProjection.mockImplementation(async () => {
		const current = useStore
			.getState()
			.agents.find((agent) => agent.id === "agent-source")!;
		return stableNativeProjection(current);
	});
	mocks.runCanonicalAddAgentPresenting.mockImplementation(presentCanonicalRun);
});

describe("managed conversation history launch", () => {
	it("presents the exact ledger successor after a prepared create advances", async () => {
		const staged = sourceAgent({
			id: "agent-prepared",
			name: "prepared",
			sessionId: "hmux-predecessor",
			started: false,
			conversationId: "conversation-history",
			runtimeBinding: managedBindingFixture({
				sessionId: "hmux-predecessor",
				workspaceId: "workspace-prepared",
				createIdempotencyKey: "create-predecessor",
				stopFence: undefined,
			}),
		});
		let successor: Agent | undefined;
		mocks.ensureManagedAgentRuntime.mockImplementationOnce(
			async (initial: Agent, options: { beforeCreate?: () => void }) => {
				options.beforeCreate?.();
				const binding = initial.runtimeBinding;
				if (binding?.runtime !== "hmux_managed_v1") {
					throw new Error("expected managed predecessor");
				}
				const committed: Agent = {
					...initial,
					sessionId: "hmux-successor",
					started: true,
					runtimeBinding: {
						...binding,
						sessionId: "hmux-successor",
						createIdempotencyKey: "create-successor",
						stopFence: stopFenceFixture({
							terminalEpoch: "terminal-successor",
						}),
					},
				};
				successor = committed;
				useStore.setState((state) => ({
					agents: state.agents.map((agent) =>
						agent.id === initial.id ? committed : agent,
					),
				}));
				return { agent: committed };
			},
		);

		const launched = await launchPreparedManagedConversationPane(
			staged,
			"desktop-1",
		);

		expect(launched).toBe(successor);
		expect(mocks.openAgentPanel).toHaveBeenCalledWith("desktop-1", successor);
	});

	it("preserves conversation evidence projected while prepared create is rejected", async () => {
		const staged = sourceAgent({
			id: "agent-prepared",
			name: "prepared",
			sessionId: "hmux-predecessor",
			started: false,
			conversationId: "conversation-history",
			conversationIdentity: undefined,
			runtimeBinding: managedBindingFixture({
				sessionId: "hmux-predecessor",
				workspaceId: "workspace-prepared",
				createIdempotencyKey: "create-predecessor",
				stopFence: undefined,
			}),
		});
		mocks.ensureManagedAgentRuntime.mockImplementationOnce(
			async (initial: Agent) => {
				useStore.setState((state) => ({
					agents: state.agents.map((candidate) =>
						candidate.id === initial.id
							? {
									...candidate,
									conversationIdentity: {
										state: "ready",
										conversationId: "conversation-history",
									},
								}
							: candidate,
					),
				}));
				throw new Error("managed Hmux create source changed before admission");
			},
		);

		await expect(
			launchPreparedManagedConversationPane(staged, "desktop-1"),
		).rejects.toThrow("managed Hmux create source changed before admission");

		expect(useStore.getState().agents).toEqual([
			expect.objectContaining({ id: "agent-source" }),
			expect.objectContaining({
				id: staged.id,
				conversationIdentity: {
					state: "ready",
					conversationId: "conversation-history",
				},
			}),
		]);
		expect(mocks.openAgentPanel).not.toHaveBeenCalled();
	});

	it("uses the canonical Chat-first run with exact resume and existing-workspace authority", async () => {
		const source = useStore.getState().agents[0]!;
		const launched = await launchManagedConversationTargetInSibling({
			sourceAgentId: source.id,
			desktopId: "desktop-1",
			referencePanelId: "agent:source",
			target: { kind: "id", id: "conversation-history" },
		});

		expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledWith(
			expect.objectContaining({
				project: expect.objectContaining({ id: "project-1", kind: "local" }),
				provider: "codex",
				accountId: null,
				useWorktree: false,
				setupCommand: null,
				model: "gpt-5.6-sol",
				effort: "high",
				permissionOverride: "bypass_approvals",
				existingWorkspace: {
					sourceAgentId: source.id,
					workspaceId: "workspace-source",
					branch: source.branch,
					executionProfile: source.executionProfile,
					providerConversationRef: "conversation-history",
					routeAuthority,
				},
				actionId: expect.stringMatching(/^managed-conversation:[a-f0-9]{64}$/),
			}),
			{
				spaceId: "desktop-1",
				windowLabel: "main-window",
				referencePanelId: "agent:source",
			},
		);
		expect(launched).toMatchObject({
			worktreePath: source.worktreePath,
			conversationId: "conversation-history",
			interactionProfile: { kind: "structured_protocol" },
		});
		expect(useStore.getState().agents[0]).toBe(source);
		expect(mocks.ensureManagedAgentRuntime).not.toHaveBeenCalled();
		expect(mocks.openAgentPanel).not.toHaveBeenCalled();
	});

	it("opens no pane without a desktop, and a background run is then the launched agent (#4172)", async () => {
		const launched = structuredSource({ id: "agent-in-work" });
		mocks.runCanonicalAddAgentPresenting.mockImplementationOnce(async () => {
			useStore.setState((state) => ({ agents: [...state.agents, launched] }));
			return { run: { agentId: launched.id }, disposition: "background" };
		});
		await expect(
			launchManagedConversationTargetInSibling({
				sourceAgentId: "agent-source",
				desktopId: null,
				target: { kind: "id", id: "conversation-history" },
			}),
		).resolves.toBe(launched);
		expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledWith(expect.anything(), null);
		expect(mocks.openAgentPanel).not.toHaveBeenCalled();
	});

	it("shows the Chat agent that keeps the conversation where its owner is asked for (#4172)", async () => {
		const chat = structuredSource({ id: "agent-chat", conversationId: "conversation-history" });
		useStore.setState((state) => ({ agents: [...state.agents, chat] }));
		const input = {
			sourceAgentId: "agent-source",
			desktopId: null,
			target: { kind: "id", id: "conversation-history" },
		} as const;
		await expect(
			launchManagedConversationTargetInSibling({ ...input, existingOwner: "return" }),
		).resolves.toBe(chat);
		expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
	});

	it("does not alias different exact conversations before either projects", async () => {
		mocks.runCanonicalAddAgentPresenting.mockRejectedValue(
			new Error("launch unavailable"),
		);

		for (const id of ["conversation-a", "conversation-b"]) {
			await expect(
				launchManagedConversationPane({
					sourceAgentId: "agent-source",
					desktopId: "desktop-1",
					conversationId: id,
				}),
			).rejects.toThrow("launch unavailable");
		}

		const actionIds = mocks.runCanonicalAddAgentPresenting.mock.calls.map(
			([input]) => (input as CanonicalAddAgentRunPolicy).actionId,
		);
		expect(actionIds).toHaveLength(2);
		expect(actionIds[0]).not.toBe(actionIds[1]);
		expect(actionIds).toEqual([
			expect.stringMatching(/^managed-conversation:[a-f0-9]{64}$/),
			expect.stringMatching(/^managed-conversation:[a-f0-9]{64}$/),
		]);
	});

	it("surfaces a background recovery without spawning again or losing its unopened projection", async () => {
		mocks.runCanonicalAddAgentPresenting.mockImplementationOnce(
			(input: CanonicalAddAgentRunPolicy) =>
				presentCanonicalRun(input, "background"),
		);

		await expect(
			launchManagedConversationTargetInSibling({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				referencePanelId: "agent:source",
				target: { kind: "fresh" },
			}),
		).rejects.toMatchObject({
			code: "managed_conversation_presented_in_background",
		});

		expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledOnce();
		expect(useStore.getState().agents).toEqual([
			expect.objectContaining({ id: "agent-source" }),
			expect.objectContaining({ id: "agent-history-1" }),
		]);
	});

	it("routes a native source through the same canonical run without a PTY fallback", async () => {
		const native = sourceAgent();
		useStore.setState({ agents: [native] });
		const launched = await launchManagedConversationPane({
			sourceAgentId: native.id,
			desktopId: "desktop-1",
			conversationId: "conversation-history",
		});

		expect(mocks.inspectSelectedProjection).toHaveBeenCalledWith(native.id);
		expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledOnce();
		expect(launched.interactionProfile?.kind).toBe("structured_protocol");
		expect(mocks.ensureManagedAgentRuntime).not.toHaveBeenCalled();
	});

	it("preserves the complete sidebar drop placement through canonical presentation", async () => {
		const position = {
			referenceGroup: { id: "drop-group" },
			direction: "above",
		};

		await launchManagedConversationPane({
			sourceAgentId: "agent-source",
			desktopId: "desktop-1",
			conversationId: "conversation-history",
			position,
		});

		expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledWith(
			expect.any(Object),
			expect.objectContaining({ position }),
		);
	});

	it("launches fresh intent through the same provider-neutral path", async () => {
		const launched = await launchManagedConversationPane({
			sourceAgentId: "agent-source",
			desktopId: "desktop-1",
		});

		expect(
			vi.mocked(mocks.runCanonicalAddAgentPresenting).mock.calls[0]?.[0]
				.existingWorkspace?.providerConversationRef,
		).toBeNull();
		expect(launched.conversationId).toBeUndefined();
	});

	it.each([undefined, "conversation-history"])(
		"preserves auto-edit for fresh and exact sibling launches (%s)",
		async (conversationId) => {
			const source = useStore.getState().agents[0]!;
			mocks.inspectStructuredProjectionContext.mockResolvedValue({
				...stableStructuredProjection(source),
				launchSelection: {
					model: "gpt-5.6-sol",
					effort: "high",
					permissionMode: "auto_edit",
				},
			});

			await launchManagedConversationPane({
				sourceAgentId: source.id,
				desktopId: "desktop-1",
				...(conversationId ? { conversationId } : {}),
			});

			expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledWith(
				expect.objectContaining({ permissionOverride: "auto_edit" }),
				expect.objectContaining({ spaceId: "desktop-1" }),
			);
		},
	);

	it("preserves provider path segments through the canonical conversation boundary", async () => {
		await launchManagedConversationPane({
			sourceAgentId: "agent-source",
			desktopId: "desktop-1",
			conversationId: "threads/2026-08-30:turn_1",
		});

		expect(
			vi.mocked(mocks.runCanonicalAddAgentPresenting).mock.calls[0]?.[0]
				.existingWorkspace?.providerConversationRef,
		).toBe("threads/2026-08-30:turn_1");
	});

	it("accepts cloned source records and display-only renames during ownership", async () => {
		mocks.resolveOwnership.mockImplementationOnce(async () => {
			useStore.setState((state) => ({
				agents: state.agents.map((agent) => ({
					...agent,
					displayName: "Renamed while resolving",
				})),
			}));
			return {
				state: "vacant",
				permit: {
					schemaVersion: 1,
					providerId: "codex",
					conversationId: "conversation-history",
					candidateFingerprints: [],
				},
			};
		});

		await expect(
			launchManagedConversationPane({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				conversationId: "conversation-history",
			}),
		).resolves.toMatchObject({ conversationId: "conversation-history" });
		expect(mocks.runCanonicalAddAgentPresenting).toHaveBeenCalledOnce();
	});

	it.each([
		[
			"workspace",
			(agent: Agent) => ({ ...agent, worktreePath: "/repo/other" }),
		],
		["provider", (agent: Agent) => ({ ...agent, provider: "claude" as const })],
		[
			"backend profile",
			(agent: Agent) => ({
				...agent,
				interactionProfile: {
					schemaVersion: 1 as const,
					kind: "structured_protocol" as const,
					backendProfileId: "backend-other",
					interactionSessionId: "interaction-source",
				},
			}),
		],
		[
			"interaction session",
			(agent: Agent) => ({
				...agent,
				interactionProfile: {
					schemaVersion: 1 as const,
					kind: "structured_protocol" as const,
					backendProfileId: "local",
					interactionSessionId: "interaction-other",
				},
			}),
		],
		[
			"credential generation",
			(agent: Agent) => ({
				...agent,
				executionProfile: {
					kind: "credential_reference" as const,
					reference_id: "credential-crispy",
					credential_generation: "credential-generation-5",
				},
			}),
		],
	] as const)(
		"rejects a semantic %s change before canonical apply",
		async (_label, change) => {
			mocks.resolveOwnership.mockImplementationOnce(async () => {
				useStore.setState((state) => ({
					agents: state.agents.map((agent) => change(agent)),
				}));
				return {
					state: "vacant",
					permit: {
						schemaVersion: 1,
						providerId: "codex",
						conversationId: "conversation-history",
						candidateFingerprints: [],
					},
				};
			});

			await expect(
				launchManagedConversationPane({
					sourceAgentId: "agent-source",
					desktopId: "desktop-1",
					conversationId: "conversation-history",
				}),
			).rejects.toThrow("source changed");
			expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
		},
	);

	it("refuses SSH before ownership, inspection, or canonical action", async () => {
		useStore.setState((state) => ({
			projects: state.projects.map((project) => ({
				...project,
				kind: "ssh" as const,
				sshHostId: "remote-1",
			})),
		}));

		await expect(
			launchManagedConversationPane({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				conversationId: "conversation-history",
			}),
		).rejects.toThrow("not a local project agent");
		expect(mocks.resolveOwnership).not.toHaveBeenCalled();
		expect(mocks.inspectStructuredProjectionContext).not.toHaveBeenCalled();
		expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
	});

	it("refuses duplicate live ownership and can return the verified owner", async () => {
		const owner = structuredSource({ id: "agent-owner" });
		mocks.resolveOwnership.mockResolvedValue({ state: "active", agent: owner });
		await expect(
			launchManagedConversationPane({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				conversationId: "conversation-history",
			}),
		).rejects.toBeInstanceOf(ManagedConversationAlreadyActiveError);
		await expect(
			launchManagedConversationPane({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				conversationId: "conversation-history",
				existingOwner: "return",
			}),
		).resolves.toBe(owner);
		expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
	});

	it("rejects unsafe and implicit-latest conversation identities before spawning", async () => {
		await expect(
			launchManagedConversationPane({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				conversationId: "conversation; reboot",
			}),
		).rejects.toThrow("invalid_conversation_identity");
		await expect(
			launchManagedConversationTargetInSibling({
				sourceAgentId: "agent-source",
				desktopId: "desktop-1",
				target: { kind: "continue" },
			}),
		).rejects.toThrow("managed_exact_or_fresh_conversation_required");
		expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
	});

	it("keeps pane-scoped exited recovery on its exact replacement path", async () => {
		mocks.resumeExactManagedAgentPane.mockResolvedValue({
			panelId: "agent:agent-source",
			payload: { conversationId: "conversation-live" },
		});
		await expect(
			recoverExitedManagedConversationPane({
				agentId: "agent-source",
				panelId: "agent:agent-source",
				target: { kind: "id", id: "conversation-live" },
			}),
		).resolves.toBe("conversation-live");
		expect(mocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce();
		expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
	});

	it("records a failed pane-scoped exact Resume without changing its error", async () => {
		const busy = new Error("session_checkout_store_busy: store is busy");
		mocks.resumeExactManagedAgentPane.mockRejectedValue(busy);
		mocks.appendPaneRecoveryDiagnostic.mockResolvedValue(undefined);
		await expect(
			recoverExitedManagedConversationPane({
				agentId: "agent-source",
				panelId: "agent:agent-source",
				target: { kind: "id", id: "conversation-live" },
			}),
		).rejects.toBe(busy);
		expect(mocks.appendPaneRecoveryDiagnostic).toHaveBeenCalledExactlyOnceWith({
			stage: "exact_resume",
			code: "session_checkout_store_busy",
			agentId: "agent-source",
		});
	});

	it("does not let an exited-runtime lease preflight reject exact Resume", async () => {
		const checkpoint = vi.fn(() => {
			throw new Error("client_agent_runtime_transition_conflict");
		});
		mocks.resumeExactManagedAgentPane.mockResolvedValue({
			panelId: "agent:agent-source",
			payload: { conversationId: "conversation-live" },
		});

		await expect(
			recoverExitedManagedConversationPane(
				{
					agentId: "agent-source",
					panelId: "agent:agent-source",
					target: { kind: "id", id: "conversation-live" },
				},
				{ checkpoint },
			),
		).resolves.toBe("conversation-live");
		expect(checkpoint).not.toHaveBeenCalled();
		expect(mocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce();
	});

	it("continues a never-created remote Agent after login using its original create key", async () => {
		const agent = sourceAgent({
			sessionId: "remote-pending",
			sessionKind: "ssh",
			runtimeBinding: {
				schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh",
				hostId: "host-remote", sessionId: "remote-pending", workspaceId: "workspace-remote",
				createIdempotencyKey: "original-create", commandBridgeNonce: "original-bridge",
				credentialId: "credential-crispy",
			},
		});
		useStore.setState({ agents: [agent] });
		const required = new Error("remote_credential_unavailable: remote profile has no credential");
		mocks.ensureRemoteManagedAgentRuntime.mockRejectedValueOnce(required).mockResolvedValueOnce({ agent });
		const request = { agentId: agent.id, panelId: `agent:${agent.id}`, target: { kind: "fresh" as const } };
		await expect(recoverExitedManagedConversationPane(request)).rejects.toBe(required);
		await expect(recoverExitedManagedConversationPane(request)).resolves.toBeNull();
		expect(mocks.ensureRemoteManagedAgentRuntime).toHaveBeenCalledTimes(2);
		expect(mocks.ensureRemoteManagedAgentRuntime).toHaveBeenNthCalledWith(2, agent, { columns: 120, rows: 30 });
		expect(mocks.startFreshManagedAgentPane).not.toHaveBeenCalled();
		expect(mocks.runCanonicalAddAgentPresenting).not.toHaveBeenCalled();
		expect(useStore.getState().agents).toEqual([agent]);
	});

	it("starts an ended SSH Agent fresh over SSH, and only one without a conversation", async () => {
		const ended = sourceAgent({
			sessionId: "remote-ended",
			sessionKind: "ssh",
			conversationId: undefined,
			runtimeBinding: {
				schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh",
				hostId: "host-remote", sessionId: "remote-ended", workspaceId: "workspace-remote",
				createIdempotencyKey: "original-create", commandBridgeNonce: "original-bridge",
				stopFence: {
					runnerPrincipal: "runner", runnerInstance: "instance", channelEpoch: "1",
					hostInstanceId: "host", terminalEpoch: "1",
				},
			},
		});
		const request = { agentId: ended.id, panelId: `agent:${ended.id}`, target: { kind: "fresh" as const } };
		useStore.setState({ agents: [ended] });
		mocks.resolveRemoteSession.mockRejectedValue(
			new HmuxStructuredTerminalAttachError({
				code: "hmux_session_exited", message: "remote_hmux_session_exited", retryDirective: "never",
			}),
		);
		mocks.ensureRemoteManagedAgentRuntime.mockResolvedValue({ agent: ended });
		await expect(recoverExitedManagedConversationPane(request)).resolves.toBeNull();
		expect(mocks.ensureRemoteManagedAgentRuntime).toHaveBeenCalledOnce();
		expect(mocks.startFreshManagedAgentPane).not.toHaveBeenCalled();

		useStore.setState({ agents: [{ ...ended, conversationId: "conversation-ended" }] });
		await recoverExitedManagedConversationPane(request);
		expect(mocks.ensureRemoteManagedAgentRuntime).toHaveBeenCalledOnce();
		expect(mocks.startFreshManagedAgentPane).toHaveBeenCalledOnce();

		// Its conversation is started by its ID instead (#4047).
		await expect(
			recoverExitedManagedConversationPane({ ...request, target: { kind: "id", id: "conversation-ended" } }),
		).resolves.toBe("conversation-ended");
		expect(mocks.ensureRemoteManagedAgentRuntime).toHaveBeenCalledTimes(2);
		expect(mocks.ensureRemoteManagedAgentRuntime.mock.lastCall?.[0]).toMatchObject({ conversationId: "conversation-ended" });
	});

	it("rechecks the exited-runtime lease after loading fresh-start code", async () => {
		const checkpoint = vi.fn(() => {
			throw new Error("client_agent_runtime_transition_conflict");
		});
		await expect(
			recoverExitedManagedConversationPane(
				{
					agentId: "agent-source",
					panelId: "agent:agent-source",
					target: { kind: "fresh" },
				},
				{ checkpoint },
			),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(checkpoint).toHaveBeenCalledOnce();
		expect(mocks.startFreshManagedAgentPane).not.toHaveBeenCalled();
	});

	it("explains an inconclusive ownership refusal without suggesting mutation", () => {
		const message = managedConversationLaunchFailureMessage(
			new ManagedConversationOwnershipUnavailableError(
				"exact discovery was unprobed",
			),
		);
		expect(message).toContain("exact discovery was unprobed");
		expect(message).toMatch(/그대로|unchanged/);
		// Work, which has no panes, says it too.
		expect(message).not.toMatch(/pane/);
	});

	it("explains every provider preflight refusal in the app's language with the native diagnostic beneath", () => {
		const base = {
			provider: "codex" as const,
			command: "codex",
			ready: false,
			message: "codex was not found in the login or interactive shell PATH",
			shell: "/bin/zsh",
			cwd: "/repo",
			environmentSource: "login_shell" as const,
			symlinkChain: [],
			executable: false,
			versionTimeoutMs: 10_000,
			recoveryRequiresUserApproval: true,
			suggestedRecovery: [],
		};
		const missing = managedConversationLaunchFailureMessage(
			new ProviderPreflightError({ ...base, status: "not_found" }),
		);
		expect(missing).toContain("codex");
		expect(missing).toMatch(/PATH/);
		expect(missing).toContain(base.message);
		expect(missing).not.toContain("ProviderPreflightError");

		const slowInteractive = managedConversationLaunchFailureMessage(
			new ProviderPreflightError({
				...base,
				status: "not_found",
				interactiveEnvironment: "timeout",
				message:
					"codex was not found; the interactive shell environment did not resolve within 10000 ms",
			}),
		);
		expect(slowInteractive).toContain("codex");
		expect(slowInteractive).toMatch(/interactive shell|대화형 셸/);
		expect(slowInteractive).toContain("did not resolve within 10000 ms");

		const broken = managedConversationLaunchFailureMessage(
			new ProviderPreflightError({
				...base,
				status: "broken_symlink",
				commandPath: "/opt/homebrew/bin/codex",
				message: "/opt/homebrew/bin/codex resolves through a broken symlink",
			}),
		);
		expect(broken).toContain("/opt/homebrew/bin/codex");
		expect(broken).toContain("resolves through a broken symlink");
	});

	it("says a failed start in words, without its class or code", () => {
		const message = managedConversationLaunchFailureMessage(
			new DureAgentRunError("agent_run_stage_failed", "general", {
				stage: "structured_launch",
				errorCode: "agent_runtime_workspace_unavailable",
				providerId: "claude",
			}),
		);

		expect(message).toBe(t("agents.startFailure.folderGone"));
	});

	it("explains where a background-presented conversation remains recoverable", () => {
		const error = new ManagedConversationPresentedInBackgroundError(
			"agent-history-1",
		);
		expect(managedConversationLaunchFailureMessage(error)).toBe(error.message);
		expect(error.message).toMatch(/Unopened agents|열리지 않은 에이전트/);
	});
});

describe("the name of a conversation started beside an agent", () => {
	const policy = () =>
		mocks.runCanonicalAddAgentPresenting.mock.lastCall?.[0] as CanonicalAddAgentRunPolicy;
	const startBeside = (conversationId?: string) =>
		launchManagedConversationPane({
			sourceAgentId: "agent-source",
			desktopId: "desktop-1",
			...(conversationId ? { conversationId } : {}),
		});

	it.each([
		["the name its Run was given", { nameSupplied: true }],
		["its Run's name as a worker", { runParent: { agentId: "agent-lead" } }],
	] satisfies [string, Partial<Agent>][])(
		"tells the backend to show its Run's name when its source goes by %s",
		async (_, named) => {
			useStore.setState({
				agents: [
					structuredSource({ name: "docs", displayName: undefined, ...named }),
				],
			});

			const launched = await startBeside();

			expect(policy()).toMatchObject({
				agentName: "docs-new",
				agentNameSupplied: true,
			});
			expect(launched.displayName).toBeUndefined();
		},
	);

	it("follows the name a person gave its source, and is told from an earlier one", async () => {
		const first = await startBeside();

		expect(policy().agentName).toBe("pixel-new");
		expect(policy()).not.toHaveProperty("agentNameSupplied");
		expect(first).toMatchObject({ name: "pixel-new", displayName: "Pixel-new" });
		expect(first).not.toHaveProperty("suggestedName");
		expect((await startBeside()).displayName).toBe("Pixel-new-2");
		// The one it follows keeps its name.
		expect(useStore.getState().agents[0]).toMatchObject({
			name: "pixel",
			displayName: "Pixel",
		});
	});

	it("stays in the family of the first name when the next one starts beside it", async () => {
		const first = await startBeside();
		mocks.inspectStructuredProjectionContext.mockResolvedValue(
			stableStructuredProjection(first),
		);
		const next = await launchManagedConversationPane({
			sourceAgentId: first.id,
			desktopId: "desktop-1",
		});

		expect(next).toMatchObject({
			name: "pixel-new-2",
			displayName: "Pixel-new-2",
		});
		// The Run of an earlier conversation is named as before.
		await launchManagedConversationPane({
			sourceAgentId: first.id,
			desktopId: "desktop-1",
			conversationId: "conversation-history",
		});
		expect(policy().agentName).toBe("pixel-new-resume");
	});

	it("numbers a Run's name within its family too", async () => {
		useStore.setState({
			agents: [
				structuredSource({ name: "docs", displayName: undefined, nameSupplied: true }),
			],
		});
		const first = await startBeside();
		mocks.inspectStructuredProjectionContext.mockResolvedValue(
			stableStructuredProjection(first),
		);

		for (const name of ["docs-new-2", "docs-new-3"]) {
			await launchManagedConversationPane({
				sourceAgentId: first.id,
				desktopId: "desktop-1",
			});
			expect(policy()).toMatchObject({
				agentName: name,
				agentNameSupplied: true,
			});
		}
	});

	it("keeps what tells it apart when the name it follows is long", async () => {
		useStore.setState({
			agents: [structuredSource({ displayName: "가".repeat(60) })],
		});

		expect((await startBeside()).displayName).toBe(`${"가".repeat(56)}-new`);
	});

	it("has it before saying that it opened in the background", async () => {
		mocks.runCanonicalAddAgentPresenting.mockImplementationOnce(
			(input: CanonicalAddAgentRunPolicy) =>
				presentCanonicalRun(input, "background"),
		);

		await expect(startBeside()).rejects.toMatchObject({
			code: "managed_conversation_presented_in_background",
		});

		expect(useStore.getState().agents[1]?.displayName).toBe("Pixel-new");
	});

	it.each([
		["a person named", {}],
		["named by its Run", { displayName: undefined, nameSupplied: true }],
	] satisfies [string, Partial<Agent>][])(
		"leaves an earlier conversation its own title beside an agent %s",
		async (_, named) => {
			useStore.setState({ agents: [structuredSource(named)] });

			const launched = await startBeside("conversation-history");

			expect(policy().agentName).toBe("pixel-resume");
			expect(policy()).not.toHaveProperty("agentNameSupplied");
			expect(launched.displayName).toBeUndefined();
		},
	);

	it("does not follow the name an ended agent was left with", async () => {
		useStore.setState({
			agents: [structuredSource({ displayName: "Pixel (1)" })],
		});
		useContinuedConversations.setState({
			continued: {
				"agent-source": {
					nextAgentId: "agent-next",
					passedOn: { title: "Pixel", leftAs: "Pixel (1)" },
				},
			},
		});

		expect((await startBeside()).displayName).toBeUndefined();
	});

	it.each([
		["nobody named", { displayName: undefined }],
		[
			"Dure titled from its prompt",
			{ displayName: "Fix the flicker", suggestedName: "Fix the flicker" },
		],
	] satisfies [string, Partial<Agent>][])(
		"leaves the conversation its own title beside an agent %s",
		async (_, named) => {
			useStore.setState({ agents: [structuredSource(named)] });

			const launched = await startBeside();

			expect(policy().agentName).toBe("pixel-new");
			expect(policy()).not.toHaveProperty("agentNameSupplied");
			expect(launched.displayName).toBeUndefined();
		},
	);
});
