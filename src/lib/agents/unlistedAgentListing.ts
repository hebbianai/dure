// Lists an Agent that this computer's backend runs and the app does not
// list: in the background, with no pane, no Space and no new project. An
// Agent a Run started is listed as `dure run` presents it, from the Run's
// receipt (its name, workspace, branch and parent), with the runtime it has
// now, so a later `dure runs open` finds the same Agent. Nothing starts: a
// terminal Agent is listed only while its Hmux session lives (presentation
// inspects it), a Chat Agent only by its Run, and either only in a project
// the app has. Callers decide which Agent to list: the holder of an ended
// Agent's conversation (unlistedContinuation.ts, #2385), or a manager of a
// listed Agent (unlistedManagerListing.ts, #2905).
import {
	type AgentRunParentRefV1,
	parseAgentRunParentAgentV1,
	parseAgentRunParentSessionV1,
} from "@/lib/agents/agentRunParent";
import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import {
	type AgentRunPresentationWorktree,
	type AgentRunReceiptWorktree,
	projectAgentRunWorkspace,
} from "@/lib/agents/agentRunWorkspacePresentation";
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
import { readRunLaunch } from "@/lib/ipc/dureRunLaunch";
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
	 * project, and an Agent without a Run has its branch there. */
	readonly before?: Pick<Agent, "projectId" | "worktreePath" | "branch">;
}

const unlistedAgentListingDependencies = {
	inspect: inspectAgentRuntimeProjection,
	readAgentRun,
	readRunLaunch,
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
		parent: AgentRunParentRefV1 | undefined,
	) =>
		presentStructuredRunInBackground(
			run,
			{ projectPath: project.path, ...(parent ? { parent } : {}) },
			{
				...structuredRunPresentationDependencies,
				ensureProject: async () => project,
			},
		),
};

/** What a Chat Agent's presentation accepts. */
const CHAT_PERMISSION_MODES = new Set(["default", "auto_edit", "skip_permissions"]);

const normalizedPath = (path: string) => path.replace(/\/+$/u, "") || path;

/** The folder a Run's receipt says its Agent works in. */
function receiptFolder(worktree: AgentRunReceiptWorktree, projectPath: string) {
	return normalizedPath(
		worktree.kind === "existing_workspace"
			? worktree.rootPath
			: projectAgentRunWorkspace(worktree, projectPath).path,
	);
}

/** Lists `agentId` from this computer's backend when its runtime is steady
 * and `scope` accepts it. Returns whether it was listed. */
export async function listUnlistedAgent(
	agentId: string,
	scope: UnlistedAgentScope = {},
	dependencies: Partial<typeof unlistedAgentListingDependencies> = {},
): Promise<boolean> {
	const deps = { ...unlistedAgentListingDependencies, ...dependencies };
	const runtime = await deps.inspect({ agentId, backendProfileId: "local" });
	if (runtime.state !== "stable" || scope.accepts?.(runtime) === false) {
		return false;
	}
	const { projectionContext: context } = runtime;
	const rootPath = normalizedPath(context.workspace.rootPath);
	const before = scope.before;
	const sameFolder =
		before !== undefined && rootPath === normalizedPath(before.worktreePath);
	const projects = deps.readProjects();
	const project =
		projectAtPath(projects, context.project.rootPath) ??
		(sameFolder ? projects.find(({ id }) => id === before.projectId) : undefined);
	if (!project) return false;
	const atRoot = rootPath === normalizedPath(project.path);
	const terminal = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		agentId,
		projectId: context.project.projectId,
		projectPath: project.path,
		providerId: runtime.providerId,
		executionProfile: runtime.executionProfile,
		providerConversationRef: runtime.providerConversationRef,
		permissionMode: runtime.launchSelection.permissionMode,
	};
	const run = await deps.readAgentRun(agentId);
	if (!run) {
		// Without a Run, only a terminal Agent is listed, by its runtime alone.
		if (runtime.interactionProfile !== "native_cli") return false;
		const worktree: AgentRunPresentationWorktree = atRoot
			? { kind: "project_root" }
			: {
					kind: "existing_checkout",
					branch: sameFolder ? before.branch : "",
					rootPath,
				};
		const request = parseAgentRuntimeProjectionInput({
			...terminal,
			identity: "agent_runtime",
			// The backend keeps no display name of an Agent without a Run.
			agentName: agentId,
			sessionId: runtime.sessionId,
			workspaceId: runtime.workspaceId,
			generation: runtime.stopFence,
			workspaceRootPath: rootPath,
			...(runtime.launchIdempotencyKey
				? { launchIdempotencyKey: runtime.launchIdempotencyKey }
				: {}),
		});
		await deps.presentTerminal({ ...request, worktree }, project);
		return true;
	}
	const launch = await deps.readRunLaunch(
		runtime.routeAuthority,
		agentId,
		run.operationId,
	);
	// An Agent moved to its project's root works there; any other folder must
	// be the one its Run started it in.
	if (
		launch.interactionProfile !== runtime.interactionProfile ||
		(!atRoot && receiptFolder(launch.worktree, project.path) !== rootPath)
	) {
		return false;
	}
	const worktree: AgentRunReceiptWorktree = atRoot
		? { kind: "project_root" }
		: launch.worktree;
	const parent =
		parseAgentRunParentAgentV1(launch.parent) ??
		parseAgentRunParentSessionV1(launch.parent);
	if (
		launch.interactionProfile === "structured_protocol" &&
		runtime.interactionProfile === "structured_protocol"
	) {
		const permissionMode = runtime.launchSelection.permissionMode;
		if (!CHAT_PERMISSION_MODES.has(permissionMode)) return false;
		await deps.presentChat(
			{
				schemaVersion: 1,
				backend: runtime.backend,
				operationId: run.operationId,
				agentId,
				agentName: launch.agentName,
				projectId: context.project.projectId,
				providerId: runtime.providerId,
				executionProfile: runtime.executionProfile,
				workspaceId: context.workspace.workspaceId,
				// As `dure run` presents a Chat: its conversation is the backend's.
				providerConversationRef: null,
				worktree,
				permissionMode: permissionMode as DureStructuredAgentRunResultV1["permissionMode"],
				interactionProfile: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: runtime.interactionSessionId,
			},
			project,
			parent,
		);
		return true;
	}
	if (
		launch.interactionProfile !== "native_cli" ||
		runtime.interactionProfile !== "native_cli"
	) {
		return false;
	}
	// Its runtime now, which a rehost or an account switch moved to another
	// Session, with the key that Session was created by.
	const launchIdempotencyKey =
		runtime.launchIdempotencyKey ??
		(runtime.sessionId === launch.sessionId
			? launch.launchIdempotencyKey
			: undefined);
	const request = parseManagedRunProjectionInput({
		...terminal,
		operationId: run.operationId,
		agentName: launch.agentName,
		preparedSessionId: launch.preparedSessionId,
		sessionId: runtime.sessionId,
		workspaceId: runtime.workspaceId,
		generation: runtime.stopFence,
		...(launchIdempotencyKey ? { launchIdempotencyKey } : {}),
		worktree,
		...(parent ? { parent } : {}),
		...(typeof launch.startedAtMs === "number"
			? { startedAtMs: launch.startedAtMs }
			: {}),
	});
	await deps.presentTerminal(request, project);
	return true;
}
