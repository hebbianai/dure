import { AgentLaunchSelectionSurfaceControls } from "@/components/agents/AgentLaunchSelectionControls";
import { useAgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { Agent } from "@/types";

/** A terminal Agent's launch pills (model, effort, permissions), from the
 * surface that owns its launch selection: the pane's own, or its source
 * pane's in a large window. The toolbar shows them over the terminal; under
 * the Conversation the composer shows them in its place, as a Chat Agent's
 * composer does (#2718). A runtime transition the surface runs, or the
 * Agent's own pending account switch, locks them. */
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
			busy={transitioning || !!agent.pendingCredentialSwitch}
			presentation={presentation}
		/>
	);
}
