// Lists an Agent that this computer's backend runs and the app does not
// list: in the background, with no pane, no Space and no new project. What
// it lists is the backend's record of the Agent's runtime now and of the
// Run that started it, which names it. Nothing starts: a terminal Agent is
// listed only while its Hmux session lives (presentation inspects it), a
// Chat Agent only by its Run, and either only in a project the app has.
// Callers decide which Agent to list: the holder of an ended Agent's
// conversation (unlistedContinuation.ts, #2385), or a manager of a listed
// Agent (unlistedManagerListing.ts, #2905).
import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import type { AgentRunPresentationWorktree } from "@/lib/agents/agentRunWorkspacePresentation";
import {
	presentStructuredRunInBackground,
	structuredRunPresentationDependencies,
} from "@/lib/agents/structuredRunPresentation";
import {
	backgroundManagedRunPresentationDependencies,
	presentManagedRunProjectionInBackground,
} from "@/lib/cli/managedRunBackgroundPresentation";
import {
	type ManagedRunProjectionInput,
	parseAgentRuntimeProjectionInput,
	parseManagedRunProjectionInput,
} from "@/lib/cli/managedRunPresentationModel";
import type { DureStructuredAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { readAgentRun } from "@/lib/ipc/dureSessionAgents";
import { projectAtPath } from "@/lib/spaces/projectAdd";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

/** The runtime an Agent is listed by. */
type ListedAgentRuntime = Extract<
	DureAgentRuntimeProjectionInspectResultV1,
	{ state: "stable" }
>;

export interface UnlistedAgentScope {
	/** Whether this is the runtime the caller is after. */
	readonly accepts?: (runtime: ListedAgentRuntime) => boolean;
	/** An Agent that worked in the same folder before. The folder is in its
	 * project, and has its branch, which the backend does not record. */
	readonly before?: Pick<Agent, "projectId" | "worktreePath" | "branch">;
}

const unlistedAgentListingDependencies = {
	inspect: inspectAgentRuntimeProjection,
	readAgentRun,
	readProjects: (): readonly Project[] => useStore.getState().projects,
	presentTerminal: (request: ManagedRunProjectionInput, project: Project) =>
		presentManagedRunProjectionInBackground(request, {
			...backgroundManagedRunPresentationDependencies,
			// Listing an Agent never adds a project.
			ensureProject: async () => project,
		}),
	presentChat: (
		run: DureStructuredAgentRunResultV1,
		project: Project,
		presentationWorktree: AgentRunPresentationWorktree,
	) =>
		presentStructuredRunInBackground(
			run,
			{ projectPath: project.path, presentationWorktree },
			{
				...structuredRunPresentationDependencies,
				ensureProject: async () => project,
			},
		),
};

/** What a Chat Agent's presentation accepts. */
const CHAT_PERMISSION_MODES = new Set(["default", "auto_edit", "skip_permissions"]);

const normalizedPath = (path: string) => path.replace(/\/+$/u, "") || path;

/** Lists `agentId` from this computer's backend when its runtime is steady
 * and `scope` accepts it. Returns whether it was listed. */
export async function listUnlistedAgent(
	agentId: string,
	scope: UnlistedAgentScope = {},
	dependencies: Partial<typeof unlistedAgentListingDependencies> = {},
): Promise<boolean> {
	const { inspect, readAgentRun, readProjects, presentTerminal, presentChat } = {
		...unlistedAgentListingDependencies,
		...dependencies,
	};
	const runtime = await inspect({ agentId, backendProfileId: "local" });
	if (runtime.state !== "stable" || scope.accepts?.(runtime) === false) {
		return false;
	}
	const { projectionContext: context } = runtime;
	const rootPath = normalizedPath(context.workspace.rootPath);
	const before = scope.before;
	const sameFolder =
		before !== undefined && rootPath === normalizedPath(before.worktreePath);
	const projects = readProjects();
	const project =
		projectAtPath(projects, context.project.rootPath) ??
		(sameFolder ? projects.find(({ id }) => id === before.projectId) : undefined);
	if (!project) return false;
	const worktree: AgentRunPresentationWorktree =
		rootPath === normalizedPath(project.path)
			? { kind: "project_root" }
			: {
					kind: "existing_checkout",
					branch: sameFolder ? before.branch : "",
					rootPath,
				};
	const run = await readAgentRun(agentId);
	if (runtime.interactionProfile === "structured_protocol") {
		const permissionMode = runtime.launchSelection.permissionMode;
		// A Chat Agent's presentation is its Run's.
		if (!run || !CHAT_PERMISSION_MODES.has(permissionMode)) return false;
		await presentChat(
			{
				schemaVersion: 1,
				backend: runtime.backend,
				operationId: run.operationId,
				agentId,
				agentName: run.name,
				projectId: context.project.projectId,
				providerId: runtime.providerId,
				executionProfile: runtime.executionProfile,
				workspaceId: context.workspace.workspaceId,
				providerConversationRef: runtime.providerConversationRef,
				worktree,
				permissionMode: permissionMode as DureStructuredAgentRunResultV1["permissionMode"],
				interactionProfile: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: runtime.interactionSessionId,
			},
			project,
			worktree,
		);
		return true;
	}
	const common = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		agentId,
		// The backend keeps no display name of an Agent without a Run.
		agentName: run?.name ?? agentId,
		projectId: context.project.projectId,
		projectPath: project.path,
		providerId: runtime.providerId,
		executionProfile: runtime.executionProfile,
		providerConversationRef: runtime.providerConversationRef,
		sessionId: runtime.sessionId,
		workspaceId: runtime.workspaceId,
		generation: runtime.stopFence,
		permissionMode: runtime.launchSelection.permissionMode,
		...(runtime.launchIdempotencyKey
			? { launchIdempotencyKey: runtime.launchIdempotencyKey }
			: {}),
	};
	const request = run
		? parseManagedRunProjectionInput({
				...common,
				operationId: run.operationId,
				...(run.sessionId ? { preparedSessionId: run.sessionId } : {}),
				worktree: { kind: "project_root" },
			})
		: parseAgentRuntimeProjectionInput({
				...common,
				identity: "agent_runtime",
				workspaceRootPath: rootPath,
			});
	await presentTerminal({ ...request, worktree }, project);
	return true;
}
