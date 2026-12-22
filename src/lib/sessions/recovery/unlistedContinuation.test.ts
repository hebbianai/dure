import { describe, expect, it, vi } from "vitest";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { listContinuingAgent } from "./unlistedContinuation";

const ended = managedAgentFixture({
	id: "agent-lead",
	provider: "claude",
	conversationId: "conversation-1",
	worktreePath: "/repo/.worktrees/lead",
	branch: "agent/lead",
});
const writer = { sessionId: "session-moved", workspaceId: "workspace-1" };
const generation = {
	runnerPrincipal: "runner",
	runnerInstance: "instance",
	channelEpoch: "1",
	hostInstanceId: "host",
	terminalEpoch: "terminal",
};
const runtime = {
	state: "stable",
	routeAuthority: { profileId: "local", target: { source: "local", hostId: "local" } },
	agentId: "agent-moved",
	providerId: "claude",
	interactionProfile: "native_cli",
	executionProfile: {
		kind: "credential_reference",
		reference_id: "account-b",
		credential_generation: "1",
	},
	providerConversationRef: "conversation-1",
	launchSelection: { model: null, effort: null, permissionMode: "default" },
	sessionId: "session-moved",
	workspaceId: "workspace-1",
	launchIdempotencyKey: null,
	stopFence: generation,
	projectionContext: {
		schemaVersion: 1,
		identity: { kind: "registered" },
		agent: { agentId: "agent-moved", workspaceId: "workspace-1", providerId: "claude" },
		workspace: { workspaceId: "workspace-1", projectId: "project-1", rootPath: "/repo/.worktrees/lead" },
		project: { projectId: "project-1", rootPath: "/repo" },
	},
} as unknown as DureAgentRuntimeProjectionInspectResultV1;
const run = { operationId: "spawn-moved" };
/** The Run's receipt: it started the Agent in the ended one's folder. */
const launch = {
	interactionProfile: "native_cli",
	operationId: "spawn-moved",
	workspaceId: "workspace-1",
	providerId: "claude",
	agentId: "agent-moved",
	agentName: "claude-1",
	projectId: "project-1",
	preparedSessionId: "session-moved",
	sessionId: "session-moved",
	launchIdempotencyKey: "spawn-runtime:spawn-moved",
	generation,
	worktree: { kind: "existing_checkout", branch: "agent/lead", rootPath: "/repo/.worktrees/lead" },
};

