import { beforeEach, describe, expect, it, vi } from "vitest";
import { worktreeDirectoryName } from "@/lib/scm/worktrees/worktreePlan";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { readAgentRun, readRunLaunch } from "./dureRunLaunch";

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

describe("readRunLaunch", () => {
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
