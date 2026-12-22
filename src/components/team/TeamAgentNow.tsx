// The one line under a direct conversation's last message that says what its
// agent is doing now (#2967), in its mark's own words: that it works, for
// how long and what its program reports, where they are known; that its
// Host has had no sign of it for long; the wait; that its session ended; or
// that this window can't reach it.
import { createContext, useContext } from "react";
import { Button } from "@/components/ui/button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { useAgentNow, useWorkedFor } from "@/components/team/useAgentNow";
import { useWorkResume } from "@/components/work/useWorkResume";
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

const Dot = () => (
	<span aria-hidden="true" className="shrink-0">
		·
	</span>
);

export function TeamAgentNow({ listed }: { listed: TeamListedConversation }) {
	const { snapshot } = useTeamChannels();
	const openWork = useContext(OpenAgentWork);
	const partner = dmPartner(snapshot, listed.conversation);
	const now = useAgentNow(partner, unansweredSinceMs(snapshot.messages.get(listed.key), snapshot.viewer));
	const worked = useWorkedFor(now?.kind === "responding" ? now.sinceMs : undefined);
	// One of this app's agents whose session ended: Resume, right above the
	// box (#3407).
	const ended = now?.kind === "away" && now.display === "exited" && partner?.kind === "agent" ? partner.agentId : undefined;
	const app = useIndexedAgent(ended ?? "");
	const { resume, resuming } = useWorkResume(app);
	if (now === undefined) return null;
	const said =
		now.kind === "responding" ? null : (
			<>
				<span className="shrink-0">
					{/* An ended session reads as its Work row says it (#3407). */}
					{t(now.display === "exited" ? "work.conversations.notRunning" : AGENT_STATUS_MARK[now.display].labelKey)}
				</span>
				{now.kind === "waits" && <Quote message={now.reported} />}
				{resume && (
					<Button
						type="button"
						size="xs"
						variant="attention"
						className="shrink-0"
						disabled={resuming}
						aria-busy={resuming || undefined}
						onClick={resume}
					>
						{t("common.resumeContinue")}
					</Button>
				)}
			</>
		);
	return (
		// No live region: its time changes as the turn goes.
		<div data-slot="team-agent-now" className="shrink-0 px-2.5 pb-1 @2xl/chat:px-4">
			<div className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5">
				<div className="col-start-2 min-w-0">
					{now.kind === "responding" ? (
						// The word moves while the agent is seen to work, and stands
						// still once nothing says it does.
						<div className={`${LINE} gap-1.5`}>
							{now.unconfirmed ? (
								<span className="shrink-0" title={t("agents.progress.unconfirmedDescription")}>
									{t("agents.progress.unconfirmed")}
								</span>
							) : (
								<TextShimmer className="shrink-0">{t(AGENT_STATUS_MARK[now.display].labelKey)}</TextShimmer>
							)}
							{worked && (
								<>
									<Dot />
									<span className="shrink-0 tabular-nums">{worked}</span>
								</>
							)}
							{now.reported && (
								<>
									<Dot />
									<Quote message={now.reported} />
								</>
							)}
						</div>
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
