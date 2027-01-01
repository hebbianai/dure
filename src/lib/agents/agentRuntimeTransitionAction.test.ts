import { beforeEach, describe, expect, it, vi } from "vitest";
import { agentRuntimeProjectionContext } from "@/test/dureAgentRuntimeFixtures";

const mocks = vi.hoisted(() => ({
	createClient: vi.fn(),
	inspect: vi.fn(),
	inspectTransitionIntent: vi.fn(),
	transition: vi.fn(),
	transitionAtRest: vi.fn(),
	repair: vi.fn(),
	project: vi.fn(),
	projectAtRest: vi.fn(),
	profiles: vi.fn(),
	prepare: vi.fn(),
	resolve: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => {
	const { inspectChangeOver } = await import("@/test/dureAgentRuntimeFixtures");
	return {
		...(await original<object>()),
		createDureAgentRuntimeClient: (options?: { profileId?: string }) => {
			mocks.createClient(options);
			return {
				...mocks,
				inspectExact: mocks.inspect,
				inspectChange: inspectChangeOver(mocks.inspect),
			};
		},
	};
});
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	resolveSelectedDureBackendRouteAuthority: async () => routeAuthority,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehostConvergence", () => ({
	convergeManagedAgentRehost: async () => null,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<object>()),
	listDureBackendProfilesIfAny: async () => mocks.profiles(),
}));
vi.mock("@/lib/agents/agentRuntimeStoreProjector", () => ({
	projectAgentRuntimeTransition: mocks.project,
	projectAgentRuntimeAtRest: mocks.projectAtRest,
}));
vi.mock("@/lib/agents/agentRuntimeCredentialSwitch", async (original) => ({
	...(await original<object>()),
	resolveAgentRuntimeCredentialPreparation: () => {
		mocks.resolve();
		return Object.assign(mocks.prepare, { targetCredentialId: "work" });
	},
}));

import { AmbiguousAgentRuntimeTargetError } from "@/lib/agents/agentBackendProfile";
import {
	DureAgentRuntimeChangeInProgress,
	DureAgentRuntimeChangeRefusal,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { prepareAgentProjectMove } from "./agentProjectMove";
import type { AgentWaitingChangeEdit } from "./agentRuntimeAtRest";
import {
	refreshAgentRuntimeRepair,
	resumeAgentRuntimeRepair,
	switchAgentRuntimeCredential,
	transitionAgentRuntime,
	transitionAgentRuntimeAtRest,
} from "./agentRuntimeTransitionAction";

const routeAuthority = testDureBackendRouteAuthority("local", "backend-1");
const admitted = {
	state: "transitioning",
	stage: "admitted",
	agentId: "agent-1",
	operationId: "transition-1",
	journalRevision: 1,
	targetInteractionProfile: "structured_protocol",
	targetExecutionProfile: { kind: "provider_default" },
	backend: { id: "local", generation: "backend-1" },
	backendProfileId: "local",
	routeAuthority,
} as const;
const intent = {
	...admitted,
	sourceSelectionRevision: 2,
	sourceInteractionProfile: "native_cli",
	sourceExecutionProfile: { kind: "provider_default" },
	sourceLaunchSelection: {
		model: null,
		effort: null,
		permissionMode: "default",
	},
	targetLaunchSelection: {
		model: null,
		effort: null,
		permissionMode: "default",
	},
};
const result = {
	agentId: admitted.agentId,
	interactionProfile: admitted.targetInteractionProfile,
	executionProfile: admitted.targetExecutionProfile,
	selectionRevision: 3,
	backend: admitted.backend,
	backendProfileId: admitted.backendProfileId,
	routeAuthority,
};
// The runtime at the revision the change was asked from (the intent's).
const asItWas = {
	...result,
	state: "stable",
	selectionRevision: intent.sourceSelectionRevision,
	interactionProfile: "native_cli",
	launchSelection: intent.sourceLaunchSelection,
};
const refused = (code: string) =>
	new DureBackendRequestError(code, code, {
		kind: "operation",
		disposition: "retry_same",
	});

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({
		agents: [agentFixture({ runtimeBinding: managedBindingFixture() })],
		projects: [
			{
				id: "project-1",
				name: "Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
	});
	mocks.inspect.mockResolvedValue(admitted);
	mocks.inspectTransitionIntent.mockResolvedValue(intent);
	mocks.transition.mockResolvedValue(result);
	mocks.repair.mockResolvedValue(result);
});

describe("admitted runtime actions", () => {
	it("submits the same transition intent as the CLI without selecting repair", async () => {
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
			}),
		).resolves.toEqual(result);
		expect(mocks.transition).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
				routeAuthority,
			}),
		);
		expect(mocks.repair).not.toHaveBeenCalled();
	});

	it("lets the backend decide a different target instead of rejecting it locally", async () => {
		const conflict = new Error("agent_runtime_transition_conflict");
		mocks.transition.mockRejectedValue(conflict);
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "native_cli",
			}),
		).rejects.toBe(conflict);
		expect(mocks.transition).toHaveBeenCalledTimes(1);
		expect(mocks.repair).not.toHaveBeenCalled();
	});

	it("normalizes launch edits from the journal source and submits them once", async () => {
		await transitionAgentRuntime({
			agentId: "agent-1",
			targetInteractionProfile: "structured_protocol",
			targetLaunchSelectionUpdate: (source) => ({
				...source,
				model: "gpt-5.6-sol",
			}),
		});
		expect(mocks.transition).toHaveBeenCalledWith(
			expect.objectContaining({
				targetLaunchSelection: {
					model: "gpt-5.6-sol",
					effort: null,
					permissionMode: "default",
				},
			}),
		);
		expect(mocks.repair).not.toHaveBeenCalled();
	});
});

