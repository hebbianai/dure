import { AgentLaunchSelectionSurfaceControls } from "@/components/agents/AgentLaunchSelectionControls";
import { useAgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import type { Agent } from "@/types";

/** A terminal Agent's launch pills (model, effort, permissions), from the
 * surface that owns its launch selection: the pane's own, or that pane's as
 * a large window or the Work view sees it. The toolbar shows them over the
 * terminal; under the Conversation the composer shows them in its place, as a
 * Chat Agent's composer does (#2718). A runtime transition this surface runs,
 * a launch switch the owning pane runs, anything else that makes that pane
 * refuse picks, or the Agent's own pending account switch locks them. */
export function NativeAgentLaunchControls({
	agent,
	surface,
	transitioning = false,
}: {
	agent: Agent;
	surface: AgentLaunchSelectionSurface;
	transitioning?: boolean;
}) {
	const presentation = useAgentLaunchControlsPresentation(surface.presentation);
	return (
		<AgentLaunchSelectionSurfaceControls
			surface={surface}
			busy={
				transitioning ||
				surface.presentation.switching ||
				surface.presentation.busy === true ||
				agentWaitingChange(agent)?.owner === "app"
			}
			presentation={presentation}
		/>
	);
}
