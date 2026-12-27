// Tells a stopped agent to go on, from the bar that says it stopped (#4550).
import { type ReactNode, useMemo, useState } from "react";
import { type ChatGoOn, ChatTurnFailureSurfaceProvider } from "@/components/agents/chat/ChatTurnFailureActions";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { TeamNotice } from "@/lib/team/teamModel";
import { noticeText } from "@/lib/team/teamNotices";
import { NOT_SENT } from "@/lib/work/sendWriteFirst";
import { writeFirst } from "@/lib/work/writeFirst";
import type { Agent } from "@/types";

/** Tells `agent` to go on in its conversation with the person, as a message
 * they typed there would. */
export function useGoOn(agent: Agent): ChatGoOn {
	const [told, setTold] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const profile = agentBackendProfileId(agent);
	return useMemo(
		() => ({
			told,
			...(notice && { note: noticeText(notice, undefined) }),
			run: () => {
				setTold(true);
				setNotice(undefined);
				void writeFirst(directConversations(), { profile, agentId: agent.id }, t("agents.chat.recovery.goOnMessage")).then(
					(outcome) => {
						// One this device keeps goes by itself later.
						if (outcome.taken || outcome.notice.reason === NOT_SENT) return;
						setTold(false);
						setNotice(outcome.notice);
					},
				);
			},
		}),
		[agent.id, profile, told, notice],
	);
}

/** Gives the bar in `children` that press, for an error whose reason only
 * `agent`'s Host or backend told. Mounted while the agent stands at it. */
export function WorkStoppedAgent({ agent, children }: { agent: Agent; children: ReactNode }) {
	return <ChatTurnFailureSurfaceProvider goOn={useGoOn(agent)}>{children}</ChatTurnFailureSurfaceProvider>;
}