describe("the login an agent still runs on, chosen while a switch waits (#3836)", () => {
	const home = {
		kind: "credential_reference",
		reference_id: "home",
		credential_generation: "gen-1",
	} as const;
	const work = { ...home, reference_id: "work" } as const;
	beforeEach(() => {
		const waiting = {
			...admitted,
			journalRevision: 4,
			targetInteractionProfile: "native_cli",
			targetExecutionProfile: work,
		} as const;
		mocks.inspect.mockResolvedValue(waiting);
		mocks.inspectTransitionIntent.mockResolvedValue({
			...intent,
			...waiting,
			sourceExecutionProfile: home,
		});
	});

	const keep = () =>
		switchAgentRuntimeCredential("agent-1", "home", { keepCurrentLogin: true });

	it("keeps it: the request names that exact switch and the login the agent runs on", async () => {
		await keep();
		expect(mocks.prepare).not.toHaveBeenCalled();
		expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				targetInteractionProfile: intent.sourceInteractionProfile,
				expectedSourceRevision: intent.sourceSelectionRevision,
				expectedOperationId: admitted.operationId,
				expectedJournalRevision: 4,
				targetExecutionProfile: home,
			}),
		);
	});

	it("looks no account up for it: a login this computer lists under another ID is kept too (#3901)", async () => {
		// A login registered under its folder's name is no account's ID
		// here, and the lookup a switch makes refuses it.
		mocks.resolve.mockImplementation(() => {
			throw new Error("credential_reference_unavailable");
		});
		await keep();
		expect(mocks.resolve).not.toHaveBeenCalled();
		expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				expectedOperationId: admitted.operationId,
				targetExecutionProfile: home,
			}),
		);
		// A switch still looks its target up.
		await expect(
			switchAgentRuntimeCredential("agent-1", "home"),
		).rejects.toThrow("credential_reference_unavailable");
	});

	it("never turns into a switch once that switch is gone or the login is another", async () => {
		await expect(
			switchAgentRuntimeCredential("agent-1", "other", {
				keepCurrentLogin: true,
			}),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		mocks.inspectTransitionIntent.mockResolvedValue({
			...intent,
			journalRevision: 4,
			sourceExecutionProfile: work,
		});
		await expect(keep()).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(mocks.transition).not.toHaveBeenCalled();
	});

	it("reads a kept login as kept when the answer is lost", async () => {
		const stayed = {
			...asItWas,
			executionProfile: home,
			selectionRevision: intent.sourceSelectionRevision,
		};
		mocks.transition.mockImplementation(async () => {
			mocks.inspect.mockResolvedValue(stayed);
			throw refused("backend_transport_timeout");
		});
		await expect(keep()).resolves.toMatchObject({
			state: "stable",
			selectionRevision: intent.sourceSelectionRevision,
		});
	});

	it("is never sent for a change that doesn't ask to stay, even on that login", async () => {
		mocks.prepare.mockResolvedValue(home);
		await switchAgentRuntimeCredential("agent-1", "home");
		const [request] = mocks.transition.mock.calls[0];
		expect(request).not.toHaveProperty("expectedOperationId");
		expect(request).not.toHaveProperty("expectedJournalRevision");
	});
});

describe("a move to another provider (#2857)", () => {
	const onCodex = {
		...result,
		providerId: "codex",
		providerConversationRef: "codex-thread-1",
	};
	const chatOnClaude = agentFixture({
		provider: "claude",
		started: true,
		conversationId: "claude-session-1",
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
	});
	beforeEach(() => {
		useStore.setState({ agents: [chatOnClaude] });
		mocks.transition.mockResolvedValue(onCodex);
	});

	it("takes the new conversation its receipt names, which no other change may", async () => {
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
				targetProviderId: "codex",
			}),
		).resolves.toEqual(onCodex);
		expect(mocks.transition).toHaveBeenCalledWith(
			expect.objectContaining({ targetProviderId: "codex" }),
		);
		expect(mocks.project).toHaveBeenCalledWith(
			"agent-1",
			expect.objectContaining({ providerConversationRef: "codex-thread-1" }),
		);

		mocks.project.mockClear();
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
			}),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(mocks.project).not.toHaveBeenCalled();
	});

	it("is answered when the Chat page took the move into the store first", async () => {
		mocks.transition.mockImplementation(async () => {
			useStore.setState({
				agents: [
					{
						...chatOnClaude,
						provider: "codex",
						conversationId: "codex-thread-1",
					},
				],
			});
			return onCodex;
		});
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
				targetProviderId: "codex",
			}),
		).resolves.toEqual(onCodex);
		expect(mocks.project).not.toHaveBeenCalled();
	});

	it("knows a terminal's move by its session, as its conversation is named later", async () => {
		const terminal = managedAgentFixture({ provider: "claude", conversationId: "claude-session-1" });
		const receipt = {
			...result,
			interactionProfile: "native_cli",
			providerId: "codex",
			providerConversationRef: null,
			sessionId: "session-codex",
			workspaceId: "workspace-1",
		};
		useStore.setState({ agents: [terminal] });
		mocks.transition.mockImplementation(async () => {
			useStore.setState({
				agents: [{ ...terminal, provider: "codex", sessionId: "session-codex", conversationId: "codex-thread-1" }],
			});
			return receipt;
		});
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "native_cli",
				targetProviderId: "codex",
			}),
		).resolves.toEqual(receipt);
		expect(mocks.project).not.toHaveBeenCalled();
	});
});

