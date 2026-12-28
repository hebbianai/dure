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
	turn: { failed: "work.turnNotice.failed", uncertain: "work.turnNotice.uncertain" },
} as const;

// Dismissing changes only this desktop's presentation. Keep the last
// dismissed session per agent, never the message or its delivery state.
export const useDismissedNotices = create<Readonly<Record<string, string>>>(() => ({}));

type StoreState = ReturnType<typeof useStore.getState>;
type NoticeState = Pick<StoreState, "sessionScheduleNotices" | "sessionAgentRuntimeState">;

const dismissedKey = (agent: Agent) => JSON.stringify(["work-schedule-dismissed", managedBackendProfileId(agent), agent.id]);

function dismissNotice(agent: Agent): void {
	const key = dismissedKey(agent);
	useDismissedNotices.setState({ [key]: agent.sessionId });
	const storage = browserLocalStorage();
	if (storage) writePresentationItem(storage, key, agent.sessionId);
}

/** What `agent`'s last move left to say on its current session, until its
 * person closed it. The word to continue a stopped turn stands only until the
 * session has worked: whoever wrote to it told it. */
function standingNotice(
	{ sessionScheduleNotices, sessionAgentRuntimeState }: NoticeState,
	dismissed: Readonly<Record<string, string>>,
	agent: Agent,
) {
	const profile = managedBackendProfileId(agent);
	const notice = profile && sessionScheduleNotices[agent.sessionId]?.[profile];
	const binding = agent.runtimeBinding;
	if (!notice || binding?.runtime !== "hmux_managed_v1" || !binding.stopFence ||
		notice.routeAuthority.profileId !== profile ||
		notice.ownerKey !== agentRuntimePresentationOwnerKey(agent)
	) return undefined;
	const key = dismissedKey(agent);
	// Another window may have dismissed it: this one remembers its own only.
	if (dismissed[key] === agent.sessionId || readPresentationItem(browserLocalStorage(), key) === agent.sessionId) return undefined;
	if (!notice.turn) return notice;
	const now = sessionAgentRuntimeState[agent.sessionId];
	// A turn that failed is not counted as completed.
	const quiet = now?.terminalEpoch === binding.stopFence.terminalEpoch &&
		now.activity !== "working" && now.attention !== "error" && (now.turnCompletedCount ?? "0") === "0";
	return quiet ? notice : undefined;
}

/** The notice `agent`'s session missed. */
export function missedNotice(...of: Parameters<typeof standingNotice>) {
	const notice = standingNotice(...of);
	return notice?.state === "moved" ? undefined : notice;
}

/** Whether the word to continue surely didn't arrive, as the phone's line
 * says. One that may have arrived is told apart on the desktop only. */
export const surelyUntold = (notice: ReturnType<typeof missedNotice>) => notice?.turn === true && notice.state === "failed";

/** Ends the word to continue for each session that works now, also where its
 * turn then fails or is interrupted, which the Host counts nowhere. */
function endToldNotices(state: Pick<StoreState, "agents"> & NoticeState): void {
	for (const [sessionId, notices] of Object.entries(state.sessionScheduleNotices)) {
		const now = state.sessionAgentRuntimeState[sessionId];
		if (now?.activity !== "working" || !Object.values(notices).some(({ turn }) => turn)) continue;
		for (const agent of state.agents) {
			const binding = agent.runtimeBinding;
			if (agent.sessionId !== sessionId || binding?.runtime !== "hmux_managed_v1" ||
				binding.stopFence?.terminalEpoch !== now.terminalEpoch ||
				useDismissedNotices.getState()[dismissedKey(agent)] === sessionId
			) continue;
			if (notices[managedBackendProfileId(agent) ?? ""]?.turn) dismissNotice(agent);
		}
	}
}

export const watchToldNotices = () => useStore.subscribe(endToldNotices);

function useMoveNotice(agent: Agent | undefined) {
	const profile = agent && managedBackendProfileId(agent);
	const dismissed = useDismissedNotices();
	const notice = useStore((state) => agent && standingNotice(state, dismissed, agent));
	const binding = agent?.runtimeBinding;
	if (!agent || !profile || !notice || binding?.runtime !== "hmux_managed_v1" || !binding.stopFence) return undefined;

	return {
		profile,
		notice,
		expectedTerminalEpoch: binding.stopFence.terminalEpoch,
		dismiss: () => dismissNotice(agent),
	};
}

/** Its new session wasn't told something it needs. */
export function useScheduleNotice(agent: Agent | undefined, name: string) {
	const shown = useMoveNotice(agent);
	if (!agent || !shown || shown.notice.state === "moved") return undefined;
	const { profile, notice, expectedTerminalEpoch, dismiss } = shown;
	return {
		owner: notice.ownerKey,
		message: t(NOTICE_TEXT[notice.turn ? "turn" : notice.handover ? "handover" : "schedule"][notice.state], { name }),
		dismiss,
		retry: () => sendNativeAgentPrompt(
			{ agentId: agent.id, backendProfileId: profile, expectedTerminalEpoch },
			{ retryScheduleNoticeRevision: notice.revision, selectionRevision: notice.selectionRevision, routeAuthority: notice.routeAuthority },
		),
	};
}

/** It goes on with another provider, and its new session knows with what. */
export function useProviderMoveNotice(agent: Agent | undefined) {
	const shown = useMoveNotice(agent);
	return shown?.notice.state === "moved"
		? { profile: shown.profile, move: shown.notice, dismiss: shown.dismiss }
		: undefined;
}
