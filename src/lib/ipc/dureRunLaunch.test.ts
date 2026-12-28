import { beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { worktreeDirectoryName } from "@/lib/scm/worktrees/worktreePlan";
import { agentKey } from "@/lib/work/conversationList";
import { isFinishedWorkRow } from "@/lib/work/finishedAgents";
import { readWorkConversationList } from "@/lib/work/workRows";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Project } from "@/types";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "./dureAgentRuntime";
import { readAgentRun, readRunLaunch, readTeamAgentRun } from "./dureRunLaunch";

const answer = vi.hoisted(() => ({ receipt: undefined as unknown, runs: [] as unknown[] }));
const requests = vi.hoisted(() => [] as unknown[]);
vi.mock("./dureAgentRun", async (importOriginal) => ({
	...(await importOriginal<typeof import("./dureAgentRun")>()),
	createRunRequester: () => async (...request: unknown[]) => {
		requests.push(request);
		return { result: { schemaVersion: 1, receipt: answer.receipt, runs: answer.runs } };
	},
}));

const authority = testDureBackendRouteAuthority("dure-local", "generation-1");
const branch = "agent/area";
const session = {
	sessionId: "session-area",
	workspaceId: "workspace-area",
	providerId: "claude",
	runnerPrincipal: "runner-principal",
	runnerInstance: "runner-instance",
	channelEpoch: "1",
	hostInstanceId: "host-instance",
	terminalEpoch: "terminal-epoch",
};

function receipt(interactionProfile: "native_cli" | "structured_protocol") {
	const launchStage =
		interactionProfile === "native_cli"
			? { stage: "runtime_launch", attempt: 1, evidence: { stage: "runtime_launch", session } }
			: { stage: "structured_launch", attempt: 1, evidence: { stage: "structured_launch" } };
	return {
		schemaVersion: 1,
		operationId: "spawn-area",
		createdAtMs: 1_797_000_000_000,
		checkoutRegistration: {
			repositoryPath: "/repo",
			instance: {
				schemaVersion: 1,
				canonicalPath: "/repo/.worktrees/area",
				gitCommonDir: "/repo/.git",
				gitDir: "/repo/.git/worktrees/area",
				instanceToken: `dwt1_${"a".repeat(32)}`,
			},
		},
		plan: {
			operationId: "spawn-area",
			agentId: "agent-area",
			workspaceId: "workspace-area",
			authority: { backendId: "dure-local", projectId: "project-1" },
			request: {
				providerId: "claude",
				agentName: "lead-agents",
				worktree: { kind: "dedicated", base_commit_sha: "a".repeat(40), branch },
				parentAgent: { agentId: "agent-lead" },
			},
			launch:
				interactionProfile === "native_cli"
					? { interactionProfile, sessionId: "session-area" }
					: { interactionProfile },
		},
		completed: [
			{
				stage: "worktree",
				attempt: 1,
				evidence: {
					stage: "worktree",
					workspace_id: "workspace-area",
					disposition: "created_dure_owned",
					lease: {
						lease_id: "workspace-lease:workspace-area",
						directory_name: worktreeDirectoryName(branch),
						retirement_id: "workspace-retire:workspace-area",
					},
				},
			},
			launchStage,
		],
	};
}

/** The start of an agent in the provider's cloud: the backend adopts the
 * project's own folder and makes no worktree. */
function cloudReceipt(worktree: { kind: string; environmentId?: string }) {
	const { checkoutRegistration: _, ...value } = receipt("structured_protocol");
	const evidence = { stage: "worktree", workspace_id: "workspace-area", disposition: "adopted_existing" };
	return {
		...value,
		plan: { ...value.plan, request: { ...value.plan.request, worktree } },
		completed: [{ stage: "worktree", attempt: 1, evidence }, value.completed[1]],
	};
}

const common = {
	operationId: "spawn-area",
	workspaceId: "workspace-area",
	providerId: "claude",
	agentId: "agent-area",
	agentName: "lead-agents",
	projectId: "project-1",
	parent: { agentId: "agent-lead" },
	startedAtMs: 1_797_000_000_000,
	worktree: {
		kind: "dedicated",
		branch,
		directoryName: worktreeDirectoryName(branch),
		rootPath: "/repo/.worktrees/area",
	},
};

beforeEach(() => {
	requests.length = 0;
});

it("reads the agent's Run on the exact server generation that reported the runtime", async () => {
	const server = testDureBackendRouteAuthority("backend", "generation-1", "box-1");
	answer.runs = [
		{ agentId: "agent-other", operationId: "other" },
		{ agentId: "agent-area", operationId: "spawn-area" },
	];
	await expect(readAgentRun("agent-area", server)).resolves.toEqual({ operationId: "spawn-area" });
	expect(requests).toEqual([
		["agent_spawn.list", { schemaVersion: 1, selector: "agent-area" }, { kind: "exact", authority: server }],
	]);
});

