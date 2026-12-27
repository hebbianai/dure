// @vitest-environment jsdom
// A Terminal of no project in this window whose backend first learned of it by
// adoption (#4225). Only the transport is faked: the clients, the validation
// and the store projection are the app's own.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startStoppedAgentRuntime } from "@/lib/agents/agentRuntimeStart";
import { transitionAgentRuntime } from "@/lib/agents/agentRuntimeTransitionAction";
import { BACKEND_FEATURES, type TauriCoreModule } from "@/lib/ipc/core";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { recoverManagedConversationPane } from "@/lib/sessions/managed/managedConversationRecovery";
import { durableAppStorage, useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import {
	agentRuntimeBackendEnvelope,
	agentRuntimeProjectionContext,
	nativeRuntimeReceipt,
} from "@/test/dureAgentRuntimeFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent } from "@/types";

const transport = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<TauriCoreModule>()),
	invoke: transport.invoke,
}));

const CONFLICT = "client_agent_runtime_transition_conflict";
const CLOSED = "session_checkout_closing: checkout claim admission is closed";
const CONVERSATION = "conversation-1";
const RUNTIME_WORKSPACE = "workspace-1";
const FOLDER = "/repo/.worktrees/agent-1";
const PROVIDER_DEFAULT = { kind: "provider_default" } as const;
const WRITES = [
	"agent_checkpoint.binding.ensure",
	"agent_runtime.hibernate",
	"agent_runtime.wake",
	"agent_runtime.transition",
];

type Place = "local" | "ssh";
/** What the faked backend holds for the one Agent. */
interface Backend {
	authority: DureBackendRouteAuthorityV1;
	state: "unmanaged" | "stable" | "dormant";
	session: number;
	conversation: string | null;
	runtimeWorkspaceId: string;
	folder: string;
	registeredProjectId?: string;
	/** The Chat it runs, in place of a Terminal session. */
	chat?: true;
}
let backend: Backend;
let writes: [operation: string, body: Record<string, unknown>][];

const sessionId = (session: number) => `session-${session}`;
const stopFence = (session: number) =>
	stopFenceFixture({ terminalEpoch: `terminal-${session}` });

function terminalOn(place: Place): Agent {
	const shared = {
		sessionId: sessionId(1),
		workspaceId: RUNTIME_WORKSPACE,
		createIdempotencyKey: "launch-1",
		stopFence: stopFence(1),
	};
	return managedAgentFixture({
		provider: "claude",
		projectId: "project-of-another-window",
		worktreePath: FOLDER,
		sessionId: sessionId(1),
		sessionKind: place === "ssh" ? "ssh" : "pty",
		conversationId: CONVERSATION,
		runtimeBinding:
			place === "ssh"
				? {
						schemaVersion: 1,
						runtime: "hmux_managed_v1",
						source: "ssh",
						hostId: "ssh-dev",
						commandBridgeNonce: "bridge-1",
						backendProfileId: "ssh-dev",
						...shared,
					}
				: managedBindingFixture({ backendProfileId: "local", ...shared }),
	});
}

/** As `agent_runtime_projection_context.rs` answers: the project is made up
 * from the runtime workspace, and its folder is the first adopted pane's. */
function projectionContext() {
	const context = agentRuntimeProjectionContext();
	const { registeredProjectId, runtimeWorkspaceId, folder } = backend;
	const workspaceId = registeredProjectId
		? "workspace-domain-1"
		: "agent-workspace:agent-1";
	const projectId = registeredProjectId ?? `hmux-project:${runtimeWorkspaceId}`;
	return {
		...context,
		identity: registeredProjectId
			? { kind: "registered" }
			: { kind: "checkpoint_bootstrap", runtimeWorkspaceId },
		agent: { ...context.agent, workspaceId },
		workspace: { workspaceId, projectId, rootPath: folder },
		project: { projectId, rootPath: "/first/adopted/pane" },
	};
}

