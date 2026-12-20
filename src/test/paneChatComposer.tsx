import type { ComponentProps } from "react";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";

/** The Chat composer as an Agent's pane renders it, with the launch pills
 * the pane owns, made from `launch` as the pane makes them (#2718). */
export function PaneChatComposer({
	launch,
	catalogSource,
	...composer
}: Omit<
	ComponentProps<typeof ChatComposer>,
	"launchSelection" | "replacing" | "onSubmittingChange"
> & {
	launch: AgentRuntimeLaunchSelectionView;
	catalogSource?: ProviderCatalogSource;
}) {
	const owner = useChatLaunchSelectionOwner(composer.session, {
		agentId: composer.session.draftIdentity.agentId,
		launch,
		catalogSource,
		busy: composer.disabled,
	});
	return (
		<ChatComposer
			{...composer}
			launchSelection={owner.launchSelection}
			{...owner.composer}
		/>
	);
}