describe("a change the backend refused, read once after it (#2662)", () => {
	/** Asks the change, which the backend answers with `answer`; the runtime
	 * then reads as `after` (an Error for a read that fails). */
	const toChat = (answer: Error, after: object) => {
		mocks.transition.mockImplementation(async () => {
			if (after instanceof Error) mocks.inspect.mockRejectedValue(after);
			else mocks.inspect.mockResolvedValue(after);
			throw answer;
		});
		return transitionAgentRuntime({
			agentId: "agent-1",
			targetInteractionProfile: "structured_protocol",
		}).catch((error: unknown) => error);
	};

	it("says nothing changed, in the backend's own words, when the runtime reads as it was", async () => {
		const answer = refused("provider_credential_profile_unavailable");
		const error = await toChat(answer, asItWas);
		expect(error).toBeInstanceOf(DureAgentRuntimeChangeRefusal);
		expect(error).toMatchObject({
			code: answer.code,
			message: answer.message,
			failure: answer.failure,
		});
		expect(mocks.transition).toHaveBeenCalledOnce();
	});

	it.each([
		// A request lost on its way may still run.
		["lost on its way", new Error("transport response lost"), asItWas],
		[
			"the backend did not give",
			new DureBackendRequestError(
				"agent_runtime_transition_transport_failed",
				"The request was lost.",
				{ kind: "transport" },
			),
			asItWas,
		],
		[
			"read in vain",
			refused("provider_credential_profile_unavailable"),
			new Error("backend unavailable"),
		],
	])("keeps a refusal %s as it is", async (_, answer, after) => {
		await expect(toChat(answer, after)).resolves.toBe(answer);
		expect(mocks.transition).toHaveBeenCalledOnce();
	});

	// A backend that never answers: the change may have gone ahead, so it is
	// neither refused nor failed, and nothing is asked again.
	it.each([
		["no read answers either", () => mocks.inspect.mockRejectedValue(new Error("backend unavailable"))],
		[
			"a read that found it under way is followed by one that fails",
			() =>
				mocks.inspect
					.mockReset()
					.mockResolvedValueOnce(admitted)
					.mockRejectedValue(new Error("backend unavailable")),
		],
	])("says it couldn't learn of a change whose answer was lost when %s", async (_, reads) => {
		const lost = new DureBackendRequestError(
			"backend_transport_unavailable",
			"the backend response could not be read",
			{ kind: "transport" },
		);
		mocks.transition.mockImplementation(async () => {
			reads();
			throw lost;
		});
		const error = await transitionAgentRuntime({
			agentId: "agent-1",
			targetInteractionProfile: "structured_protocol",
		}).catch((failure: unknown) => failure);
		expect(error).toBeInstanceOf(DureAgentRuntimeChangeInProgress);
		expect(error).toMatchObject({
			code: lost.code,
			failure: lost.failure,
			outcome: "unconfirmed",
		});
		expect(mocks.transition).toHaveBeenCalledOnce();
	});

	it("says a change the backend still drives is under way, with the stage it reads at", async () => {
		const answer = refused("agent_runtime_stop_outcome_unknown");
		const error = await toChat(answer, admitted);
		expect(error).toBeInstanceOf(DureAgentRuntimeChangeInProgress);
		expect(error).toMatchObject({
			code: answer.code,
			message: answer.message,
			failure: answer.failure,
			outcome: "under_way",
			stage: "admitted",
		});
		expect(mocks.transition).toHaveBeenCalledOnce();
	});

	it("asks a read again while the backend's deadline ends it, three times, then says it couldn't learn in time", async () => {
		const deadline = refused("backend_request_deadline_exceeded");
		let readsBefore = 0;
		mocks.transition.mockImplementation(async () => {
			readsBefore = mocks.inspect.mock.calls.length;
			mocks.inspect.mockRejectedValue(deadline);
			throw deadline;
		});
		const error = await transitionAgentRuntime({
			agentId: "agent-1",
			targetInteractionProfile: "structured_protocol",
		}).catch((failure: unknown) => failure);
		expect(error).toBeInstanceOf(DureAgentRuntimeChangeInProgress);
		expect(error).toMatchObject({
			code: deadline.code,
			outcome: "unconfirmed",
		});
		expect(mocks.inspect.mock.calls.length - readsBefore).toBe(3);
	});

	it("keeps a change an earlier read found under way when a later read runs out of time", async () => {
		const deadline = refused("backend_request_deadline_exceeded");
		const stop = refused("agent_runtime_stop_outcome_unknown");
		mocks.transition.mockImplementation(async () => {
			mocks.inspect
				.mockReset()
				.mockResolvedValueOnce(admitted)
				.mockRejectedValue(deadline);
			throw stop;
		});
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
			}),
		).rejects.toMatchObject({
			code: stop.code,
			outcome: "under_way",
			stage: "admitted",
		});
	});

	it("passes on an error other than the deadline at once, without asking again", async () => {
		const deadline = refused("backend_request_deadline_exceeded");
		let readsBefore = 0;
		mocks.transition.mockImplementation(async () => {
			readsBefore = mocks.inspect.mock.calls.length;
			mocks.inspect
				.mockRejectedValueOnce(deadline)
				.mockRejectedValue(new Error("backend unavailable"));
			throw deadline;
		});
		const error = await transitionAgentRuntime({
			agentId: "agent-1",
			targetInteractionProfile: "structured_protocol",
		}).catch((failure: unknown) => failure);
		// The read failed, not ran out of time: the answer stays the backend's.
		expect(error).toBe(deadline);
		expect(mocks.inspect.mock.calls.length - readsBefore).toBe(2);
	});

	it("reads the change as it is once an ask answers in time", async () => {
		const deadline = refused("backend_request_deadline_exceeded");
		mocks.transition.mockImplementation(async () => {
			mocks.inspect
				.mockReset()
				.mockRejectedValueOnce(deadline)
				.mockResolvedValue(admitted);
			throw deadline;
		});
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "structured_protocol",
			}),
		).rejects.toMatchObject({ outcome: "under_way", stage: "admitted" });
	});

	// Sent again, it would name the same login and be refused the same way.
	it("sends a change that names no login once, refused for the agent's own login added again", async () => {
		const answer = refused("provider_credential_profile_stale_generation");
		await expect(toChat(answer, asItWas)).resolves.toBeInstanceOf(
			DureAgentRuntimeChangeRefusal,
		);
		expect(mocks.transition).toHaveBeenCalledOnce();
	});
});

