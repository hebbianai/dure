// Lists an Agent the app is missing in the background, with no pane or Space. An
// Agent a Run started is listed as `dure run` presents it, from the Run's
// receipt (its name, workspace, branch and parent), with the runtime it has
// now, so a later `dure runs open` finds the same Agent. Nothing starts: a
// non-Work terminal Agent is listed only while its Hmux session lives, a Chat
// Agent only by its Run, and a Work conversation may also list a stopped Run
// (never one removed by `agent_removal`) or a Run whose Hmux session has
// already exited. Managers and continuations stay local. A Work conversation
// names its own backend and requires a Run.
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
	presentEndedManagedRunProjectionInBackground,
	presentManagedRunProjectionInBackground,
} from "@/lib/cli/managedRunBackgroundPresentation";
import {
	type ManagedRunProjectionInput,
	parseAgentRuntimeProjectionInput,
	parseManagedRunProjectionInput,
} from "@/lib/cli/managedRunPresentationModel";
import type { DureStructuredAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { readAgentRun, readRunLaunch } from "@/lib/ipc/dureRunLaunch";
import { projectAtPath } from "@/lib/spaces/projectAdd";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

/** The runtime an Agent is listed by. */
type ListedAgentRuntime = Extract<
	DureAgentRuntimeProjectionInspectResultV1,
	{ state: "stable" }
>;

type ClosedAgentRuntime = Extract<
	DureAgentRuntimeProjectionInspectResultV1,
	{ state: "closed" }
>;

type StoppedWorkAgentRuntime = ClosedAgentRuntime & {
	stage: "stopped";
	source: NonNullable<ClosedAgentRuntime["source"]>;
	projectionContext: NonNullable<ClosedAgentRuntime["projectionContext"]>;
};

export interface UnlistedAgentScope {
	/** A manager feed names a child without a conversation. A running or
	 * resting child can be listed. An unlaunched Run may still need the person. */
	readonly child?: {
		profile: string;
		current(): boolean;
		absent(reason: "ended" | "unmanaged"): void;
	};
	readonly work?: {
		profile: string;
		current(): boolean;
		/** Only New can add a folder that the person just chose. */
		startedHere?(path: string): boolean;
		/** New waits for the answer to a start in a folder of the person's
		 * choice. This may be its agent, and New adds that folder. */
		newFolderComes?(): boolean;
	};
	/** Whether this is the runtime the caller is after. */
	readonly accepts?: (runtime: ListedAgentRuntime) => boolean;
	/** An Agent that worked in the same folder before. The folder is in its
	 * project, and an Agent without a Run has its branch there. */
	readonly before?: Pick<Agent, "projectId" | "worktreePath" | "branch">;
}

function isStoppedWorkRuntime(
	runtime: DureAgentRuntimeProjectionInspectResultV1,
	work: UnlistedAgentScope["work"],
): runtime is StoppedWorkAgentRuntime {
	return (
		work !== undefined &&
		runtime.state === "closed" &&
		runtime.stage === "stopped" &&
		runtime.closedBy !== "agent_removal" &&
		runtime.source !== undefined &&
		runtime.projectionContext !== undefined
	);
}

/** True only when exact session inspection proves the Hmux session exited or
 * is absent, never on unreachable/unprobed/mismatched observations. */
function isExitedOrMissingSession(error: unknown): boolean {
	if (error && typeof error === "object" && "code" in error) {
		if (
			error.code === "managed_session_not_found" ||
			error.code === "managed_session_exited"
		) {
			return true;
		}
	}
	return (
		error instanceof Error &&
		(error.message === "remote_hmux_session_not_found" ||
			error.message === "remote_hmux_session_exited")
	);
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
		presentEndedTerminal: (request: ManagedRunProjectionInput, project: Project) =>
			presentEndedManagedRunProjectionInBackground(request, {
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
		presentEndedChat: (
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
					ended: true,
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

/** Lists a steady Agent, a resting child or a stopped Run with a Work
 * conversation on the selected backend. Returns whether it was listed. */
export async function listUnlistedAgent(
	agentId: string,
	scope: UnlistedAgentScope = {},
	dependencies: Partial<ReturnType<typeof listingDependencies>> = {},
): Promise<boolean> {
	const work: UnlistedAgentScope["work"] = scope.work ?? scope.child;
	const deps = { ...listingDependencies(work), ...dependencies };
	const backendProfileId = work?.profile ?? "local";
	const runtime = await deps.inspect({ agentId, backendProfileId });
	if (runtime.state === "closed" || runtime.state === "unmanaged") {
		scope.child?.absent(runtime.state === "closed" ? "ended" : "unmanaged");
	}
	const stopped = isStoppedWorkRuntime(runtime, scope.work) ? runtime : undefined;
	// Account recovery can also leave a dormant target. Only a hibernation
	// carries the backend's rest time, and only until a wake or close.
	const resting =
		scope.child && runtime.state === "dormant" && runtime.restingSinceMs !== undefined
			? runtime
			: undefined;
	const stable = runtime.state === "stable" ? runtime : undefined;
	const active = stable ?? stopped ?? resting;
	if (!active || (stable && scope.accepts?.(stable) === false)) return false;
	const { projectionContext: context, routeAuthority } = active;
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
	const known = projectAtPath(projects, context.project.rootPath, host);
	const chosen = scope.work?.startedHere?.(context.project.rootPath) === true;
	const ownFolder = context.project.projectId === agentId;
	if (!ownFolder && !known && !chosen && scope.work?.newFolderComes?.()) return false;
	// Work also lists an agent in a project this app hasn't added (for example
	// on a server, #3622). Keep just its location in that case too.
	const placeOnly = work && (ownFolder || (!known && !chosen));
	let project: Project | undefined = placeOnly
		? {
				id: agentId,
				name: "",
				path: context.project.rootPath,
				isRepo: false,
				...(host ? { kind: "ssh", sshHostId: host } : { kind: "local" }),
			}
		: known ??
			(sameFolder ? projects.find(({ id }) => id === before.projectId) : undefined);
	if (!project && !chosen) return false;
	const run = await deps.readAgentRun(agentId, routeAuthority);
	if (work && (!run || !work.current())) return false;
	const projectPath = project?.path ?? context.project.rootPath;
	const atRoot = rootPath === normalizedPath(projectPath);
	const selection = stable ?? stopped?.source;
	const interactionProfile = selection?.interactionProfile ?? resting?.targetInteractionProfile;
	const providerId = stable?.providerId ?? context.agent.providerId;
	const providerConversationRef = active.providerConversationRef ?? null;
	const terminalBase = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		...target,
		backendProfileId,
		agentId,
		projectId: context.project.projectId,
		projectPath,
		providerId,
		providerConversationRef,
	};
	if (!run) {
		// Without a Run, only a live terminal Agent is listed, by its runtime alone.
		if (!project || !stable || stable.interactionProfile !== "native_cli") return false;
		const worktree: AgentRunPresentationWorktree = atRoot
			? { kind: "project_root" }
			: {
					kind: "existing_checkout",
					branch: sameFolder ? before.branch : "",
					rootPath,
				};
		const request = parseAgentRuntimeProjectionInput({
			...terminalBase,
			permissionMode: stable.launchSelection.permissionMode,
			executionProfile: stable.executionProfile,
			identity: "agent_runtime",
			// The backend keeps no display name of an Agent without a Run.
			agentName: agentId,
			sessionId: stable.sessionId,
			workspaceId: stable.workspaceId,
			generation: stable.stopFence,
			workspaceRootPath: rootPath,
			...(stable.launchIdempotencyKey
				? { launchIdempotencyKey: stable.launchIdempotencyKey }
				: {}),
		});
		await deps.presentTerminal({ ...request, worktree }, project);
		return true;
	}
	const launch = await deps.readRunLaunch(
		routeAuthority,
		agentId,
		run.operationId,
	);
	// An Agent moved to its project's root works there; any other folder must
	// be the one its Run started it in.
	if (
		work?.current() === false ||
		launch.interactionProfile !== interactionProfile ||
		(!atRoot && receiptFolder(launch.worktree, projectPath) !== rootPath)
	) {
		return false;
	}
	// A dormant projection names the account it will wake on but says
	// nothing about current permissions. Never restore an earlier grant.
	const executionProfile = selection?.executionProfile ?? resting?.targetExecutionProfile ?? launch.executionProfile;
	const permissionMode = selection?.launchSelection.permissionMode ?? "default";
	const interactionSessionId = stable
		? stable.interactionProfile === "structured_protocol"
			? stable.interactionSessionId
			: undefined
		: launch.interactionProfile === "structured_protocol"
			? launch.interactionSessionId
			: undefined;
	if (
		launch.interactionProfile === "structured_protocol" &&
		(!interactionSessionId || !executionProfile)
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
	// A schedule's Run has no parent, even if someone later chose a manager.
	if (resting && !parent && !launch.hasClientParent) return false;
	const startedAtMs =
		typeof launch.startedAtMs === "number" ? launch.startedAtMs : undefined;
	if (launch.interactionProfile === "structured_protocol") {
		const chatRun: DureStructuredAgentRunResultV1 = {
			schemaVersion: 1,
			backend: active.backend,
			operationId: run.operationId,
			agentId,
			agentName: launch.agentName,
			projectId: context.project.projectId,
			providerId,
			executionProfile: executionProfile!,
			workspaceId: context.workspace.workspaceId,
			// As `dure run` presents a live Chat: its conversation is the backend's.
			providerConversationRef: stable ? null : providerConversationRef,
			worktree,
			permissionMode,
			interactionProfile: "structured_protocol",
			backendProfileId,
			interactionSessionId: interactionSessionId!,
		};
		if (stopped || resting) {
			await deps.presentEndedChat(chatRun, project, parent, startedAtMs, target);
		} else {
			await deps.presentChat(chatRun, project, parent, startedAtMs, target);
		}
		return true;
	}
	if (stopped || resting) {
		const request = parseManagedRunProjectionInput({
			...terminalBase,
			permissionMode,
			...(executionProfile ? { executionProfile } : {}),
			operationId: run.operationId,
			agentName: launch.agentName,
			preparedSessionId: launch.preparedSessionId,
			sessionId: launch.sessionId,
			workspaceId: context.workspace.workspaceId,
			generation: launch.generation,
			launchIdempotencyKey: launch.launchIdempotencyKey,
			worktree,
			...(parent ? { parent } : {}),
			...(startedAtMs === undefined ? {} : { startedAtMs }),
		});
		await deps.presentEndedTerminal(request, project);
		return true;
	}
	if (stable?.interactionProfile !== "native_cli") {
		return false;
	}
	// Its runtime now, which a rehost or an account switch moved to another
	// Session, with the key that Session was created by.
	const launchIdempotencyKey =
		stable.launchIdempotencyKey ??
		(stable.sessionId === launch.sessionId
			? launch.launchIdempotencyKey
			: undefined);
	const request = parseManagedRunProjectionInput({
		...terminalBase,
		permissionMode,
		executionProfile: stable.executionProfile,
		operationId: run.operationId,
		agentName: launch.agentName,
		preparedSessionId: launch.preparedSessionId,
		sessionId: stable.sessionId,
		workspaceId: stable.workspaceId,
		generation: stable.stopFence,
		...(launchIdempotencyKey ? { launchIdempotencyKey } : {}),
		worktree,
		...(parent ? { parent } : {}),
		...(startedAtMs === undefined ? {} : { startedAtMs }),
	});
	try {
		await deps.presentTerminal(request, project);
		return true;
	} catch (error) {
		if (work && isExitedOrMissingSession(error)) {
			if (scope.child) {
				scope.child.absent("ended");
				return false;
			}
			if (!work.current()) return false;
			await deps.presentEndedTerminal(request, project);
			return true;
		}
		throw error;
	}
}
