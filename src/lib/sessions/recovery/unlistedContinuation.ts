import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import {
	backgroundManagedRunPresentationDependencies,
	presentManagedRunProjectionInBackground,
} from "@/lib/cli/managedRunBackgroundPresentation";
import {
	type ManagedRunProjectionInput,
	parseAgentRuntimeProjectionInput,
	parseManagedRunProjectionInput,
} from "@/lib/cli/managedRunPresentationModel";
import type { HmuxConversationWriter } from "@/lib/ipc/hmuxContracts";
import { readAgentRun, readSessionAgentId } from "@/lib/ipc/dureSessionAgents";
import { projectAtPath } from "@/lib/spaces/projectAdd";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

const dependencies = {
	readSessionAgentId,
	readAgentRun,
	inspect: inspectAgentRuntimeProjection,
	readProjects: (): readonly Project[] => useStore.getState().projects,
	present: (request: ManagedRunProjectionInput, project: Project) =>
		presentManagedRunProjectionInBackground(request, {
			...backgroundManagedRunPresentationDependencies,
			// Adding a project is a person's act: it also trusts the folder.
			ensureProject: async () => project,
		}),
};

const normalizedPath = (path: string) => path.replace(/\/+$/u, "") || path;

/** Finds whose live session holds `ended`'s conversation and lists that Agent,
 * without opening a pane, adding a project or starting anything: one that an
 * older CLI, or another app, started. The backend's own runtime record has to
 * say the same session and conversation as Hmux. Returns whether the holder is
 * accounted for: listed now, or `ended` itself on a session of its own. */
export async function listContinuingAgent(
	ended: Agent,
	conversationId: string,
	writer: HmuxConversationWriter,
	{
		readSessionAgentId,
		readAgentRun,
		inspect,
		readProjects,
		present,
	} = dependencies,
): Promise<boolean> {
	const agentId = await readSessionAgentId(writer.sessionId, writer.workspaceId);
	if (!agentId) return false;
	if (agentId === ended.id) return true;
	const runtime = await inspect({ agentId, backendProfileId: "local" });
	if (
		runtime.state !== "stable" ||
		runtime.interactionProfile !== "native_cli" ||
		runtime.sessionId !== writer.sessionId ||
		runtime.providerId !== ended.provider ||
		runtime.providerConversationRef !== conversationId
	) {
		return false;
	}
	const rootPath = normalizedPath(runtime.projectionContext.workspace.rootPath);
	const sameFolder = rootPath === normalizedPath(ended.worktreePath);
	const projects = readProjects();
	// The folder the ended Agent worked in is in its own project.
	const project =
		projectAtPath(projects, runtime.projectionContext.project.rootPath) ??
		(sameFolder ? projects.find(({ id }) => id === ended.projectId) : undefined);
	if (!project) return false;
	const run = await readAgentRun(agentId);
	const common = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		agentId,
		// The backend keeps no display name. The conversation's own moves to
		// this Agent once its Host proves that it continues it.
		agentName: run?.name ?? agentId,
		projectId: runtime.projectionContext.project.projectId,
		projectPath: project.path,
		providerId: runtime.providerId,
		executionProfile: runtime.executionProfile,
		providerConversationRef: conversationId,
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
	const worktree =
		rootPath === normalizedPath(project.path)
			? ({ kind: "project_root" } as const)
			: ({
					kind: "existing_checkout",
					// The backend records no branch; the same folder has this one.
					branch: sameFolder ? ended.branch : "",
					rootPath,
				} as const);
	await present({ ...request, worktree }, project);
	return true;
}