it("takes failed checks only from this agent's open pull requests with a recorded result", async () => {
	const url = "https://github.com/orbit/atlas/pull/12";
	const checks = { state: "failed", headCommit: "a".repeat(40), atMs: 100 };
	const pr = { state: "opened", number: 12, url, checks };
	answer.runs = [
		{ agentId: "other", operationId: "run-other", pullRequests: [pr] },
		{ agentId: "orbit", operationId: "run-orbit", pullRequests: [
			null, { ...pr, state: "merged" }, { ...pr, state: "unknown" },
			{ ...pr, checks: { state: "failed" } }, { ...pr, number: 13 },
			{ ...pr, checks: { ...checks, state: "passed" } }, pr,
		] },
	];
	await expect(readTeamAgentRun("orbit", "server", "/repo/.git")).resolves.toEqual({
		operationId: "run-orbit", failedChecks: [url],
	});
});

it("accepts only complete reviews of an open PR and never drops its checks for a bad review", async () => {
	const url = "https://github.com/orbit/atlas/pull/12";
	const head = "a".repeat(40);
	const review = { state: "yes", reader: "Finch", head, current: false, reason: "" };
	const pr = { state: "reopened", number: 12, url, review };
	const read = (entry: unknown) => {
		answer.runs = [{ agentId: "orbit", operationId: "run", pullRequests: [entry] }];
		return readTeamAgentRun("orbit", "local", "/repo");
	};
	expect((await read(pr))?.reviews?.get(url)).toEqual(review);
	for (const state of ["merged", "closed"]) {
		expect((await read({ ...pr, state }))?.reviews).toBeUndefined();
	}
	for (const invalid of [
		...Object.keys(review).map((key) => ({ [key]: undefined })),
		{ state: "maybe" }, { state: "not-yet" }, { head: "a123456" },
		{ current: 1 }, { reader: " " }, { reason: null },
	]) {
		const checks = { state: "failed", headCommit: head, atMs: 100 };
		await expect(read({ ...pr, checks, review: { ...review, ...invalid } }))
			.resolves.toEqual({ operationId: "run", failedChecks: [url] });
	}
});

