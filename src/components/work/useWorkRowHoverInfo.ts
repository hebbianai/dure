import { useSyncExternalStore } from "react";
import { useLoginLabel } from "@/components/agents/useLoginLabel";
import type { WorkRow } from "@/components/work/useWorkConversations";
import {
	conversationPlace,
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import {
	resolveWorkRowHoverInfo,
	type WorkRowHoverInfo,
} from "@/lib/work/workRowHoverInfo";
import { useStore } from "@/store";

/** Store wiring for `WorkRowHoverCard`: mounted only while a row's hover card
 * is open so idle rows in the Work list pay zero selector cost. */
export function useWorkRowHoverInfo(
	row: WorkRow,
	name: string,
): WorkRowHoverInfo {
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	const launchPresentations = useStore(
		(state) => state.agentRuntimeLaunchPresentation,
	);
	useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const observedPlace = conversationPlace(row.agent?.id);
	const accountLabel = useLoginLabel(row.agent?.app);

	return resolveWorkRowHoverInfo({
		row,
		title: name,
		projects,
		sshHosts,
		launchPresentations,
		observedPlace,
		accountLabel,
	});
}
