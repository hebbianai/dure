// Tells a stopped agent to go on, from the bar that says it stopped (#4550).
import { type ReactNode, useMemo, useState } from "react";
import { create } from "zustand";
import { type ChatGoOn, ChatTurnFailureSurfaceProvider } from "@/components/agents/chat/ChatTurnFailureActions";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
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

/** Whether Work told the agent to go on from `stop` already. */
export function useToldToGoOn(profile: string, agentId: string, stop: string | undefined): boolean {
	return useToldStops((stops) => stop !== undefined && stops[stopPlace(profile, agentId)] === stop);
}

/** Tells `agent` to go on in its conversation with the person, as a message
 * they typed there would. `stop` names the stop it goes on from; without one
 * there is nothing to press. */
export function useGoOn(agent: Agent, stop: string | undefined): ChatGoOn | undefined {
	const profile = agentBackendProfileId(agent);
	const place = stopPlace(profile, agent.id);
	const told = useToldToGoOn(profile, agent.id, stop);
	const [refused, setRefused] = useState<{ stop: string; notice: TeamNotice }>();
	return useMemo(() => {
		if (stop === undefined) return undefined;
		return {
			told,
			...(refused?.stop === stop && { note: noticeText(refused.notice, undefined) }),
			run: () => {
				if (useToldStops.getState()[place] === stop) return;
				useToldStops.setState({ [place]: stop });
				setRefused(undefined);
				void writeFirst(directConversations(), { profile, agentId: agent.id }, t("agents.chat.recovery.goOnMessage")).then(
					(outcome) => {
						// One this device keeps goes by itself later.
						if (outcome.taken || outcome.notice.reason === NOT_SENT) return;
						if (useToldStops.getState()[place] === stop) useToldStops.setState({ [place]: undefined });
						setRefused({ stop, notice: outcome.notice });
					},
				);
			},
		};
	}, [agent.id, profile, place, stop, told, refused]);
}

/** Gives the bar in `children` that press while `agent`'s Host reports the
 * error it stands at. */
export function WorkStoppedAgent({ agent, children }: { agent: Agent; children: ReactNode }) {
	const { runtime } = useNativeAgentResponseState(agent);
	const stop =
		runtime?.lifecycle === "running" && runtime.attention === "error"
			? JSON.stringify([runtime.terminalEpoch, runtime.attentionId ?? runtime.attentionSinceUnixMs])
			: undefined;
	return <ChatTurnFailureSurfaceProvider goOn={useGoOn(agent, stop)}>{children}</ChatTurnFailureSurfaceProvider>;
}
