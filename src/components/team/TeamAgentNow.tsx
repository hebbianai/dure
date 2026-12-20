// The one line under a direct conversation's last message that says what its
// agent is doing now (#2967): the Chat's own `Responding…` line, with what
// its program reports and the time since the person's message waits for its
// answer where they are known; the wait as its mark names it; or that its
// session ended.
import { ChatRespondingLine } from "@/components/agents/chat/ChatRespondingLine";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useAgentNow } from "@/components/team/useAgentNow";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { t } from "@/lib/i18n";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { unansweredSinceMs } from "@/lib/work/agentNow";

function Quote({ message }: { message: string | undefined }) {
	return message ? (
		<span className="min-w-0 truncate text-muted-foreground">
			{t("agents.row.programQuote", { message })}
		</span>
	) : null;
}

export function TeamAgentNow({ listed }: { listed: TeamListedConversation }) {
	const { snapshot } = useTeamChannels();
	const now = useAgentNow(
		dmPartner(snapshot, listed.conversation),
		unansweredSinceMs(snapshot.messages.get(listed.key), snapshot.viewer),
	);
	if (now === undefined) return null;
	return (
		// No live region: its time changes every second, as the Chat's does.
		<div data-slot="team-agent-now" className="shrink-0 px-2.5 pb-1 @2xl/chat:px-4">
			<div className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5">
				<div className="col-start-2 min-w-0">
					{now.kind === "responding" ? (
						<ChatRespondingLine responding sinceMs={now.sinceMs ?? null}>
							<Quote message={now.reported} />
						</ChatRespondingLine>
					) : (
						<div className="flex min-w-0 items-baseline gap-2 text-[0.85em] text-muted-foreground">
							<span className="shrink-0">
								{now.kind === "waits"
									? t(AGENT_STATUS_MARK[now.display].labelKey)
									: t("agents.chat.lifecycle.session_exited")}
							</span>
							{now.kind === "waits" && <Quote message={now.reported} />}
						</div>
					)}
				</div>
			</div>
		</div>
	);
}
