// The case #2905 reports, through the real store, forest, lister and Chat
// presentation; only the backend's answers are stand-ins. A Chat lead that
// no pane showed started terminal workers, which the app lists: they stood
// at the top of Work, as if nobody managed them.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import { installAgentManagerLinkSync, type NamedChildren } from "@/lib/agents/agentManagerLinkSync";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { withReportedAgentManagerLinks } from "@/lib/agents/relations/agentManagerLink";
import { presentStructuredRunInBackground } from "@/lib/agents/structuredRunPresentation";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { installUnlistedManagerListing } from "@/lib/agents/unlistedManagerListing";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import { readWorkConversationList } from "@/lib/work/workRows";
import { useWorkNewStore } from "@/lib/work/workNewStore";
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

it.each([
	["from the agent's own folder or home", "local", "agent-area"],
	["on SSH", "server", "project-1"],
	["while the app was closed", "local", "project-1"],
])("lists a child started %s under its lead without a conversation", async (_, profile, projectId) => {
	const target = { source: "ssh", hostId: profile, remote: { host: "example.test", port: 22, user: "dev" } };
	const sshHosts = [{ id: "machine", ...target.remote }] as typeof initial.sshHosts;
	useStore.setState({ agents: [managedAgentFixture({ id: "lead", projectId: project.id })], sshHosts });
	const inspect = vi.fn().mockResolvedValue({
		...lead, backendProfileId: profile,
		...(profile === "local" ? {} : { routeAuthority: { profileId: profile, target } }),
		projectionContext: {
			agent: { agentId: "agent-area" },
			workspace: { workspaceId: "workspace-area", rootPath: "/repo" },
			project: { projectId, rootPath: "/repo" },
		},
	});
	let children: NamedChildren = () => {};
	const stopListing = installUnlistedManagerListing({
		readManagers: () => [],
		subscribe: (listener) => useStore.subscribe(listener),
		list: (agentId, scope) => listUnlistedAgent(agentId, scope, {
			inspect,
			readAgentRun: vi.fn().mockResolvedValue({ operationId: "spawn-area" }),
			readRunLaunch: vi.fn().mockResolvedValue({
				interactionProfile: "structured_protocol", agentName: "review",
				// Only this computer knows the lead of a Run on a server.
				...(profile === "local" ? { parent: { agentId: "lead" } } : {}), worktree: { kind: "project_root" },
			}),
		}),
		now: Date.now, setTimeout, clearTimeout,
	}, (tell) => { children = tell; });
	let announce: AgentChangeListener = () => {};
	const stopSync = installAgentManagerLinkSync({
		children,
		readAgents: () => useStore.getState().agents,
		subscribe: (listener) => useStore.subscribe(listener),
		watch: (listener) => { announce = listener; return () => {}; },
		read: async (source, ids) => ({
			links: new Map(ids.map((id) => [id, source.profileId === "local" && id === "agent-area"
				? { runParent: { agentId: "lead" } } : {}])),
			unread: new Set(),
		}),
		record: (reported) => useStore.setState(({ agents }) => ({ agents: [...withReportedAgentManagerLinks(agents, reported)] })),
		names: { ask: () => () => undefined },
		now: Date.now, setInterval, clearInterval,
	});
	stop = () => { stopSync(); stopListing(); };
	announce(profile);
	announce(profile, ["agent-area"]);
	await vi.waitFor(() => expect(agentRelationsOfState(useStore.getState()).managerOf("agent-area")).toBe("lead"));
	expect(inspect).toHaveBeenCalledWith({ agentId: "agent-area", backendProfileId: profile });
	expect(readWorkConversationList([]).rows.find(({ agent }) => agent?.id === "agent-area")).toMatchObject({
		agent: { lead: "local\nlead", profile }, waits: false,
	});
	expect(useStore.getState().projects).toEqual([project]);
});

it("leaves a person's Reports to start to the Work listing that knows their chosen folder", async () => {
	const list = vi.fn().mockResolvedValue(true);
	const previous = useWorkNewStore.getState();
	useWorkNewStore.getState().setStarted({
		requestId: "mine", agentId: "mine", name: "Review", profile: "local",
		conversation: "mine-dm", seq: 1, place: "/chosen",
	});
	try {
		stop = installUnlistedManagerListing({
			readManagers: () => [], subscribe: () => () => {}, list, now: Date.now, setTimeout, clearTimeout,
		}, (tell) => tell(new Map([["mine", { profile: "local", lead: "local\nlead" }]])));
		await Promise.resolve();
		expect(list).not.toHaveBeenCalled();
	} finally {
		useWorkNewStore.setState(previous, true);
	}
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
