// Pure, dependency-free key helpers for unfinished-agent notices (#4859).
// Kept free of stores, React, desktop i18n, and Tauri IPC so shared modules
// imported by `mobile/` (`finishedAgents.ts`, `workListViewOptions.ts`) can
// use them safely.
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import type { WorkConversationRow } from "@/lib/work/conversationList";

/** Stable composite key identifying one Agent on one backend profile. */
export function unfinishedKey(profileId: string, agentId: string): string {
	return `${profileId}:${agentId}`;
}

/** Resolves the backend-qualified unfinished store key for a Work row,
 * supporting both listed app agents and unlisted direct-conversation agents. */
export function workRowUnfinishedKey(
	row: Pick<WorkConversationRow, "agent" | "direct">,
): string | undefined {
	if (row.agent) {
		return unfinishedKey(row.agent.profile, row.agent.id);
	}
	if (row.direct) {
		const agentId = liveDirectAgentId(row.direct);
		if (agentId) return unfinishedKey(row.direct.source.profile, agentId);
	}
	return undefined;
}