describe("a switch whose new login was added again since it read it (#2662, #2877)", () => {
	const STALE = "provider_credential_profile_stale_generation";
	const login = (generation: number) => ({
		kind: "credential_reference",
		reference_id: "work",
		credential_generation: generation,
	});
	// This switch, admitted: it may still finish.
	const switching = {
		...admitted,
		targetInteractionProfile: "native_cli",
		targetExecutionProfile: login(1),
	};
	/** From the runtime as it was, the backend answers the first send with
	 * `first`, after which the runtime reads as `after`, and a second send
	 * with `second`. */
	const switchToWork = (
		first: Error,
		after: object,
		second: () => Promise<unknown>,
	) => {
		let generation = 0;
		mocks.prepare.mockImplementation(async () => login(++generation));
		mocks.inspect.mockResolvedValue(asItWas);
		mocks.project.mockReturnValue({
			selectionRevision: asItWas.selectionRevision,
		});
		mocks.transition
			.mockImplementationOnce(async () => {
				mocks.inspect.mockResolvedValue(after);
				throw first;
			})
			.mockImplementationOnce(second);
		return switchAgentRuntimeCredential("agent-1", "work").catch(
			(error: unknown) => error,
		);
	};
	const sentLogins = () =>
		mocks.transition.mock.calls.map(
			([request]) => request.targetExecutionProfile,
		);

	it("reads the login anew and sends the switch once more", async () => {
		await expect(
			switchToWork(refused(STALE), asItWas, async () => result),
		).resolves.toEqual(result);
		expect(sentLogins()).toEqual([login(1), login(2)]);
	});

	it("keeps the second refusal, after which nothing changed either", async () => {
		const again = refused(STALE);
		const error = await switchToWork(refused(STALE), asItWas, async () => {
			throw again;
		});
		expect(error).toBeInstanceOf(DureAgentRuntimeChangeRefusal);
		expect(error).toMatchObject({ code: STALE });
		expect(sentLogins()).toEqual([login(1), login(2)]);
	});

	it.each([
		[
			"a login that can't be used",
			refused("provider_credential_profile_unavailable"),
			asItWas,
		],
		// It may still finish: a second send could apply it twice.
		["a switch still under way", refused(STALE), switching],
		[
			"an answer the backend did not give",
			new Error("transport response lost"),
			asItWas,
		],
	])("sends nothing more for %s", async (_, answer, after) => {
		await switchToWork(answer, after, async () => result);
		expect(sentLogins()).toEqual([login(1)]);
	});
});

describe("queued runtime dispatch authorization", () => {
	it("honors cancellation after asynchronous source preparation and before dispatch", async () => {
		let cancelled = false;
		mocks.inspectTransitionIntent.mockImplementationOnce(async () => {
			cancelled = true;
			return intent;
		});
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "preserve",
				expectedSourceRevision: 2,
				beforeTransition: () => {
					if (cancelled) throw new Error("request_cancelled");
				},
			}),
		).rejects.toThrow("request_cancelled");
		expect(mocks.transition).not.toHaveBeenCalled();
	});
});

describe("project move uses shared repair reconciliation", () => {
	const movePlan = {
		schemaVersion: 1,
		operationId: "transition-1",
		idempotencyKey: "move-request",
		targetInteractionProfile: "native_cli",
		source: { agentId: "agent-1", providerId: "codex", revision: 2 },
		providerConversationRef: "conversation-1",
		workspaceMove: {
			sourceAgent: { agentId: "agent-1" },
			sourceWorkspace: {
				workspaceId: "workspace-1",
				projectId: "project-1",
				rootPath: "/repo/.worktrees/agent-1",
			},
			targetProject: { projectId: "project-2" },
			targetWorkspace: {
				workspaceId: "move-workspace",
				rootPath: "/destination",
			},
		},
	};
	const required = {
		...admitted,
		state: "repair_required",
		targetInteractionProfile: "native_cli",
		failureKind: "launch_failed",
		providerCode: "launch_failed",
	};
	it("reconciles a lost repair response to the observed original-folder successor without another launch", async () => {
		useStore.setState({
			agents: [
				agentFixture({
					conversationId: "conversation-1",
					runtimeBinding: managedBindingFixture(),
				}),
			],
		});
		mocks.inspect.mockResolvedValue(required);
		mocks.inspectTransitionIntent.mockResolvedValue({
			...intent,
			...required,
			workspaceMovePlan: movePlan,
		});
		const move = await prepareAgentProjectMove("agent-1");
		const restored = {
			...result,
			state: "stable",
			providerId: "codex",
			providerConversationRef: "conversation-1",
			interactionProfile: "native_cli",
			launchSelection: intent.sourceLaunchSelection,
			sessionId: "session-2",
			workspaceId: "workspace-1",
			launchIdempotencyKey: "repair-key",
			transitionLineage: {
				operationId: "repair-1",
				predecessorOperationId: movePlan.operationId,
			},
			projectionContext: {
				...agentRuntimeProjectionContext("agent-1", "codex"),
				workspace: movePlan.workspaceMove.sourceWorkspace,
			},
			stopFence: {
				runnerPrincipal: "principal",
				runnerInstance: "runner",
				channelEpoch: "2",
				hostInstanceId: "host",
				terminalEpoch: "2",
			},
		};
		mocks.transition.mockImplementationOnce(async () => {
			mocks.inspect.mockResolvedValue(restored);
			throw new Error("repair response lost");
		});
		await move.repair(move.recoveredPlan!);
		expect(mocks.transition).toHaveBeenCalledOnce();
		expect(mocks.project).toHaveBeenCalledWith(
			"agent-1",
			expect.objectContaining(restored),
		);
	});
	it("refuses a different repair operation without submitting a replacement", async () => {
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "native_cli",
				expectedOperationId: "other-operation",
			}),
		).rejects.toThrow("conflict");
		expect(mocks.transition).not.toHaveBeenCalled();
	});
});