describe("readRunLaunch", () => {
	it("identifies a remote parent without offering launch permissions as current settings", async () => {
		const value = receipt("native_cli");
		Reflect.deleteProperty(value.plan.request, "parentAgent");
		Object.assign(value.plan.request, {
			permissionMode: "auto_edit",
			parentClient: { clientId: "another-computer", agentId: "agent-lead" },
		});
		answer.receipt = value;
		const launch = await readRunLaunch(authority, "agent-area", "spawn-area");
		expect(launch).toMatchObject({ parent: undefined, hasClientParent: true });
		expect(launch).not.toHaveProperty("permissionMode");
	});

	it("reads a terminal Run's launch, with the Session it launched, on the generation that answered", async () => {
		answer.receipt = receipt("native_cli");
		await expect(readRunLaunch(authority, "agent-area", "spawn-area")).resolves.toEqual({
			interactionProfile: "native_cli",
			...common,
			preparedSessionId: "session-area",
			sessionId: "session-area",
			launchIdempotencyKey: "spawn-runtime:spawn-area",
			generation: {
				runnerPrincipal: "runner-principal",
				runnerInstance: "runner-instance",
				channelEpoch: "1",
				hostInstanceId: "host-instance",
				terminalEpoch: "terminal-epoch",
			},
		});
		expect(requests).toEqual([
			["agent_spawn.status", { schemaVersion: 1, operationId: "spawn-area" }, { kind: "exact", authority }],
		]);
	});

	it("reads a Chat Run's launch: its name, workspace with branch, parent and start", async () => {
		answer.receipt = receipt("structured_protocol");
		await expect(readRunLaunch(authority, "agent-area", "spawn-area")).resolves.toEqual({
			interactionProfile: "structured_protocol",
			...common,
		});
	});

	it("lets Work show a stopped cloud agent with its provider, in its project, under Finished", async () => {
		const executionProfile = {
			kind: "credential_reference" as const,
			reference_id: "account-work",
			credential_generation: "generation-1",
		};
		const value = cloudReceipt({ kind: "cloud" });
		(value.plan.request as Record<string, unknown>).executionProfile = executionProfile;
		(value.completed[1] as { evidence: Record<string, unknown> }).evidence.binding = {
			schemaVersion: 1,
			agentId: "agent-area",
			providerId: "claude",
			executionProfile,
			interactionSessionId: "interaction-area",
			providerConversationRef: null,
			runtime: { runtimeGeneration: "runtime-gen-1", providerEpoch: "provider-epoch-1" },
			timelineEpoch: "timeline-epoch-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1_797_000_000_000,
			updatedAtMs: 1_797_000_000_000,
		};
		answer.receipt = value;
		answer.runs = [{ agentId: "agent-area", operationId: "spawn-area" }];
		const stopped = {
			state: "closed",
			agentId: "agent-area",
			operationId: "runtime-close-1",
			stage: "stopped",
			closedBy: "runtime_stop",
			providerConversationRef: "conversation-1",
			source: {
				selectionRevision: 1,
				interactionProfile: "structured_protocol",
				launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
				executionProfile,
			},
			backend: authority.backend,
			backendProfileId: "local",
			routeAuthority: authority,
			projectionContext: {
				schemaVersion: 1,
				agent: { agentId: "agent-area", providerId: "claude", workspaceId: "workspace-area" },
				project: { projectId: "project-1", rootPath: "/repo" },
				workspace: { workspaceId: "workspace-area", projectId: "project-1", rootPath: "/repo" },
			},
		} as unknown as DureAgentRuntimeProjectionInspectResultV1;
		const project = { id: "app-project", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;
		const before = useStore.getState();
		const attention = useAgentAttention.getState();
		try {
			useStore.setState({ agents: [], projects: [project] });
			const work = { profile: "local", current: () => true };
			expect(await listUnlistedAgent("agent-area", { work }, { inspect: async () => stopped })).toBe(true);
			expect(useStore.getState().agentActivity["agent-area"]).toBe("exited");
			useAgentAttention.setState({ displayStates: { "agent-area": "exited" } });
			const row = readWorkConversationList([]).every.find(({ key }) => key === agentKey("local", "agent-area"));
			expect(row?.agent?.app).toMatchObject({ provider: "claude", projectId: "app-project", worktreePath: "/repo" });
			expect(isFinishedWorkRow(row!, { sections: {}, folded: {}, hidden: {}, unread: {} }, {}, new Set())).toBe(true);
		} finally {
			useStore.setState(before, true);
			useAgentAttention.setState(attention, true);
		}
	});

	it.each([
		["the account's own environment", { kind: "cloud" }, {}],
		["a chosen environment", { kind: "cloud", environmentId: "environment-1" }, { cloudEnvironmentId: "environment-1" }],
	])("reads the launch of an agent that runs in the provider's cloud, in %s", async (_label, worktree, chosen) => {
		answer.receipt = cloudReceipt(worktree);
		await expect(readRunLaunch(authority, "agent-area", "spawn-area")).resolves.toEqual({
			interactionProfile: "structured_protocol",
			...common,
			...chosen,
			worktree: { kind: "project_root" },
		});
	});

	it("preserves optional executionProfile and structured interactionSessionId when the receipt carries them", async () => {
		const value = receipt("structured_protocol");
		const executionProfile = {
			kind: "credential_reference" as const,
			reference_id: "account-work",
			credential_generation: "generation-1",
		};
		(value.plan.request as Record<string, unknown>).executionProfile = executionProfile;
		(value.completed[1] as { evidence: Record<string, unknown> }).evidence.binding = {
			schemaVersion: 1,
			agentId: "agent-area",
			providerId: "claude",
			executionProfile,
			interactionSessionId: "interaction-area",
			providerConversationRef: "conversation-1",
			runtime: {
				runtimeGeneration: "runtime-gen-1",
				providerEpoch: "provider-epoch-1",
			},
			timelineEpoch: "timeline-epoch-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1_797_000_000_000,
			updatedAtMs: 1_797_000_000_000,
		};
		answer.receipt = value;
		await expect(readRunLaunch(authority, "agent-area", "spawn-area")).resolves.toEqual({
			interactionProfile: "structured_protocol",
			...common,
			executionProfile,
			interactionSessionId: "interaction-area",
		});
	});

	it.each<[string, (value: ReturnType<typeof receipt>) => void]>([
		[
			"another Agent's",
			(value) => {
				value.plan.agentId = "agent-other";
			},
		],
		[
			"another backend's",
			(value) => {
				value.plan.authority.backendId = "dure-other";
			},
		],
		[
			"without a name",
			(value) => {
				Reflect.deleteProperty(value.plan.request, "agentName");
			},
		],
		[
			"with an invalid executionProfile",
			(value) => {
				(value.plan.request as Record<string, unknown>).executionProfile = { kind: "unknown" };
			},
		],
		[
			"with a structured launch binding for another Agent",
			(value) => {
				(value.completed[1] as { evidence: Record<string, unknown> }).evidence.binding = {
					schemaVersion: 1,
					agentId: "agent-other",
					providerId: "claude",
					executionProfile: { kind: "provider_default" },
					interactionSessionId: "interaction-area",
					providerConversationRef: null,
					runtime: {
						runtimeGeneration: "runtime-gen-1",
						providerEpoch: "provider-epoch-1",
					},
					timelineEpoch: "timeline-epoch-1",
					bindingRevision: 1,
					historyComplete: true,
					createdAtMs: 1_797_000_000_000,
					updatedAtMs: 1_797_000_000_000,
				};
			},
		],
		[
			"of a runtime it doesn't know",
			(value) => {
				value.plan.launch = { interactionProfile: "web" } as never;
			},
		],
	])("refuses a receipt %s", async (_why, change) => {
		const value = receipt("structured_protocol");
		change(value);
		answer.receipt = value;
		await expect(readRunLaunch(authority, "agent-area", "spawn-area")).rejects.toThrow();
	});
});
