// The case #2905 reports, through the real store, forest, lister and Chat
// presentation; only the backend's answers are stand-ins. A Chat lead that
// no pane showed started terminal workers, which the app lists: they stood
// at the top of Work, as if nobody managed them.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { presentStructuredRunInBackground } from "@/lib/agents/structuredRunPresentation";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { installUnlistedManagerListing } from "@/lib/agents/unlistedManagerListing";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

const project = { id: "app-project", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;
const worker = (id: string) =>
	managedAgentFixture({ id, name: id, projectId: project.id, runParent: { agentId: "agent-area" } });
const lead = {
	state: "stable",
	routeAuthority: { profileId: "local", target: { source: "local", hostId: "local" } },
	agentId: "agent-area",
	providerId: "claude",
	interactionProfile: "structured_protocol",
	interactionSessionId: "interaction-area",
	executionProfile: { kind: "credential_reference", reference_id: "account-b", credential_generation: "1" },
	providerConversationRef: "conversation-area",
	launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
	backend: { id: "dure-local", generation: "local-v1" },
	backendProfileId: "local",
	projectionContext: {
		schemaVersion: 1,
		identity: { kind: "registered" },
		agent: { agentId: "agent-area", workspaceId: "workspace-area", providerId: "claude" },
		workspace: { workspaceId: "workspace-area", projectId: "project-1", rootPath: "/repo/.worktrees/area" },
		project: { projectId: "project-1", rootPath: "/repo" },
	},
} as unknown as DureAgentRuntimeProjectionInspectResultV1;

const initial = useStore.getState();
let stop: () => void = () => {};
beforeEach(() => {
	useStore.setState({ agents: [worker("w1"), worker("w2")], projects: [project] });
});
afterEach(() => {
	stop();
	useStore.setState(initial, true);
});

it("lists a Chat lead its workers name, and they stand under it", async () => {
	const before = agentRelationsOfState(useStore.getState());
	expect(before.roots).toEqual(["w1", "w2"]);
	expect(before.unlistedManagers).toEqual(["agent-area"]);

	// This backend runs the Chat lead; the lead that started it is elsewhere.
	const inspect = vi.fn(async ({ agentId }: { agentId: string }) =>
		agentId === "agent-area" ? lead : { state: "unmanaged", agentId },
	);
	const readAgentRun = vi.fn().mockResolvedValue({ operationId: "spawn-area" });
	const readRunLaunch = vi.fn().mockResolvedValue({
		interactionProfile: "structured_protocol",
		operationId: "spawn-area",
		workspaceId: "workspace-area",
		providerId: "claude",
		agentId: "agent-area",
		agentName: "lead-agents",
		projectId: "project-1",
		parent: { agentId: "agent-lead" },
		startedAtMs: 1_797_000_000_000,
		worktree: { kind: "dedicated", branch: "agent/area", directoryName: "area", rootPath: "/repo/.worktrees/area" },
	});
	const listed = new Promise<boolean>((resolve) => {
		stop = installUnlistedManagerListing({
			readManagers: () => agentRelationsOfState(useStore.getState()).unlistedManagers,
			subscribe: (listener) => useStore.subscribe(listener),
			list: async (agentId) => {
				const done = await listUnlistedAgent(agentId, {}, {
					inspect: inspect as never,
					readAgentRun,
					readRunLaunch,
				});
				if (agentId === "agent-area") resolve(done);
				return done;
			},
			now: () => 0,
			setTimeout: (listener, delayMs) => setTimeout(listener, delayMs),
			clearTimeout: (timer) => clearTimeout(timer),
		});
	});
	expect(await listed).toBe(true);

	const state = useStore.getState();
	const area = state.agents.find(({ id }) => id === "agent-area");
	expect(area).toMatchObject({
		name: "lead-agents",
		provider: "claude",
		projectId: project.id,
		worktreePath: "/repo/.worktrees/area",
		branch: "agent/area",
		runParent: { agentId: "agent-lead" },
		interactionProfile: { kind: "structured_protocol", interactionSessionId: "interaction-area" },
		credentialId: "account-b",
		skipPermissions: true,
	});
	const after = agentRelationsOfState(state);
	expect(after.roots).toEqual(["agent-area"]);
	expect(after.managedBy("agent-area")).toEqual(["w1", "w2"]);
	expect(area?.conversationId).toBeUndefined();
	// Its own lead is asked for next; this backend doesn't run it.
	expect(after.unlistedManagers).toEqual(["agent-lead"]);
	await vi.waitFor(() =>
		expect(inspect).toHaveBeenCalledWith({ agentId: "agent-lead", backendProfileId: "local" }),
	);

	// The same Run presented as the CLI sends it (dure run's own background
	// registration, or dure runs open) finds this Agent, not a conflict.
	const again = await presentStructuredRunInBackground(
		{
			schemaVersion: 1,
			backend: { id: "dure-local", generation: "local-v1" },
			operationId: "spawn-area",
			agentId: "agent-area",
			agentName: "lead-agents",
			projectId: "project-1",
			providerId: "claude",
			executionProfile: { kind: "credential_reference", reference_id: "account-b", credential_generation: "1" },
			workspaceId: "workspace-area",
			providerConversationRef: null,
			worktree: { kind: "dedicated", branch: "agent/area", directoryName: "area", rootPath: "/repo/.worktrees/area" },
			permissionMode: "skip_permissions",
			interactionProfile: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-area",
		},
		{ projectPath: "/repo", parent: { agentId: "agent-lead" } },
	);
	expect(again.id).toBe("agent-area");
	expect(useStore.getState().agents.map(({ id }) => id)).toEqual(["w1", "w2", "agent-area"]);
});