describe("Resume of a runtime change parked for repair", () => {
	const parked = {
		...admitted,
		state: "repair_required",
		failureKind: "launch_failed",
		providerCode: "codex_app_server_launch_failed",
	} as const;
	const repair = {
		operationId: parked.operationId,
		failureKind: parked.failureKind,
		providerCode: parked.providerCode,
		routeAuthority,
	};
	beforeEach(() => {
		useStore.setState({ agentRuntimeRepair: {} });
		mocks.inspect.mockResolvedValue(parked);
		mocks.inspectTransitionIntent.mockResolvedValue({ ...intent, ...parked });
	});

	it("restarts the Agent as it was before the change, as dure runs resume does", async () => {
		mocks.transition.mockResolvedValue({
			...result,
			interactionProfile: intent.sourceInteractionProfile,
			executionProfile: intent.sourceExecutionProfile,
			launchSelection: intent.sourceLaunchSelection,
		});
		await resumeAgentRuntimeRepair("agent-1", repair);
		expect(mocks.transition).toHaveBeenCalledOnce();
		expect(mocks.transition).toHaveBeenCalledWith({
			agentId: "agent-1",
			targetInteractionProfile: intent.sourceInteractionProfile,
			expectedSourceRevision: intent.sourceSelectionRevision,
			expectedOperationId: parked.operationId,
			targetExecutionProfile: intent.sourceExecutionProfile,
			// Not named: the backend starts it on the model it last ran on.
			targetLaunchSelection: undefined,
			routeAuthority,
		});
	});

	it("records the change a failed Resume parked and names it from its intent, so the next Resume repairs that one", async () => {
		const failure = new Error("agent_runtime_repair_required");
		const parkedAgain = { ...parked, operationId: "repair-2" };
		mocks.transition.mockImplementationOnce(async () => {
			mocks.inspect.mockResolvedValue(parkedAgain);
			throw failure;
		});
		await expect(resumeAgentRuntimeRepair("agent-1", repair)).rejects.toBe(
			failure,
		);
		// The intent's source runs in a terminal and its target in Chat.
		await vi.waitFor(() =>
			expect(useStore.getState().agentRuntimeRepair["agent-1"]).toEqual({
				...repair,
				operationId: "repair-2",
				change: "view",
				// Both on the provider's own login (#2662).
				account: null,
				from: null,
			}),
		);
		expect(mocks.inspectTransitionIntent).toHaveBeenLastCalledWith(parkedAgain);
	});

	it("submits nothing when the parked change is no longer the one shown", async () => {
		await expect(
			resumeAgentRuntimeRepair("agent-1", {
				...repair,
				operationId: "other-operation",
			}),
		).rejects.toThrow("conflict");
		expect(mocks.transition).not.toHaveBeenCalled();
	});
});