function observation() {
	const common = { schemaVersion: 1, agentId: "agent-1" };
	if (backend.state === "unmanaged") return { ...common, state: "unmanaged" };
	if (backend.state === "dormant")
		return {
			...common,
			state: "transitioning",
			stage: "source_stopped",
			operationId: `sleep-${backend.session}`,
			journalRevision: 2,
			targetInteractionProfile: "native_cli",
			targetExecutionProfile: PROVIDER_DEFAULT,
			deferredTarget: { state: "waiting" },
			projectionContext: projectionContext(),
		};
	if (backend.chat) {
		const { receipt } = agentRuntimeBackendEnvelope().result;
		return {
			schemaVersion: 1,
			state: "stable",
			projectionContext: projectionContext(),
			receipt: { ...receipt, selectionRevision: backend.session },
		};
	}
	const receipt = nativeRuntimeReceipt(
		PROVIDER_DEFAULT,
		backend.session,
		`launch-${backend.session}`,
	);
	const { authority } = receipt.authority;
	return {
		schemaVersion: 1,
		state: "stable",
		projectionContext: projectionContext(),
		receipt: {
			...receipt,
			providerConversationRef: backend.conversation,
			authority: {
				...receipt.authority,
				authority: {
					...authority,
					...stopFence(backend.session),
					runtimeWorkspaceId: backend.runtimeWorkspaceId,
					binding: {
						...authority.binding,
						sessionId: sessionId(backend.session),
						providerConversationId: backend.conversation,
					},
				},
			},
		},
	};
}

function answer(operation: string, body: Record<string, unknown>) {
	if (WRITES.includes(operation)) writes.push([operation, body]);
	switch (operation) {
		case "agent_runtime.projection.inspect":
			return observation();
		case "agent_checkpoint.binding.ensure":
			backend.state = "stable";
			backend.conversation = CONVERSATION;
			return {
				schemaVersion: 1,
				identity: {
					agentId: body.agentId,
					sessionId: body.sessionId,
					bindingGeneration: 1,
				},
			};
		case "agent_runtime.hibernate":
			backend.state = "dormant";
			if (!body.endedConversation) return observation();
			backend.conversation = CONVERSATION;
			backend.session += 1;
			backend.state = "stable";
			return observation();
		case "agent_runtime.wake":
			backend.session += 1;
			backend.state = "stable";
			return observation();
		case "agent_runtime.transition": {
			backend.session += 1;
			backend.chat =
				body.targetInteractionProfile === "structured_protocol"
					? true
					: undefined;
			const { receipt } = observation();
			return {
				schemaVersion: 1,
				receipt: { ...receipt, ...(body.targetLaunchSelection as object) },
			};
		}
		default:
			throw new Error(`Unexpected backend operation: ${operation}`);
	}
}

function open(place: Place, patch: Partial<Backend> = {}) {
	const profile = place === "ssh" ? "ssh-dev" : "local";
	backend = {
		authority: testDureBackendRouteAuthority(profile, "one", profile),
		state: "stable",
		session: 1,
		conversation: CONVERSATION,
		runtimeWorkspaceId: RUNTIME_WORKSPACE,
		folder: FOLDER,
		...patch,
	};
	useStore.setState({ agents: [terminalOn(place)] });
}

const shown = () => useStore.getState().agents[0];
const resume = () =>
	recoverManagedConversationPane("agent-1", "agent:agent-1", CONVERSATION);
const changeModel = () =>
	transitionAgentRuntime({
		agentId: "agent-1",
		targetInteractionProfile: "preserve",
		targetLaunchSelectionUpdate: (source) => ({ ...source, model: "sonnet" }),
	});
const operations = () => writes.map(([operation]) => operation);

/** A refusal by identity, before the backend or a Host could be blamed. */
async function expectRefusal(action: Promise<unknown>) {
	const error = await action.then(
		() => undefined,
		(cause: Error & { code?: string }) => cause,
	);
	expect([
		CONFLICT,
		"client_backend_host_mismatch",
		"backend_transport_authority_changed",
	]).toContain(error?.code ?? error?.message);
}

/** The project the backend made up appears nowhere it could be kept. */
function expectNoInventedProject() {
	expect(shown().projectId).toBe("project-of-another-window");
	expect(useStore.getState().projects).toEqual([]);
	expect(JSON.stringify([useStore.getState().agents, writes])).not.toContain(
		"hmux-project:",
	);
}

