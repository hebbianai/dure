import { describe, expect, it, vi } from "vitest";
import { ManagedCreateRetrySameError } from "@/lib/hmux/managed/managedCreateResolution";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";
import {
	isClosedManagedSourceLineage,
	type ManagedClosedLineageWakeDependencies,
	wakeClosedManagedLineage,
} from "./managedClosedLineageWake";

const project: Project = {
	id: "project-1",
	name: "Project",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

const routeAuthority = { profileId: "local" } as never;

/** The Session whose Resume failed, as the backend still selects it. */
const FAILED = "session-1";
const STABLE = {
	state: "stable",
	interactionProfile: "native_cli",
	sessionId: FAILED,
	providerConversationRef: "conversation-1",
	selectionRevision: 3,
	routeAuthority,
};

function dependencies(
	responses: {
		inspect?: unknown;
		hibernate?: unknown;
		wake?: unknown;
		snapshot?: ReturnType<ManagedClosedLineageWakeDependencies["snapshot"]>;
	} = {},
) {
	const client = {
		inspect: vi.fn().mockResolvedValue(responses.inspect ?? STABLE),
		hibernate: vi.fn().mockResolvedValue(
			responses.hibernate ?? {
				state: "dormant",
				stage: "source_stopped",
				operationId: "runtime-transition-1",
				journalRevision: 2,
			},
		),
		wake: vi
			.fn()
			.mockResolvedValue(
				responses.wake ?? { state: "stable", sessionId: "session-woken" },
			),
	};
	const project_ = vi.fn();
	const deps: ManagedClosedLineageWakeDependencies = {
		snapshot: () => ({
			agents: [agentFixture({ runtimeBinding: managedBindingFixture() })],
			projects: [project],
			...responses.snapshot,
		}),
		client: () => client as never,
		assertShowable: vi.fn(),
		project: project_,
	};
	return { deps, client, project: project_ };
}

describe("closed managed source lineage", () => {
	it("recognizes only the checkout-closing refusal, wrapped or plain", () => {
		const message =
			"session_checkout_closing: checkout claim admission is closed";
		expect(
			isClosedManagedSourceLineage(
				new ManagedCreateRetrySameError(
					"create_retryable",
					"managed_create_outcome_unknown",
					message,
				),
			),
		).toBe(true);
		expect(isClosedManagedSourceLineage(message)).toBe(true);
		for (const other of [
			"session_checkout_unprepared: binding is not durable",
			"managed_create_outcome_unknown",
			new Error("worktree_identity_changed: replacement left its cwd"),
		]) {
			expect(isClosedManagedSourceLineage(other)).toBe(false);
		}
	});

	it("wakes the exact conversation on a new root through the backend and projects it", async () => {
		const { deps, client, project: projectRuntime } = dependencies();

		const woken = await wakeClosedManagedLineage(
			"agent-1",
			"conversation-1",
			FAILED,
			deps,
		);

		expect(client.hibernate).toHaveBeenCalledWith({
			agentId: "agent-1",
			expectedSourceRevision: 3,
			routeAuthority,
		});
		expect(client.wake).toHaveBeenCalledWith(
			expect.objectContaining({
				state: "dormant",
				operationId: "runtime-transition-1",
			}),
			"conversation-1",
		);
		expect(projectRuntime).toHaveBeenCalledWith("agent-1", woken);
		expect(woken).toMatchObject({ sessionId: "session-woken" });
	});

	it("does not hibernate a runtime the backend no longer reports as stable", async () => {
		const {
			deps,
			client,
			project: projectRuntime,
		} = dependencies({
			inspect: { state: "closed" },
		});

		await expect(
			wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
		).rejects.toThrow("managed_runtime_recovery_source_closed");
		expect(client.hibernate).not.toHaveBeenCalled();
		expect(projectRuntime).not.toHaveBeenCalled();
	});

	it.each([
		["a Session another window started", { sessionId: "session-2" }],
		[
			"a Chat runtime",
			{ interactionProfile: "structured_protocol", sessionId: undefined },
		],
	])("shows %s instead of putting it to sleep", async (_name, running) => {
		const inspect = { ...STABLE, ...running };
		const { deps, client, project: projectRuntime } = dependencies({ inspect });

		await expect(
			wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
		).resolves.toBe(inspect);
		expect(client.hibernate).not.toHaveBeenCalled();
		expect(client.wake).not.toHaveBeenCalled();
		expect(projectRuntime).toHaveBeenCalledExactlyOnceWith("agent-1", inspect);
	});

	it.each([FAILED, "session-2"])(
		"stops nothing when %s is in another conversation",
		async (sessionId) => {
			const {
				deps,
				client,
				project: projectRuntime,
			} = dependencies({
				inspect: {
					...STABLE,
					sessionId,
					providerConversationRef: "conversation-2",
				},
			});

			await expect(
				wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
			).rejects.toThrow("client_agent_runtime_transition_conflict");
			expect(client.hibernate).not.toHaveBeenCalled();
			expect(client.wake).not.toHaveBeenCalled();
			expect(projectRuntime).not.toHaveBeenCalled();
		},
	);

	it("wakes a Session on this computer whose conversation the backend has not recorded", async () => {
		const { deps, client } = dependencies({
			inspect: { ...STABLE, providerConversationRef: null },
		});
		await wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps);
		expect(client.hibernate).toHaveBeenCalledExactlyOnceWith({
			agentId: "agent-1",
			expectedSourceRevision: 3,
			routeAuthority,
		});
		expect(client.wake).toHaveBeenCalledOnce();
	});

	describe("an SSH Session whose conversation the backend has not recorded", () => {
		const snapshot = {
			agents: [
				agentFixture({
					runtimeBinding: {
						schemaVersion: 1,
						runtime: "hmux_managed_v1",
						source: "ssh",
						hostId: "host-1",
						sessionId: FAILED,
						workspaceId: "workspace-1",
						createIdempotencyKey: "create-1",
						commandBridgeNonce: "bridge-1",
						backendProfileId: "profile-1",
					},
				}),
			],
			projects: [{ ...project, kind: "ssh" as const, sshHostId: "host-1" }],
		};
		const unrecorded = { ...STABLE, providerConversationRef: null };
		const started = { state: "stable", sessionId: "session-2" };

		it.each([
			["the conversation this app recorded", "conversation-1"],
			["a new one", null],
		])("starts on %s, in one request", async (_name, conversationId) => {
			const {
				deps,
				client,
				project: projectRuntime,
			} = dependencies({ inspect: unrecorded, hibernate: started, snapshot });
			await expect(
				wakeClosedManagedLineage("agent-1", conversationId, FAILED, deps),
			).resolves.toBe(started);
			expect(client.hibernate).toHaveBeenCalledExactlyOnceWith({
				agentId: "agent-1",
				expectedSourceRevision: 3,
				routeAuthority,
				wakeAfterStop: true,
				endedConversation: { id: conversationId },
			});
			expect(client.wake).not.toHaveBeenCalled();
			expect(projectRuntime).toHaveBeenCalledExactlyOnceWith(
				"agent-1",
				started,
			);
		});

		it("starts on the backend its binding records when the Agent has no project here", async () => {
			const { deps, client } = dependencies({
				inspect: unrecorded,
				hibernate: started,
				snapshot: { ...snapshot, projects: [] },
			});
			const open = vi.fn(() => client as never);
			await expect(
				wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, {
					...deps,
					client: open,
				}),
			).resolves.toBe(started);
			expect(open).toHaveBeenCalledExactlyOnceWith("profile-1");
		});

		const refusal = (code: string) =>
			new DureBackendRequestError(code, "Refused", {
				kind: "operation",
				disposition: "terminal",
			} as never);
		const STALE = "agent_runtime_provider_conversation_stale";
		const recorded = { ...STABLE, providerConversationRef: "conversation-2" };
		const ordinary = {
			agentId: "agent-1",
			expectedSourceRevision: 3,
			routeAuthority,
		};

		it.each([
			["another conversation than this app", "conversation-1"],
			["one where this app knows none", null],
		])(
			"goes on with what its Host names: %s",
			async (_name, conversationId) => {
				const { deps, client } = dependencies({ snapshot });
				client.inspect
					.mockResolvedValueOnce(unrecorded)
					.mockResolvedValueOnce(recorded);
				client.hibernate.mockRejectedValueOnce(refusal(STALE));
				await wakeClosedManagedLineage("agent-1", conversationId, FAILED, deps);
				expect(client.hibernate).toHaveBeenCalledTimes(2);
				expect(client.hibernate).toHaveBeenLastCalledWith(ordinary);
				expect(client.wake).toHaveBeenCalledExactlyOnceWith(
					expect.objectContaining({ state: "dormant" }),
					"conversation-2",
				);
			},
		);

		it("goes on with the conversation the backend already recorded for it", async () => {
			const { deps, client } = dependencies({ inspect: recorded, snapshot });
			await wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps);
			expect(client.hibernate).toHaveBeenCalledExactlyOnceWith(ordinary);
			expect(client.wake).toHaveBeenCalledExactlyOnceWith(
				expect.objectContaining({ state: "dormant" }),
				"conversation-2",
			);
		});

		it.each([
			["another refusal", "agent_runtime_source_not_ended", recorded],
			["no conversation to go on with", STALE, unrecorded],
			[
				"a Session that isn't the ended one",
				STALE,
				{ ...recorded, sessionId: "session-2" },
			],
		])("starts nothing after %s", async (_name, code, then) => {
			const { deps, client } = dependencies({ snapshot });
			client.inspect
				.mockResolvedValueOnce(unrecorded)
				.mockResolvedValueOnce(then);
			const cause = refusal(code);
			client.hibernate.mockRejectedValueOnce(cause);
			await expect(
				wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
			).rejects.toBe(cause);
			expect(client.hibernate).toHaveBeenCalledOnce();
			expect(client.wake).not.toHaveBeenCalled();
		});

		it("says that an older backend needs an update, and asks it nothing else", async () => {
			const {
				deps,
				client,
				project: projectRuntime,
			} = dependencies({ inspect: unrecorded, snapshot });
			client.hibernate.mockRejectedValue(
				new DureBackendRequestError(
					"backend_transport_capability_missing",
					"Unsupported",
					{ kind: "transport" } as never,
					{
						capability:
							"agent_runtime.hibernate.wake_after_stop.ended_conversation.v1",
					},
				),
			);
			await expect(
				wakeClosedManagedLineage("agent-1", null, FAILED, deps),
			).rejects.toThrow(t("terminal.recovery.backendOlder"));
			expect(client.hibernate).toHaveBeenCalledOnce();
			expect(client.wake).not.toHaveBeenCalled();
			expect(projectRuntime).not.toHaveBeenCalled();
		});
	});

	it("starts the conversation the backend knows when this app knows none", async () => {
		const { deps, client } = dependencies();
		await wakeClosedManagedLineage("agent-1", null, FAILED, deps);
		expect(client.hibernate).toHaveBeenCalledExactlyOnceWith({
			agentId: "agent-1",
			expectedSourceRevision: 3,
			routeAuthority,
		});
		expect(client.wake).toHaveBeenCalledOnce();
	});

	it("uses the retained dormant operation without hibernating again", async () => {
		const dormant = {
			state: "dormant",
			stage: "source_stopped",
			agentId: "agent-1",
			operationId: "sleep-1",
			journalRevision: 4,
			routeAuthority,
		};
		const {
			deps,
			client,
			project: projectRuntime,
		} = dependencies({ inspect: dormant });
		const result = await wakeClosedManagedLineage(
			"agent-1",
			"conversation-1",
			FAILED,
			deps,
		);
		expect(client.hibernate).not.toHaveBeenCalled();
		expect(client.wake).toHaveBeenCalledExactlyOnceWith(
			dormant,
			"conversation-1",
		);
		expect(projectRuntime).toHaveBeenCalledExactlyOnceWith("agent-1", result);
	});

	it.each(["transitioning", "closed", "unmanaged"])(
		"does not publish incomplete wake state %s",
		async (state) => {
			const {
				deps,
				client,
				project: projectRuntime,
			} = dependencies({ wake: { state } });
			await expect(
				wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
			).rejects.toThrow(`managed_runtime_recovery_wake_${state}`);
			expect(client.wake).toHaveBeenCalledOnce();
			expect(projectRuntime).not.toHaveBeenCalled();
		},
	);

	it("keeps a lost wake response uncertain without another stop or launch", async () => {
		const { deps, client, project: projectRuntime } = dependencies();
		const lost = new Error("response lost");
		client.wake.mockRejectedValueOnce(lost);
		await expect(
			wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
		).rejects.toBe(lost);
		expect(client.hibernate).toHaveBeenCalledOnce();
		expect(client.wake).toHaveBeenCalledOnce();
		expect(projectRuntime).not.toHaveBeenCalled();
	});

	it("leaves an Agent without a backend runtime route to the original failure", async () => {
		const { deps, client } = dependencies();
		deps.snapshot = () => ({ agents: [], projects: [project] });

		await expect(
			wakeClosedManagedLineage("agent-1", "conversation-1", FAILED, deps),
		).resolves.toBeUndefined();
		expect(client.inspect).not.toHaveBeenCalled();
	});
});
