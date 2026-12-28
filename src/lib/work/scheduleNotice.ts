import { create } from "zustand";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { t } from "@/lib/i18n";
import { sendNativeAgentPrompt } from "@/lib/ipc/dureAgentNativeInput";
import { browserLocalStorage, readPresentationItem, writePresentationItem } from "@/lib/persistence/windowPresentationStorage";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const NOTICE_TEXT = {
	schedule: { failed: "work.scheduleNotice.failed", uncertain: "work.scheduleNotice.uncertain" },
	handover: { failed: "work.scheduleNotice.handoverFailed", uncertain: "work.scheduleNotice.handoverUncertain" },
} as const;

// Dismissing changes only this desktop's presentation. Keep the last
// dismissed session per agent, never the message or its delivery state.
const useDismissed = create<Record<string, string>>(() => ({}));

export function useScheduleNotice(agent: Agent | undefined, name: string) {
	const profile = agent && managedBackendProfileId(agent);
	const notice = useStore((state) => agent && profile ? state.sessionScheduleNotices[agent.sessionId]?.[profile] : undefined);
	const key = JSON.stringify(["work-schedule-dismissed", profile, agent?.id]);
	const dismissed = useDismissed((state) => state[key]);
	const binding = agent?.runtimeBinding;
	if (!agent || !profile || !notice ||
		binding?.runtime !== "hmux_managed_v1" || !binding.stopFence ||
		notice.routeAuthority.profileId !== profile ||
		notice.ownerKey !== agentRuntimePresentationOwnerKey(agent) ||
		(dismissed ?? readPresentationItem(browserLocalStorage(), key)) === binding.sessionId
	) return undefined;

	const expectedTerminalEpoch = binding.stopFence.terminalEpoch;
	return {
		owner: notice.ownerKey,
		message: t(NOTICE_TEXT[notice.handover ? "handover" : "schedule"][notice.state], { name }),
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
