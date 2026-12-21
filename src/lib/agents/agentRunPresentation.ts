import type { AgentRunPresentationWorktree } from "@/lib/agents/agentRunWorkspacePresentation";
import type { ManagedRunPanePresentationRequest } from "@/lib/cli/cliManagedRunPresentation";
import {
	type AgentRunRoute,
	projectionInput,
} from "@/lib/cli/managedRunBackgroundPresentation";
import type { DureNativeAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";

export function agentRunPresentationRequest(
	run: DureNativeAgentRunResultV1,
	target: {
		projectPath: string;
		route: AgentRunRoute;
		presentationWorktree: AgentRunPresentationWorktree;
		spaceId: string;
		windowLabel: string;
		referencePanelId?: string;
		position?: PanelPosition;
		/** When the Run's spawn operation started; the Agent keeps it. */
		startedAtMs?: number;
	},
): ManagedRunPanePresentationRequest {
	return {
		...projectionInput(run, target.projectPath, target.route),
		...(target.startedAtMs === undefined
			? {}
			: { startedAtMs: target.startedAtMs }),
		presentationWorktree: target.presentationWorktree,
		spaceId: target.spaceId,
		windowLabel: target.windowLabel,
		...(target.referencePanelId
			? { referencePanelId: target.referencePanelId }
			: {}),
		...(target.position ? { panePosition: target.position } : {}),
	};
}