beforeEach(() => {
	writes = [];
	useStore.setState({
		projects: [],
		accounts: [],
		sshHosts: ["ssh-dev", "ssh-other"].map((id) => ({
			id,
			name: id,
			host: id === "ssh-dev" ? "backend.example.test" : "other.example.test",
			port: 22,
			user: "dure",
			auth: "auto" as const,
		})),
		agentRuntimeLaunchPresentation: {},
		agentRuntimeRepair: {},
	});
	transport.invoke.mockImplementation(
		async (command: string, args: Record<string, never>) => {
			if (command === "dure_backend_route_assert") return backend.authority;
			if (command === "dure_backend_request")
				return {
					schemaVersion: 1,
					backendId: backend.authority.backend.id,
					backendGeneration: backend.authority.backend.generation,
					routeAuthority: backend.authority,
					result: answer(args.operation, args.body),
				};
			if (command === "app_caps")
				return {
					protocolVersion: Number.MAX_SAFE_INTEGER,
					features: Object.values(BACKEND_FEATURES),
				};
			// The Host of this computer refuses the ended session's own Resume.
			if (command === "hmux_managed_create_advance_v1")
				return {
					schemaVersion: 1,
					state: "rejected",
					code: "managed_create_rejected",
					message: CLOSED,
				};
			if (command === "hmux_resolve_managed_rehost")
				return { state: "not_found", source: args };
			if (command === "hmux_reconcile_managed_recovery") return null;
			// The SSH Host says that the session ended.
			if (command === "remote_hmux_known_host_fingerprints")
				throw {
					code: "hmux_session_exited",
					message: "the session exited",
					retryDirective: "never",
				};
			throw new Error(`Unexpected command: ${command}`);
		},
	);
});
afterEach(async () => {
	await durableAppStorage.flush();
	transport.invoke.mockReset();
});

describe.each(["local", "ssh"] as const)(
	"Resume of an ended %s Terminal without a project here",
	(place) => {
		it("moves the pane to the session the backend woke, and so does the next one", async () => {
			open(place);
			for (const session of [2, 3]) {
				await resume();
				expect(backend.session).toBe(session);
				expect(shown()).toMatchObject({
					sessionId: sessionId(session),
					worktreePath: FOLDER,
					conversationId: CONVERSATION,
					runtimeBinding: {
						source: place,
						hostId: place === "ssh" ? "ssh-dev" : "local",
						backendProfileId: backend.authority.profileId,
						sessionId: sessionId(session),
						workspaceId: RUNTIME_WORKSPACE,
						stopFence: stopFence(session),
					},
				});
			}
			expect(operations()).toEqual([
				"agent_runtime.hibernate",
				"agent_runtime.wake",
				"agent_runtime.hibernate",
				"agent_runtime.wake",
			]);
			expectNoInventedProject();
		});

		it("moves the pane when the backend had not recorded the conversation", async () => {
			open(place, { conversation: null });
			await resume();
			expect(operations()).toEqual(
				place === "ssh"
					? ["agent_runtime.hibernate"]
					: ["agent_runtime.hibernate", "agent_runtime.wake"],
			);
			expect(shown().sessionId).toBe(sessionId(2));
			expectNoInventedProject();
		});

		it("moves the pane when an earlier Resume had left the Agent asleep", async () => {
			open(place, { state: "dormant" });
			await resume();
			expect(operations()).toEqual(["agent_runtime.wake"]);
			expect(shown().sessionId).toBe(sessionId(2));
			expectNoInventedProject();
		});
	},
);

it("refuses the session another window resumed when this one can't show it", async () => {
	open("ssh", { registeredProjectId: "backend-project", session: 2 });
	const before = shown();
	await expectRefusal(resume());
	expect(writes).toEqual([]);
	expect(shown()).toBe(before);
});

it("wakes a resting Chat registered under another project ID, as before", async () => {
	open("local");
	await transitionAgentRuntime({
		agentId: "agent-1",
		targetInteractionProfile: "structured_protocol",
	});
	backend.state = "dormant";
	backend.registeredProjectId = "backend-project";
	writes = [];
	await expect(startStoppedAgentRuntime("agent-1", "local")).resolves.toBe(
		true,
	);
	expect(operations()).toEqual(["agent_runtime.wake"]);
	expect(shown().interactionProfile?.kind).toBe("structured_protocol");
});

