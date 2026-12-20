// The one line under a direct conversation's last message that says what its
// agent is doing now (#2967): the Chat's own `Responding…` line, with what
// its program reports and the time since the person's message waits for its
// answer where they are known; the wait as its mark names it; or that its
// session ended.
import { createContext, useContext } from "react";
import { ChatRespondingLine } from "@/components/agents/chat/ChatRespondingLine";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useAgentNow } from "@/components/team/useAgentNow";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { unansweredSinceMs } from "@/lib/work/agentNow";

const OpenAgentWork = createContext<(() => void) | undefined>(undefined);

/** Opens the agent's work beside its conversation, where the screen has it. */
export const OpenAgentWorkProvider = OpenAgentWork.Provider;

/** The waits answered in the agent's work: a terminal agent's permission
 * prompt or question has no answer from the box under the line. */
const ANSWERED_IN_ITS_WORK: ReadonlySet<AgentDisplayState> = new Set(["blocked", "input"]);

function Quote({ message }: { message: string | undefined }) {
	return message ? (
		<span className="min-w-0 truncate text-muted-foreground">
			{t("agents.row.programQuote", { message })}
		</span>
	) : null;
}

const LINE = "flex min-w-0 items-baseline gap-2 text-[0.85em] text-muted-foreground";

export function TeamAgentNow({ listed }: { listed: TeamListedConversation }) {
	const { snapshot } = useTeamChannels();
	const openWork = useContext(OpenAgentWork);
	const now = useAgentNow(
		dmPartner(snapshot, listed.conversation),
		unansweredSinceMs(snapshot.messages.get(listed.key), snapshot.viewer),
	);
	if (now === undefined) return null;
	const said =
		now.kind === "waits" ? (
			<>
				<span className="shrink-0">{t(AGENT_STATUS_MARK[now.display].labelKey)}</span>
				<Quote message={now.reported} />
			</>
		) : (
			<span className="shrink-0">{t("agents.chat.lifecycle.session_exited")}</span>
		);
	return (
		// No live region: its time changes every second, as the Chat's does.
		<div data-slot="team-agent-now" className="shrink-0 px-2.5 pb-1 @2xl/chat:px-4">
			<div className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5">
				<div className="col-start-2 min-w-0">
					{now.kind === "responding" ? (
						<ChatRespondingLine responding sinceMs={now.sinceMs ?? null}>
							<Quote message={now.reported} />
						</ChatRespondingLine>
					) : now.kind === "waits" && openWork && ANSWERED_IN_ITS_WORK.has(now.display) ? (
						<button
							type="button"
							aria-label={t("work.conversation.showWork")}
							className={`${LINE} max-w-full cursor-pointer rounded-sm text-left outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring/50`}
							onClick={openWork}
						>
							{said}
						</button>
					) : (
						<div className={LINE}>{said}</div>
					)}
				</div>
			</div>
		</div>
	);
}
