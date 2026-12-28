import { create } from "zustand";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { t } from "@/lib/i18n";
import { sendNativeAgentPrompt } from "@/lib/ipc/dureAgentNativeInput";
import { browserLocalStorage, readPresentationItem, writePresentationItem } from "@/lib/persistence/windowPresentationStorage";
import { useStore } from "@/store";
import type { Agent } from "@/types";

// Dismissing changes only this desktop's presentation. Keep the last
// dismissed session per agent, never the message or its delivery state.
const useDismissed = create<Record<string, string>>(() => ({}));

type NoticeState = Pick<ReturnType<typeof useStore.getState>, "sessionScheduleNotices" | "sessionAgentRuntimeState">;

/** The notice `agent`'s session missed. The word to continue a stopped turn
 * stands only until the session has worked: whoever wrote to it told it. */
export function missedNotice({ sessionScheduleNotices, sessionAgentRuntimeState }: NoticeState, agent: Agent) {
	const profile = managedBackendProfileId(agent);
	const notice = profile && sessionScheduleNotices[agent.sessionId]?.[profile];
	const binding = agent.runtimeBinding;
	if (!notice || binding?.runtime !== "hmux_managed_v1" || !binding.stopFence ||
		notice.routeAuthority.profileId !== profile ||
		notice.ownerKey !== agentRuntimePresentationOwnerKey(agent)
	) return undefined;
	if (!notice.turn) return notice;
	const now = sessionAgentRuntimeState[agent.sessionId];
	const quiet = now?.terminalEpoch === binding.stopFence.terminalEpoch &&
		now.activity !== "working" && (now.turnCompletedCount ?? "0") === "0";
	return quiet ? notice : undefined;
}

export function useScheduleNotice(agent: Agent | undefined, name: string) {
	const profile = agent && managedBackendProfileId(agent);
	const notice = useStore((state) => agent && missedNotice(state, agent));
	const key = JSON.stringify(["work-schedule-dismissed", profile, agent?.id]);
	const dismissed = useDismissed((state) => state[key]);
	const binding = agent?.runtimeBinding;
	if (!agent || !profile || !notice ||
		binding?.runtime !== "hmux_managed_v1" || !binding.stopFence ||
		(dismissed ?? readPresentationItem(browserLocalStorage(), key)) === binding.sessionId
	) return undefined;

	const expectedTerminalEpoch = binding.stopFence.terminalEpoch;
	return {
		owner: notice.ownerKey,
		message: t(`work.${notice.turn ? "turnNotice" : "scheduleNotice"}.${notice.state}`, { name }),
		dismiss() {
			useDismissed.setState({ [key]: binding.sessionId });
			const storage = browserLocalStorage();
			if (storage) writePresentationItem(storage, key, binding.sessionId);
		},
		retry: () => sendNativeAgentPrompt(
			{ agentId: agent.id, backendProfileId: profile, expectedTerminalEpoch },
			{ retryScheduleNoticeRevision: notice.revision, selectionRevision: notice.selectionRevision, routeAuthority: notice.routeAuthority },
		),
	};
}
