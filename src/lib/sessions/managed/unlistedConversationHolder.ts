import { agentTargetBackendProfileId, resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { t } from "@/lib/i18n";
import type { ManagedConversationUnlistedHolderError } from "@/lib/sessions/managed/managedConversationOwnership";
import { showErrorToast } from "@/lib/toast";
import { agentKey } from "@/lib/work/conversationList";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { useStore } from "@/store";

/** Says which Agent has a chosen conversation when this window doesn't list
 * it, and offers to show it: `show` opens it once it is listed, which starts
 * nothing; one that can't be listed opens as its row in Work (#4193). */
export function tellUnlistedConversationHolder(
	{
		agentId,
		agentName,
		backendProfileId,
		message,
	}: ManagedConversationUnlistedHolderError,
	show: (agentId: string) => void,
): void {
	showErrorToast(message, {
		action: {
			label: t("terminal.recovery.showAgent", { name: agentName }),
			run: () => void openConversationAgent(agentId, backendProfileId, show),
		},
	});
}

/** Open the exact Agent on the backend that identified it, even if the
 * app has not listed its Run yet. Pane navigation can return false when
 * there is no pane to reveal. In that case open the Work row. */
export async function openConversationAgent(
	agentId: string,
	backendProfileId: string,
	show: (agentId: string) => unknown,
): Promise<void> {
	const missing = () => !useStore.getState().agents.some(({ id }) => id === agentId);
	if (missing()) {
		await listUnlistedAgent(agentId, {
			work: { profile: backendProfileId, current: missing },
		}).catch(() => false);
	}
	// Pane navigation selects by ID alone. Only Work can disambiguate hosts.
	const { agents, projects } = useStore.getState();
	const target = resolveBackendAgentTarget(agents, projects, agentId);
	if (target.kind === "match" && agentTargetBackendProfileId(target.agent, projects) === backendProfileId
		&& show(agentId) !== false) return;
	await openWorkRow({ key: agentKey(backendProfileId, agentId) });
}
