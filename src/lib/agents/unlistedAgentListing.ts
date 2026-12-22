// Lists an Agent the app is missing in the background, with no pane or Space. An
// Agent a Run started is listed as `dure run` presents it, from the Run's
// receipt (its name, workspace, branch and parent), with the runtime it has
// now, so a later `dure runs open` finds the same Agent. Nothing starts: a
// terminal Agent is listed only while its Hmux session lives (presentation
// inspects it), a Chat Agent only by its Run. Managers and continuations stay
// local. A Work conversation names its own backend and requires a Run.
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
import { ensureRunProject } from "@/lib/agents/runPresentationProject";
import {
	presentStructuredRunInBackground,
	structuredRunPresentationDependencies,
} from "@/lib/agents/structuredRunPresentation";
import { type BackendPresentationTarget, presentationSshHostId } from "@/lib/cli/backendPresentationTarget";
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
	readonly work?: {
		profile: string;
		current(): boolean;
		/** Only New can add a folder that the person just chose. */
		startedHere?(path: string): boolean;
	};
	/** Whether this is the runtime the caller is after. */
	readonly accepts?: (runtime: ListedAgentRuntime) => boolean;
	/** An Agent that worked in the same folder before. The folder is in its
	 * project, and an Agent without a Run has its branch there. */
	readonly before?: Pick<Agent, "projectId" | "worktreePath" | "branch">;
}

function listingDependencies(work?: UnlistedAgentScope["work"]) {
	const setState: typeof structuredRunPresentationDependencies.setState = (change) => {
		if (work?.current() !== false) useStore.setState((state) => change(state));
	};
	return {
		inspect: inspectAgentRuntimeProjection,
		readAgentRun,
		readRunLaunch,
		readProjects: (): readonly Project[] => useStore.getState().projects,
		readHosts: () => useStore.getState().sshHosts,
		ensureProject: ensureRunProject,
		presentTerminal: (request: ManagedRunProjectionInput, project: Project) =>
			presentManagedRunProjectionInBackground(request, {
				...backgroundManagedRunPresentationDependencies,
				setState,
				ensureProject: async () => project,
			}),
		presentChat: (
			run: DureStructuredAgentRunResultV1,
			project: Project,
			parent: AgentRunParentRefV1 | undefined,
			startedAtMs: number | undefined,
			executionTarget: BackendPresentationTarget,
		) =>
			presentStructuredRunInBackground(
				run,
				{
					projectPath: project.path,
					executionTarget,
					...(parent ? { parent } : {}),
					...(startedAtMs === undefined ? {} : { startedAtMs }),
				},
				{
					...structuredRunPresentationDependencies,
					setState,
					ensureProject: async () => project,
				},
			),
	};
}

const normalizedPath = (path: string) => path.replace(/\/+$/u, "") || path;

/** The folder a Run's receipt says its Agent works in. */
function receiptFolder(worktree: AgentRunReceiptWorktree, projectPath: string) {
	return normalizedPath(
		worktree.kind === "existing_workspace"
			? worktree.rootPath
			: projectAgentRunWorkspace(worktree, projectPath).path,
	);
}

/** Lists `agentId` from the selected backend when its runtime is steady
 * and `scope` accepts it. Returns whether it was listed. */
export async function listUnlistedAgent(
	agentId: string,
	scope: UnlistedAgentScope = {},
	dependencies: Partial<ReturnType<typeof listingDependencies>> = {},
): Promise<boolean> {
	const { work } = scope;
	const deps = { ...listingDependencies(work), ...dependencies };
	const backendProfileId = work?.profile ?? "local";
	const runtime = await deps.inspect({ agentId, backendProfileId });
	if (runtime.state !== "stable" || scope.accepts?.(runtime) === false) {
		return false;
	}
	const { projectionContext: context, routeAuthority } = runtime;
	if (routeAuthority.profileId !== backendProfileId || context.agent.agentId !== agentId || work?.current() === false)
		return false;
	const { target } = routeAuthority;
	const host = presentationSshHostId(target, deps.readHosts(), (code) => {
		throw new Error(code);
	});
	const rootPath = normalizedPath(context.workspace.rootPath);
	const before = scope.before;
	const sameFolder =
		before !== undefined && rootPath === normalizedPath(before.worktreePath);
	const projects = deps.readProjects();
	// The start service uses the agent's own ID as the authority for its
	// private folder. Keep the location for the binding, never add a project.
	const owned = work && context.project.projectId === agentId;
	let project: Project | undefined = owned
		? {
				id: agentId,
				name: "",
				path: context.project.rootPath,
				isRepo: false,
				...(host ? { kind: "ssh", sshHostId: host } : { kind: "local" }),
			}
		: projectAtPath(projects, context.project.rootPath, host) ??
			(sameFolder ? projects.find(({ id }) => id === before.projectId) : undefined);
	if (!project && !work?.startedHere?.(context.project.rootPath)) return false;
	const run = await deps.readAgentRun(agentId, routeAuthority);
	if (work && (!run || !work.current())) return false;
	const projectPath = project?.path ?? context.project.rootPath;
	const atRoot = rootPath === normalizedPath(projectPath);
	const terminal = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		...target,
		backendProfileId,
		agentId,
		projectId: context.project.projectId,
		projectPath,
		providerId: runtime.providerId,
		executionProfile: runtime.executionProfile,
		providerConversationRef: runtime.providerConversationRef,
		permissionMode: runtime.launchSelection.permissionMode,
	};
	if (!run) {
		// Without a Run, only a terminal Agent is listed, by its runtime alone.
		if (!project || runtime.interactionProfile !== "native_cli") return false;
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
		work?.current() === false ||
		launch.interactionProfile !== runtime.interactionProfile ||
		(!atRoot && receiptFolder(launch.worktree, projectPath) !== rootPath)
	) {
		return false;
	}
	if (!project) {
		if (!work?.startedHere?.(projectPath)) return false;
		project = await deps.ensureProject(projectPath, host);
		if (!work.current()) return false;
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
				permissionMode: runtime.launchSelection.permissionMode,
				interactionProfile: "structured_protocol",
				backendProfileId,
				interactionSessionId: runtime.interactionSessionId,
			},
			project,
			parent,
			typeof launch.startedAtMs === "number" ? launch.startedAtMs : undefined,
			target,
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
