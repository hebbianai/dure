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
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentNow, useWorkedFor } from "@/components/team/useAgentNow";
import { useWorkResume } from "@/components/work/useWorkResume";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { unansweredSinceMs } from "@/lib/work/agentNow";
import { isWorkAttentionState } from "@/lib/work/workSideWorkView";

const OpenAgentWork = createContext<
	((display: AgentDisplayState) => void) | undefined
>(undefined);

/** Opens where the agent's attention mark (approval, input, sign-in) can be
 * answered, where the screen has an answerable surface. */
export const OpenAgentWorkProvider = OpenAgentWork.Provider;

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
	const needs = useNeedsPerson();
	if (now === undefined) return null;
	// An ended session reads as its Work row says it (#3407).
	const away =
		partner?.kind === "agent" && exitedOnItsOwn(needs.get(partner.agentId ?? ""))
			? "agents.row.unexpectedExit"
			: "work.conversations.notRunning";
	const said =
		now.kind === "responding" ? null : (
			<>
				<span className="shrink-0">
					{t(now.display === "exited" ? away : AGENT_STATUS_MARK[now.display].labelKey)}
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
					) : now.kind === "waits" && openWork && isWorkAttentionState(now.display) ? (
						<button
							type="button"
							aria-label={t("work.conversation.showWork")}
							className={`${LINE} max-w-full cursor-pointer rounded-sm text-left outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring/50`}
							onClick={() => openWork(now.display)}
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