describe("reading a parked change afresh", () => {
	const parked = {
		...admitted,
		state: "repair_required",
		failureKind: "credential_unavailable",
		providerCode: "codex_app_server_credential_unavailable",
	} as const;
	beforeEach(() => {
		useStore.setState({
			agents: [
				agentFixture({
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "local",
						interactionSessionId: "interaction-1",
					},
				}),
			],
			agentRuntimeRepair: {},
		});
		mocks.inspectTransitionIntent.mockResolvedValue({ ...intent, ...parked });
	});

	it("shows a held wake without asking for repair and clears it on a later read", async () => {
		const wake = { ...admitted, stage: "source_stopped", journalRevision: 3 };
		mocks.inspect
			.mockResolvedValueOnce({ ...wake, conversationHolderSessionId: "session-held" })
			.mockResolvedValueOnce(wake);
		await refreshAgentRuntimeRepair("agent-1");
		expect(useStore.getState().agentRuntimeRepair["agent-1"]).toEqual({
			operationId: wake.operationId,
			routeAuthority,
			conversationHolderSessionId: "session-held",
		});
		expect(mocks.inspectTransitionIntent).not.toHaveBeenCalled();
		await refreshAgentRuntimeRepair("agent-1");
		expect(useStore.getState().agentRuntimeRepair["agent-1"]).toBeUndefined();
	});

	it("records a parked change only once its intent names it", async () => {
		let name!: (value: unknown) => void;
		mocks.inspect.mockResolvedValue(parked);
		mocks.inspectTransitionIntent.mockImplementationOnce(
			() => new Promise((resolve) => (name = resolve)),
		);
		await refreshAgentRuntimeRepair("agent-1");
		// Not yet named: nothing is offered for it.
		expect(useStore.getState().agentRuntimeRepair["agent-1"]).toBeUndefined();
		name({ ...intent, ...parked });
		await vi.waitFor(() =>
			expect(useStore.getState().agentRuntimeRepair["agent-1"]).toEqual({
				operationId: parked.operationId,
				failureKind: parked.failureKind,
				providerCode: parked.providerCode,
				routeAuthority,
				change: "view",
				account: null,
				from: null,
			}),
		);
	});

	it("keeps the account the change ran on before when the same change is read again (#2662)", async () => {
		mocks.inspect.mockResolvedValue(parked);
		mocks.inspectTransitionIntent.mockResolvedValue({
			...intent,
			...parked,
			sourceExecutionProfile: {
				kind: "credential_reference",
				reference_id: "account-a",
				credential_generation: "generation-0",
			},
		});
		await refreshAgentRuntimeRepair("agent-1");
		await vi.waitFor(() =>
			expect(useStore.getState().agentRuntimeRepair["agent-1"]?.from).toBe(
				"account-a",
			),
		);
		const reads = mocks.inspectTransitionIntent.mock.calls.length;
		await refreshAgentRuntimeRepair("agent-1");
		expect(useStore.getState().agentRuntimeRepair["agent-1"]).toMatchObject({
			change: "view",
			from: "account-a",
		});
		expect(mocks.inspectTransitionIntent).toHaveBeenCalledTimes(reads);
	});

	it("keeps a change the backend could not name, and records nothing from an older read that answers later", async () => {
		let answer!: (value: unknown) => void;
		mocks.inspect.mockImplementationOnce(
			() => new Promise((resolve) => (answer = resolve)),
		);
		const older = refreshAgentRuntimeRepair("agent-1");
		// Meanwhile a Resume fails, and its own read finds the change parked;
		// an older backend cannot name it.
		mocks.inspect.mockResolvedValue(parked);
		mocks.inspectTransitionIntent.mockRejectedValue(
			new Error("agent_runtime_repair_intent_unavailable"),
		);
		await expect(
			resumeAgentRuntimeRepair("agent-1", {
				operationId: parked.operationId,
				failureKind: parked.failureKind,
				providerCode: parked.providerCode,
				routeAuthority,
			}),
		).rejects.toThrow();
		await vi.waitFor(() =>
			expect(useStore.getState().agentRuntimeRepair["agent-1"]?.change).toBe(
				"unknown",
			),
		);
		// The older read answers that the runtime was stable.
		answer({ ...result, state: "stable" });
		await older;
		expect(useStore.getState().agentRuntimeRepair["agent-1"]?.change).toBe(
			"unknown",
		);
	});
});

describe("transitionAgentRuntime with two hosts sharing an agent ID", () => {
	const remoteAuthority = testDureBackendRouteAuthority(
		"ssh-dev",
		"backend-remote-1",
		"ssh-dev",
	);
	const localProject = {
		id: "project-local",
		name: "Local",
		path: "/repo",
		kind: "local" as const,
		isRepo: true,
	};
	const remoteProject = {
		id: "project-remote",
		name: "Remote",
		path: "/srv/repo",
		kind: "ssh" as const,
		sshHostId: "ssh-dev",
		isRepo: true,
	};
	const localAgent = agentFixture({
		id: "agent-1",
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
		id: "agent-1",
		provider: "claude",
		projectId: remoteProject.id,
		sessionId: "sess-remote",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "ssh-dev",
			backendProfileId: "ssh-dev",
			sessionId: "sess-remote",
			workspaceId: "ws-remote",
			createIdempotencyKey: "create-remote-1",
			commandBridgeNonce: "nonce-remote-1",
		},
	});

	beforeEach(() => {
		useStore.setState({
			agents: [localAgent, remoteAgent],
			projects: [localProject, remoteProject],
		});
		const remoteStable = {
			state: "stable" as const,
			agentId: "agent-1",
			interactionProfile: "native_cli" as const,
			executionProfile: { kind: "provider_default" as const },
			selectionRevision: 2,
			sessionId: "sess-remote",
			providerConversationRef: null,
			launchSelection: {
				model: "claude-opus-4-6",
				effort: "high",
				permissionMode: "default" as const,
			},
			backend: { id: "ssh-dev", generation: "backend-remote-1" },
			backendProfileId: "ssh-dev",
			routeAuthority: remoteAuthority,
		};
		mocks.inspect.mockResolvedValue(remoteStable);
		mocks.transition.mockResolvedValue({
			...remoteStable,
			selectionRevision: 3,
			launchSelection: {
				model: "claude-sonnet-4-6",
				effort: "high",
				permissionMode: "default" as const,
			},
		});
		mocks.project.mockReturnValue({
			ownerKey: "remote-owner",
			routeAuthority: remoteAuthority,
			selectionRevision: 2,
			launchSelection: remoteStable.launchSelection,
		});
	});

	it("reaches only the remote backend when backendProfileId matches the remote agent", async () => {
		await transitionAgentRuntime({
			agentId: "agent-1",
			backendProfileId: "ssh-dev",
			expectedRouteAuthority: remoteAuthority,
			targetInteractionProfile: "preserve",
			targetLaunchSelectionUpdate: (source) => ({
				...source,
				model: "claude-sonnet-4-6",
			}),
		});

		expect(mocks.createClient).toHaveBeenCalledWith({ profileId: "ssh-dev" });
		expect(mocks.createClient).not.toHaveBeenCalledWith({ profileId: "local" });
		expect(mocks.transition).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-1",
				routeAuthority: remoteAuthority,
				targetLaunchSelection: expect.objectContaining({
					model: "claude-sonnet-4-6",
				}),
			}),
		);
		expect(mocks.project).toHaveBeenCalledWith(
			"agent-1",
			expect.objectContaining({ backendProfileId: "ssh-dev" }),
			"ssh-dev",
		);
	});

	it("declines an ambiguous bare ID without inspecting or mutating either host", async () => {
		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				targetInteractionProfile: "preserve",
				targetLaunchSelectionUpdate: (source) => ({
					...source,
					model: "claude-sonnet-4-6",
				}),
			}),
		).rejects.toThrow(AmbiguousAgentRuntimeTargetError);

		expect(mocks.inspect).not.toHaveBeenCalled();
		expect(mocks.transition).not.toHaveBeenCalled();
		expect(mocks.project).not.toHaveBeenCalled();
	});

	it("declines when two records share both agent ID and backend profile", async () => {
		useStore.setState({
			agents: [
				localAgent,
				remoteAgent,
				{ ...remoteAgent, sessionId: "sess-remote-2" },
			],
			projects: [localProject, remoteProject],
		});

		await expect(
			transitionAgentRuntime({
				agentId: "agent-1",
				backendProfileId: "ssh-dev",
				targetInteractionProfile: "preserve",
				targetLaunchSelectionUpdate: (source) => ({
					...source,
					model: "claude-sonnet-4-6",
				}),
			}),
		).rejects.toThrow(AmbiguousAgentRuntimeTargetError);

		expect(mocks.inspect).not.toHaveBeenCalled();
		expect(mocks.transition).not.toHaveBeenCalled();
		expect(mocks.project).not.toHaveBeenCalled();
	});
});

