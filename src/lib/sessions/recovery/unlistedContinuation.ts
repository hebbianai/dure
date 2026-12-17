import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import { presentManagedRunProjectionInBackground } from "@/lib/cli/managedRunBackgroundPresentation";
import {
	parseAgentRuntimeProjectionInput,
	parseManagedRunProjectionInput,
} from "@/lib/cli/managedRunPresentationModel";
import type { HmuxConversationWriter } from "@/lib/ipc/hmuxContracts";
import { readAgentRun, readSessionAgentId } from "@/lib/ipc/dureSessionAgents";
import type { Agent } from "@/types";

const dependencies = {
	readSessionAgentId,
	readAgentRun,
	inspect: inspectAgentRuntimeProjection,
	present: presentManagedRunProjectionInBackground,
};

/** Lists the Agent whose live session holds `ended`'s conversation, without
 * opening a pane or starting anything: one that an older CLI, or another app,
 * started. The backend's own runtime record has to say the same session and
 * conversation as Hmux. Returns whether the app lists it now. */
export async function listContinuingAgent(
	ended: Agent,
	conversationId: string,
	writer: HmuxConversationWriter,
	{ readSessionAgentId, readAgentRun, inspect, present } = dependencies,
): Promise<boolean> {
	const agentId = await readSessionAgentId(writer.sessionId, writer.workspaceId);
	if (!agentId || agentId === ended.id) return false;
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
	const { project, workspace } = runtime.projectionContext;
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
		projectId: project.projectId,
		projectPath: project.rootPath,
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
	await present(
		run
			? parseManagedRunProjectionInput({
					...common,
					operationId: run.operationId,
					...(run.sessionId ? { preparedSessionId: run.sessionId } : {}),
					worktree:
						workspace.rootPath === project.rootPath
							? { kind: "project_root" }
							: {
									kind: "existing_workspace",
									sourceAgentId: ended.id,
									rootPath: workspace.rootPath,
								},
				})
			: parseAgentRuntimeProjectionInput({
					...common,
					identity: "agent_runtime",
					workspaceRootPath: workspace.rootPath,
				}),
	);
	return true;
}
