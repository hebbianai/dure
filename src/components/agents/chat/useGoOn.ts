// Tells a stopped agent to go on, from any bar that says it stopped (#4550).
import { useMemo, useState } from "react";
import { create } from "zustand";
import type { ChatGoOn } from "@/components/agents/chat/ChatTurnFailureActions";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { TeamNotice } from "@/lib/team/teamModel";
import { noticeText } from "@/lib/team/teamNotices";
import { NOT_SENT } from "@/lib/work/sendWriteFirst";
import { writeFirst } from "@/lib/work/writeFirst";
import type { Agent } from "@/types";

/** The stop each agent was last told to go on from, by its backend and ID. It
 * outlives the bar, so coming back to the conversation offers no second press,
 * and a new stop is a new one to go on from. */
const useToldStops = create<Record<string, string | undefined>>(() => ({}));

const stopPlace = (profile: string | undefined, agentId: string) => JSON.stringify([profile, agentId]);

/** Whether the agent was told to go on from `stop` already. */
export function useToldToGoOn(profile: string, agentId: string, stop: string | undefined): boolean {
	return useToldStops((stops) => stop !== undefined && stops[stopPlace(profile, agentId)] === stop);
}

/** A press that also answers why it didn't reach the agent, for one that
 * changes the bar it stood in. */
export interface GoOn extends ChatGoOn {
	/** The stop it goes on from. */
	readonly stop: string;
	readonly run: () => Promise<TeamNotice | undefined>;
}

/** Tells an agent identified by `(profile, agentId)` to go on in its
 * conversation with the person, as a message they typed there would.
 * `stop` names the episode it goes on from; without one there is nothing to press. */
export function useGoOnTarget(
	profile: string | undefined,
	agentId: string | undefined,
	stop: string | undefined,
): GoOn | undefined {
	const place = agentId ? stopPlace(profile, agentId) : undefined;
	const told = useToldToGoOn(profile ?? "", agentId ?? "", stop);
	const [refused, setRefused] = useState<{ stop: string; notice: TeamNotice }>();
	return useMemo(() => {
		if (profile === undefined || agentId === undefined || place === undefined || stop === undefined) return undefined;
		return {
			stop,
			told,
			...(refused?.stop === stop && { note: noticeText(refused.notice, undefined) }),
			run: () => {
				if (useToldStops.getState()[place] === stop) return Promise.resolve(undefined);
				useToldStops.setState({ [place]: stop });
				setRefused(undefined);
				return writeFirst(directConversations(), { profile, agentId }, t("agents.chat.recovery.goOnMessage")).then(
					(outcome) => {
						// One this device keeps goes by itself later.
						if (outcome.taken || outcome.notice.reason === NOT_SENT) return undefined;
						if (useToldStops.getState()[place] === stop) useToldStops.setState({ [place]: undefined });
						setRefused({ stop, notice: outcome.notice });
						return outcome.notice;
					},
				);
			},
		};
	}, [agentId, profile, place, stop, told, refused]);
}

/** Tells `agent` to go on in its conversation with the person, as a message
 * they typed there would. `stop` names the stop it goes on from; without one
 * there is nothing to press. */
export function useGoOn(agent: Agent, stop: string | undefined): GoOn | undefined {
	return useGoOnTarget(agentBackendProfileId(agent), agent.id, stop);
}