describe("a change that may wait for the agent's rest (#3902)", () => {
	const source = {
		model: "opus",
		effort: "high",
		permissionMode: "default",
	} as const;
	const resting = { ...asItWas, launchSelection: source };
	const waiting = (choice: object, cause?: string) => ({
		changeId: "change-1",
		askedRevision: 2,
		choice,
		askedAtMs: 1_000,
		deadlineMs: 2_000,
		...(cause !== undefined && { cause }),
	});
	const work = {
		kind: "credential_reference",
		reference_id: "work",
		credential_generation: 1,
	};
	/** Whether the agent's backend keeps a change for the agent's rest. */
	const backendKeeps = (keeps: boolean) =>
		mocks.profiles.mockReturnValue([
			{
				id: "local",
				protocolSupported: true,
				missingCapabilities: keeps
					? []
					: ["agent_runtime.transition.at_rest.v1"],
			},
		]);
	const busy = () =>
		new DureAgentRuntimeSourceActiveError(refused("agent_runtime_source_busy"), 2);
	const sentToWait = () =>
		mocks.transitionAtRest.mock.calls.map(([request]) => request);
	const shownOnRecord = () =>
		mocks.projectAtRest.mock.calls.map(([, atRest]) => atRest);
	const shownLast = () => shownOnRecord().slice(-1)[0];
	const lowEffort: AgentWaitingChangeEdit = {
		settings: (base) => ({ ...base, effort: "low" }),
	};

	beforeEach(() => {
		backendKeeps(true);
		mocks.inspect.mockResolvedValue(resting);
		mocks.project.mockReturnValue({
			selectionRevision: resting.selectionRevision,
		});
		mocks.prepare.mockResolvedValue(work);
	});

	it("is kept by the backend of a working agent, and the agent's record shows what it keeps", async () => {
		const kept = waiting({ effort: { id: "low" } });
		mocks.transitionAtRest.mockResolvedValue({ kind: "waits", atRest: kept });
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: lowEffort }),
		).resolves.toEqual({ kind: "waits", atRest: kept });
		expect(sentToWait()).toEqual([
			expect.objectContaining({
				agentId: "agent-1",
				targetInteractionProfile: "native_cli",
				expectedSourceRevision: 2,
				sourceStopPolicy: "preserve",
				targetLaunchSelection: { ...source, effort: "low" },
				atRest: {},
			}),
		]);
		expect(mocks.transition).not.toHaveBeenCalled();
		// First what the backend showed before the request, then its answer.
		expect(shownOnRecord()).toEqual([undefined, kept]);
	});

	it("is built over what waits at the backend, and replaces exactly that", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: waiting({ model: { id: "sonnet" } }),
		});
		const kept = waiting({ model: { id: "sonnet" }, account: { id: "work" } });
		mocks.transitionAtRest.mockResolvedValue({ kind: "waits", atRest: kept });
		await transitionAgentRuntimeAtRest({
			agentId: "agent-1",
			edit: { account: { id: "work" } },
		});
		expect(sentToWait()).toEqual([
			expect.objectContaining({
				targetLaunchSelection: { ...source, model: "sonnet" },
				targetExecutionProfile: work,
				atRest: { replaces: "change-1" },
			}),
		]);
	});

	it("loses a part by the same request built without it, and the last part removes the change", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: waiting({ model: { id: "sonnet" } }),
		});
		// The agent already runs on what is asked: its backend keeps nothing.
		mocks.transitionAtRest.mockResolvedValue({ kind: "applied", result });
		await expect(
			transitionAgentRuntimeAtRest({
				agentId: "agent-1",
				edit: { settings: "drop" },
			}),
		).resolves.toEqual({ kind: "applied", result });
		expect(sentToWait()).toEqual([
			expect.objectContaining({
				targetInteractionProfile: "native_cli",
				targetLaunchSelection: undefined,
				atRest: { replaces: "change-1" },
			}),
		]);
		expect(mocks.projectAtRest).toHaveBeenCalled();
		expect(shownLast()).toBeUndefined();
	});

	it("does not carry on a change that ended without applying: the new pick replaces it", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: waiting({ model: { id: "sonnet" } }, "deadline_passed"),
		});
		mocks.transitionAtRest.mockResolvedValue({
			kind: "waits",
			atRest: waiting({ effort: { id: "low" } }),
		});
		await transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: lowEffort });
		expect(sentToWait()).toEqual([
			expect.objectContaining({
				targetLaunchSelection: { ...source, effort: "low" },
				atRest: { replaces: "change-1" },
			}),
		]);
	});

	it("moves a terminal agent into Chat on the login it runs on, unless another waits", async () => {
		mocks.transitionAtRest.mockResolvedValue({
			kind: "waits",
			atRest: waiting({ interactionProfile: "structured_protocol" }),
		});
		await transitionAgentRuntimeAtRest({
			agentId: "agent-1",
			edit: { chat: true },
		});
		expect(sentToWait()).toEqual([
			expect.objectContaining({
				targetInteractionProfile: "structured_protocol",
				targetExecutionProfile: work,
				atRest: {},
			}),
		]);
	});

	it("applies at once with everything that waits, and stops only an agent that is still working", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: waiting({ effort: { id: "low" } }),
		});
		mocks.transition.mockRejectedValueOnce(busy()).mockResolvedValue(result);
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: {}, now: true }),
		).resolves.toEqual({ kind: "applied", result });
		expect(
			mocks.transition.mock.calls.map(([request]) => [
				request.sourceStopPolicy,
				request.expectedSourceRevision,
				request.targetLaunchSelection,
			]),
		).toEqual([
			["preserve", 2, { ...source, effort: "low" }],
			["discard", 2, { ...source, effort: "low" }],
		]);
		// The ordinary request ends the change it was built on.
		expect(mocks.transitionAtRest).not.toHaveBeenCalled();
		expect(mocks.projectAtRest).toHaveBeenCalled();
		expect(shownLast()).toBeUndefined();
	});

	it("asks again at once for a change that ended without applying", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: waiting({ effort: { id: "low" } }, "deadline_passed"),
		});
		mocks.transition.mockResolvedValue(result);
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: {}, now: true }),
		).resolves.toEqual({ kind: "applied", result });
		expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				sourceStopPolicy: "preserve",
				targetLaunchSelection: { ...source, effort: "low" },
			}),
		);
		expect(shownLast()).toBeUndefined();
	});

	// "Interrupt and apply now" on a change that ended does what it says: a
	// working agent is stopped for it, and nothing is asked to wait again.
	it("interrupts a working agent to apply a change that ended, and asks for no other wait", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: waiting({ effort: { id: "low" } }, "deadline_passed"),
		});
		mocks.transition.mockRejectedValueOnce(busy()).mockResolvedValue(result);
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: {}, now: true }),
		).resolves.toEqual({ kind: "applied", result });
		expect(
			mocks.transition.mock.calls.map(([request]) => [
				request.sourceStopPolicy,
				request.targetLaunchSelection,
			]),
		).toEqual([
			["preserve", { ...source, effort: "low" }],
			["discard", { ...source, effort: "low" }],
		]);
		expect(mocks.transitionAtRest).not.toHaveBeenCalled();
		expect(shownLast()).toBeUndefined();
	});

	it("asks its backend to tell the agent to go on, and keeps the change alone where that backend can't (#4621)", async () => {
		const kept = { ...waiting({ effort: { id: "low" } }), goesOnFrom: "epoch-1:stop-1" };
		mocks.transitionAtRest.mockResolvedValueOnce({ kind: "waits", atRest: kept, reasonCode: "agent_background_work" });
		const edit = { ...lowEffort, goesOn: true as const };
		await expect(transitionAgentRuntimeAtRest({ agentId: "agent-1", edit })).resolves.toEqual({
			kind: "waits",
			atRest: kept,
		});
		const alone = waiting({ effort: { id: "low" } });
		mocks.transitionAtRest
			.mockRejectedValueOnce(
				new DureBackendRequestError("backend_transport_capability_missing", "older", { kind: "contract" }, {
					capability: "agent_runtime.transition.at_rest.goes_on.v1",
				}),
			)
			.mockResolvedValueOnce({ kind: "waits", atRest: alone, reasonCode: "agent_background_work" });
		await expect(transitionAgentRuntimeAtRest({ agentId: "agent-1", edit })).resolves.toMatchObject({ atRest: alone });
		expect(sentToWait().map(({ atRest }) => atRest)).toEqual([{ goesOn: true }, { goesOn: true }, {}]);
	});

	it("sends no second press to go on while its backend already keeps one (#4621)", async () => {
		mocks.inspect.mockResolvedValue({
			...resting,
			atRest: { ...waiting({ model: { id: "neon" } }), goesOnFrom: "epoch-1:stop-1" },
		});
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: { ...lowEffort, goesOn: true } }),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(mocks.transitionAtRest).not.toHaveBeenCalled();
	});

	it("is not applied at once when nothing waits", async () => {
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: {}, now: true }),
		).rejects.toThrow("client_agent_runtime_transition_conflict");
		expect(mocks.transition).not.toHaveBeenCalled();
		expect(mocks.transitionAtRest).not.toHaveBeenCalled();
	});

	it("goes as the request it always was to a backend that keeps none, whose busy answer stays a refusal", async () => {
		backendKeeps(false);
		mocks.transition.mockRejectedValue(busy());
		await expect(
			transitionAgentRuntimeAtRest({ agentId: "agent-1", edit: lowEffort }),
		).rejects.toBeInstanceOf(DureAgentRuntimeSourceActiveError);
		expect(mocks.transition).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				sourceStopPolicy: "preserve",
				targetLaunchSelection: { ...source, effort: "low" },
			}),
		);
		expect(mocks.transitionAtRest).not.toHaveBeenCalled();
		expect(shownOnRecord()).toEqual([undefined]);
	});
});