it("leaves the project of this window to answer as before", async () => {
	open("local", { runtimeWorkspaceId: "workspace-2" });
	const project = {
		id: shown().projectId,
		name: "Project",
		path: "/repo",
		kind: "local" as const,
		isRepo: true,
	};
	useStore.setState({ projects: [project] });
	await resume();
	expect(shown()).toMatchObject({
		projectId: project.id,
		sessionId: sessionId(2),
		runtimeBinding: { workspaceId: "workspace-2" },
	});
	expect(useStore.getState().projects).toEqual([project]);
});

describe.each(["local", "ssh"] as const)(
	"a change of a %s Terminal without a project here",
	(place) => {
		it.each([
			["does not know yet", { state: "unmanaged" }],
			["knows without its conversation", { conversation: null }],
		] as const)(
			"adopts one its backend %s, then shows the change",
			async (_, patch) => {
				open(place, patch);
				await changeModel();
				expect(operations()).toEqual([
					"agent_checkpoint.binding.ensure",
					"agent_runtime.transition",
				]);
				expect(writes[0][1]).toMatchObject({
					sessionId: sessionId(1),
					workspaceId: RUNTIME_WORKSPACE,
					worktreePath: FOLDER,
				});
				expect(shown()).toMatchObject({
					sessionId: sessionId(2),
					worktreePath: FOLDER,
					runtimeBinding: { source: place, sessionId: sessionId(2) },
				});
				expectNoInventedProject();
			},
		);

		it("goes to Chat and comes back", async () => {
			open(place);
			const switchTo = (
				targetInteractionProfile: "native_cli" | "structured_protocol",
			) =>
				transitionAgentRuntime({
					agentId: "agent-1",
					targetInteractionProfile,
				});
			await switchTo("structured_protocol");
			expect(shown().runtimeBinding).toBeUndefined();
			expect(shown().interactionProfile).toMatchObject({
				backendProfileId: backend.authority.profileId,
			});
			await switchTo("native_cli");
			expect(shown()).toMatchObject({
				sessionId: sessionId(3),
				runtimeBinding: {
					source: place,
					hostId: place === "ssh" ? "ssh-dev" : "local",
					workspaceId: RUNTIME_WORKSPACE,
				},
			});
			expectNoInventedProject();
		});

		const elsewhere = testDureBackendRouteAuthority(
			"other",
			"one",
			"ssh-other",
		);
		const mismatches: [string, Partial<Backend>][] = [
			["another checkout path", { folder: "/repo/.worktrees/agent-2" }],
			["another runtime workspace", { runtimeWorkspaceId: "workspace-2" }],
			["another backend", { authority: elsewhere }],
			[
				"another Host",
				{
					authority:
						place === "ssh"
							? {
									...testDureBackendRouteAuthority("ssh-dev", "one", "ssh-dev"),
									target: {
										source: "ssh",
										hostId: "ssh-other",
										remote: {
											host: "other.example.test",
											port: 22,
											user: "dure",
										},
									},
								}
							: {
									...testDureBackendRouteAuthority("local", "one"),
									target: elsewhere.target,
								},
				},
			],
			[
				"a project registered under another ID",
				{ registeredProjectId: "backend-project" },
			],
		];

		it.each(mismatches)("refuses %s with nothing written", async (_, patch) => {
			for (const [state, act] of [
				[{}, resume],
				[{ state: "dormant" }, resume],
				[{}, changeModel],
				[{ conversation: null }, changeModel],
			] as const) {
				open(place, { ...patch, ...state });
				const before = shown();
				await expectRefusal(act());
				expect(writes).toEqual([]);
				expect(shown()).toBe(before);
			}
		});

		it.each(mismatches.slice(2, 4))(
			"adopts nothing on %s",
			async (_, patch) => {
				open(place, { ...patch, state: "unmanaged" });
				await expectRefusal(changeModel());
				expect(writes).toEqual([]);
			},
		);

		it("adopts none that a Run started: its backend may hold it under a project of its own", async () => {
			open(place, {
				state: "unmanaged",
				registeredProjectId: "backend-project",
			});
			useStore.setState({
				agents: [
					{
						...shown(),
						canonicalSpawn: {
							schemaVersion: 1,
							backendProfileId: backend.authority.profileId,
							operationId: "run-1",
						},
					},
				],
			});
			await expect(changeModel()).rejects.toThrow(CONFLICT);
			expect(writes).toEqual([]);
		});
	},
);