const project = { id: "app-project", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;
type ListerDependencies = NonNullable<Parameters<typeof listUnlistedAgent>[2]>;
interface Fixture {
	readSessionAgentId: (sessionId: string, workspaceId: string) => Promise<string | undefined>;
	readAgentRun: ListerDependencies["readAgentRun"];
	readRunLaunch: (...args: unknown[]) => Promise<unknown>;
	inspect: (...args: unknown[]) => Promise<unknown>;
	readProjects: () => readonly Project[];
	present: ReturnType<typeof vi.fn>;
}
/** The continuation's own lookups and the shared lister's backend reads,
 * with the lister itself real. */
const deps = (patch: Partial<Fixture> = {}) => {
	const using = {
		readSessionAgentId: vi.fn().mockResolvedValue("agent-moved"),
		readAgentRun: vi.fn().mockResolvedValue(run),
		readRunLaunch: vi.fn().mockResolvedValue(launch),
		inspect: vi.fn().mockResolvedValue(runtime),
		readProjects: () => [project],
		present: vi.fn().mockResolvedValue(undefined),
		...patch,
	};
	return {
		...using,
		list: (agentId: string, scope: Parameters<typeof listUnlistedAgent>[1]) =>
			listUnlistedAgent(agentId, scope, {
				inspect: using.inspect,
				readAgentRun: using.readAgentRun,
				readRunLaunch: using.readRunLaunch,
				readProjects: using.readProjects,
				presentTerminal: using.present,
				presentChat: vi.fn(),
			} as Partial<ListerDependencies>),
	};
};

describe("listContinuingAgent", () => {
	it("registers a Run an older CLI started, in the ended Agent's folder and on its conversation", async () => {
		const using = deps();
		expect(
			await listContinuingAgent(ended, "conversation-1", writer, using as never),
		).toBe(true);
		expect(using.readSessionAgentId).toHaveBeenCalledWith("session-moved", "workspace-1");
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: "agent-moved",
				agentName: "claude-1",
				operationId: "spawn-moved",
				launchIdempotencyKey: "spawn-runtime:spawn-moved",
				backendProfileId: "local",
				projectPath: "/repo",
				providerConversationRef: "conversation-1",
				sessionId: "session-moved",
				generation,
				worktree: {
					kind: "existing_checkout",
					branch: "agent/lead",
					rootPath: "/repo/.worktrees/lead",
				},
			}),
			project,
		);
	});

	it("lists it in the ended Agent's project when the same folder belongs to that one", async () => {
		const own = { ...project, id: "own", path: "/repo/.worktrees/lead" };
		const using = deps({ readProjects: () => [own] });
		expect(
			await listContinuingAgent(
				{ ...ended, projectId: "own" },
				"conversation-1",
				writer,
				using as never,
			),
		).toBe(true);
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({ worktree: { kind: "project_root" } }),
			own,
		);
	});

	it("gives an Agent in another folder no branch of the ended one's", async () => {
		// Without a Run, nothing else records a branch for its folder.
		const using = deps({ readAgentRun: vi.fn().mockResolvedValue(undefined) });
		await listContinuingAgent(
			{ ...ended, worktreePath: "/repo/.worktrees/other" },
			"conversation-1",
			writer,
			using as never,
		);
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({
				worktree: expect.objectContaining({ branch: "" }),
			}),
			project,
		);
	});

	it("gives an Agent its Run started the branch of the Run's receipt", async () => {
		const using = deps({
			readRunLaunch: vi.fn().mockResolvedValue({
				...launch,
				worktree: { ...launch.worktree, branch: "agent/moved" },
			}),
		});
		await listContinuingAgent(
			{ ...ended, worktreePath: "/repo/.worktrees/other" },
			"conversation-1",
			writer,
			using as never,
		);
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({
				worktree: expect.objectContaining({ branch: "agent/moved" }),
			}),
			project,
		);
	});

	it("takes the ended Agent's own new session for its own", async () => {
		const using = deps({ readSessionAgentId: vi.fn().mockResolvedValue("agent-lead") });
		expect(
			await listContinuingAgent(ended, "conversation-1", writer, using as never),
		).toBe(true);
		expect(using.present).not.toHaveBeenCalled();
	});

	it("registers an Agent without a Run by its runtime", async () => {
		const using = deps({ readAgentRun: vi.fn().mockResolvedValue(undefined) });
		await listContinuingAgent(ended, "conversation-1", writer, using as never);
		expect(using.present).toHaveBeenCalledWith(
			expect.objectContaining({ identity: "agent_runtime", agentId: "agent-moved" }),
			project,
		);
	});

	it.each<[string, Partial<Fixture>]>([
		["nobody knows whose session it is", { readSessionAgentId: vi.fn().mockResolvedValue(undefined) }],
		["the app has no project for it, which only a person adds", { readProjects: () => [{ ...project, path: "/elsewhere" }] }],
		["the backend records another conversation", { inspect: vi.fn().mockResolvedValue({ ...runtime, providerConversationRef: "conversation-9" }) }],
		["the backend records another session", { inspect: vi.fn().mockResolvedValue({ ...runtime, sessionId: "session-9" }) }],
		["its runtime is changing", { inspect: vi.fn().mockResolvedValue({ ...runtime, state: "transitioning" }) }],
		["the backend runs it as a Chat", { inspect: vi.fn().mockResolvedValue({ ...runtime, interactionProfile: "structured_protocol" }) }],
	])("lists nothing when %s", async (_why, patch) => {
		const using = deps(patch);
		expect(
			await listContinuingAgent(ended, "conversation-1", writer, using as never),
		).toBe(false);
		expect(using.present).not.toHaveBeenCalled();
	});
});
