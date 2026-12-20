import type { ComponentProps, ReactElement } from "react";
import {
	AgentLaunchSelectionSurfaceControls,
	useAgentLaunchSelectionOwner,
} from "@/components/agents/AgentLaunchSelectionControls";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";

/** The launch pills of the surface that owns an Agent's launch selection, as
 * a pane renders them: the owner, and the pills drawn from what it publishes. */
export function AgentLaunchSelectionControls({
	className,
	presentation,
	modelPickerRequest,
	...owner
}: Omit<Parameters<typeof useAgentLaunchSelectionOwner>[0], "launch"> & {
	launch: AgentRuntimeLaunchSelectionView;
} & Pick<
		ComponentProps<typeof AgentLaunchSelectionSurfaceControls>,
		"className" | "presentation" | "modelPickerRequest"
	>): ReactElement | null {
	const surface = useAgentLaunchSelectionOwner(owner);
	if (!surface) return null;
	return (
		<AgentLaunchSelectionSurfaceControls
			surface={surface}
			busy={surface.presentation.busy === true}
			className={className}
			presentation={presentation}
			modelPickerRequest={modelPickerRequest}
		/>
	);
}
