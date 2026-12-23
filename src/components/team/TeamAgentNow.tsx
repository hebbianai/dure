// The one line under a direct conversation's last message that says what its
// agent is doing now (#2967), in its mark's own words: that it works, for
// how long and what its program reports, where they are known; that its
// Host has had no sign of it for long; the wait; that its session ended; or
// that this window can't reach it.
import { ChevronRight, TriangleAlert } from "lucide-react";
import { createContext, useContext } from "react";
import { Button } from "@/components/ui/button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import {
	useAgentNow,
	useQuietProgressNowMs,
	useVerifiedAgentActivityAt,
	useWorkedFor,
} from "@/components/team/useAgentNow";
import { useWorkResume } from "@/components/work/useWorkResume";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { cn } from "@/lib/utils";
import { unansweredSinceMs } from "@/lib/work/agentNow";
import { quietProgressDetail, unansweredStretchSinceMs } from "@/lib/work/quietProgress";
import { isWorkAttentionState } from "@/lib/work/workSideWorkView";

const OpenAgentWork = createContext<
	((display: AgentDisplayState) => void) | undefined
>(undefined);

/** Opens where the agent's attention mark (approval, input, sign-in) can be
 * answered, where the screen has an answerable surface. */
export const OpenAgentWorkProvider = OpenAgentWork.Provider;

function Quote({ message, emphasis = false }: { message: string | undefined; emphasis?: boolean }) {
	return message ? (
		<span className={cn("min-w-0 truncate", emphasis ? "text-foreground/90" : "text-muted-foreground")}>
			{t("agents.row.programQuote", { message })}
		</span>
	) : null;
}

const LINE = "flex min-w-0 items-baseline gap-2 text-[0.85em] text-muted-foreground";
const WAIT_BAR = "flex w-full min-w-0 items-center gap-2.5 rounded-lg border px-3 py-2 text-xs text-foreground";
const WAIT_TONE = {
	attention: "border-status-warn/45 bg-status-warn/12",
	danger: "border-status-error/45 bg-status-error/12",
} as const;
const WAIT_BUTTON =
	"group/agent-wait cursor-pointer text-left transition-colors hover:border-status-warn/65 hover:bg-status-warn/18 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-status-warn/50";

const Dot = () => (
	<span aria-hidden="true" className="shrink-0">
		·
	</span>
);

/** Also shown when a program asks its first question before the first message. */
export function AgentWaitBar({ display, reported }: { display: AgentDisplayState; reported?: string }) {
	const openWork = useContext(OpenAgentWork);
	const isDanger = AGENT_STATUS_MARK[display].tone === "danger";
	const tone = isDanger ? "danger" : "attention";
	const accent = isDanger ? "text-status-error" : "text-status-warn";
	const canOpenWork = Boolean(openWork && isWorkAttentionState(display));
	const body = (
		<>
			<TriangleAlert aria-hidden="true" className={cn("size-4 shrink-0", accent)} />
			<span className="flex min-w-0 flex-1 items-baseline gap-1.5">
				<span className={cn("shrink-0 font-semibold", accent)}>
					{t(AGENT_STATUS_MARK[display].labelKey)}
				</span>
				<Quote message={reported} emphasis />
			</span>
			{canOpenWork && (
				<span
					aria-hidden="true"
					className="ml-auto inline-flex shrink-0 items-center gap-0.5 rounded-md border border-status-warn/40 bg-status-warn/15 px-2 py-0.5 text-[11px] font-medium text-status-warn transition-colors group-hover/agent-wait:bg-status-warn/25"
				>
					{t("work.conversation.showWork")}
					<ChevronRight className="size-3.5" />
				</span>
			)}
		</>
	);
	return (
		<div data-slot="team-agent-now" className="shrink-0 px-2.5 pt-1 pb-1.5 @2xl/chat:px-4">
			{canOpenWork && openWork ? (
				<button
					type="button"
					data-tone={tone}
					aria-label={t("work.conversation.showWork")}
					className={cn(WAIT_BAR, WAIT_TONE.attention, WAIT_BUTTON)}
					onClick={() => openWork(display)}
				>
					{body}
				</button>
			) : (
				<div role="status" data-tone={tone} className={cn(WAIT_BAR, WAIT_TONE[tone])}>
					{body}
				</div>
			)}
		</div>
	);
}

export function TeamAgentNow({
	listed,
	sideOpen = false,
}: {
	listed: TeamListedConversation;
	/** When true, the side pane already shows live work so the conversation
	 * keeps its compact status line instead of duplicating interim findings. */
	sideOpen?: boolean;
}) {
	const { snapshot } = useTeamChannels();
	const partner = dmPartner(snapshot, listed.conversation);
	const messages = snapshot.messages.get(listed.key);
	const stretchSinceMs = unansweredStretchSinceMs(messages, snapshot.viewer);
	const now = useAgentNow(partner, stretchSinceMs ?? unansweredSinceMs(messages, snapshot.viewer));
	const worked = useWorkedFor(now?.kind === "responding" ? now.sinceMs : undefined);
	const progress = snapshot.progress?.get(listed.key);
	const liveActivityAtMs = useVerifiedAgentActivityAt(partner);
	const nowMs = useQuietProgressNowMs(
		!sideOpen && now?.kind === "responding" && stretchSinceMs !== undefined,
	);
	const quiet = quietProgressDetail({
		now,
		sideOpen,
		progress,
		stretchSinceMs,
		liveActivityAtMs,
		nowMs,
	});
	// One of this app's agents whose session ended: Resume, right above the
	// box (#3407).
	const ended = now?.kind === "away" && now.display === "exited" && partner?.kind === "agent" ? partner.agentId : undefined;
	const app = useIndexedAgent(ended ?? "");
	const { resume, resuming } = useWorkResume(app);
	const needs = useNeedsPerson();
	if (now === undefined) return null;
	if (now.kind === "waits") return <AgentWaitBar display={now.display} reported={now.reported} />;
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
							{quiet?.kind === "finding" ? (
								<>
									<Dot />
									<span
										data-slot="work-quiet-progress"
										title={quiet.text}
										className="min-w-0 truncate text-muted-foreground"
									>
										{quiet.text}
									</span>
								</>
							) : quiet?.kind === "step" ? (
								<>
									<Dot />
									<Quote message={quiet.text} />
								</>
							) : quiet?.kind === "activity" ? (
								<>
									<Dot />
									<span
										data-slot="work-quiet-progress"
										className="min-w-0 truncate text-muted-foreground"
									>
										{t("work.backgroundWork.activeAgo", {
											age: formatRelativeAge(quiet.atMs, quiet.nowMs),
										})}
									</span>
								</>
							) : (
								now.reported && (
									<>
										<Dot />
										<Quote message={now.reported} />
									</>
								)
							)}
						</div>
					) : (
						<div className={LINE}>{said}</div>
					)}
				</div>
			</div>
		</div>
	);
}
