import { X } from "lucide-react";
import { useMemo } from "react";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import { AgentSessionRehostPublication } from "@/components/workspace/useAgentSessionWindowRehost";
import {
	useAgentUpdateNotNow,
	useAgentUpdateRun,
	useAgentUpdateSources,
	useAgentHostBuildReads,
	useAutomaticAgentUpdate,
	useOlderAgents,
	useServerName,
} from "@/components/agents/useAgentUpdate";
import { ServerSentence, WholeName } from "@/components/agents/AgentUpdateServers";
import { CornerNotice } from "@/components/common/CornerNotice";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import {
	type AgentUpdateCandidate,
	automaticAgentUpdateStage,
	oneRelease,
} from "@/lib/agents/agentUpdate";
import { offersNewerThan } from "@/lib/agents/agentUpdateNotNow";
import {
	answerAgentUpdateCard,
	agentUpdateRowInHand,
	hideAgentUpdateProgress,
	isAgentUpdateRunning,
	openAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { agentUpdateStatusText } from "@/lib/agents/agentUpdateText";
import { t, tAround } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { Agent } from "@/types";

/** The main window reads Host releases, runs automatic updates and answers
 * large windows for agents with an offer or a row, including a restart.
 * Work resolves the same panes from mounted Spaces and saved layouts. */
export function AgentUpdateAutomatic() {
	useAgentHostBuildReads();
	const older = useOlderAgents();
	useAutomaticAgentUpdate(older);
	const agents = useAgentUpdateSources(older);
	return agents.length ? <AgentUpdateSources agents={agents} /> : null;
}

function AgentUpdateSources({ agents }: { agents: Agent[] }) {
	const ids = useMemo(() => agents.map((agent) => agent.id), [agents]);
	const targets = useAgentRevealTargets(ids);
	return agents.map((agent) => {
		const target = targets.get(agent.id);
		return target?.kind === "pane" ? (
			<AgentSessionRehostPublication
				key={agent.id}
				agent={agent}
				paneId={target.panelId}
			/>
		) : null;
	});
}

/** The card the corner shows: while the run updates agents by itself, how
 * far it is, and how many it left to the person once only those are left;
 * otherwise the offer to update the agents that run an older Dure; or, when
 * the dialog is closed while an update run is still working or waiting in the
 * background, a compact progress indicator that reopens the dialog. Either
 * card stays away once answered in this session, and the offer also once "Not
 * now" was said for what it offered, until an agent can go to a newer
 * release on its backend than "Not now" saw there. A run that updated every
 * agent by itself shows no card.
 * `version` is the one release its agents go to; null when there are more. */
export type AgentUpdateCard =
	| {
			kind: "automatic";
			version: string | null;
			line: string;
			/** Agents still on the older release. Empty when only a resumed
			 * terminal waits for the person, null while the run goes on. */
			left: readonly AgentUpdateCandidate[] | null;
	  }
	| {
			kind: "offer";
			version: string | null;
			/** The agents offered, which "Not now" is said for. */
			offered: readonly AgentUpdateCandidate[];
			count: number;
			/** The server of the one agent offered, when it runs on one. */
			server?: string;
	  }
	| {
			kind: "progress";
			version: string | null;
			line: string;
			/** The agent the background run stopped at; null while it goes on. */
			stoppedAt: string | null;
			/** The run moves on by itself: it neither stopped nor waits only for
			 * the person. */
			goesOn: boolean;
	  };

export function useAgentUpdateCard(): AgentUpdateCard | null {
	const run = useAgentUpdateRun();
	const older = useOlderAgents();
	const [notNow] = useAgentUpdateNotNow();
	// Agents the run doesn't have: one a pane handed over is not asked about.
	const outside = older.filter(
		(candidate) => !agentUpdateRowInHand(candidate.agentId, run),
	);
	const server = useServerName(
		outside.length === 1 ? outside[0]?.hostId : undefined,
	);
	const running = isAgentUpdateRunning(run);
	if (run.automatic) {
		const states = run.rows.map((row) => row.state);
		const stage = automaticAgentUpdateStage(states);
		if (!run.cardAnswered && stage !== "done") {
			return {
				kind: "automatic",
				version: oneRelease(run.rows),
				line: agentUpdateStatusText(run, running, []),
				left:
					stage === "left"
						? run.rows.filter((row) => row.state.kind !== "updated")
						: null,
			};
		}
	} else if (
		outside.length > 0 &&
		!run.cardAnswered &&
		offersNewerThan(outside, notNow)
	) {
		return {
			kind: "offer",
			version: oneRelease(outside),
			offered: outside,
			count: outside.length,
			...(server === undefined ? {} : { server }),
		};
	}
	if (
		!run.dialogOpen &&
		!run.progressHidden &&
		run.rows.length > 0 &&
		running
	) {
		const at = run.rows.find((row) => row.agentId === run.stoppedAt);
		const stoppedAt = at?.state.kind === "start_failed" ? at.name : null;
		return {
			kind: "progress",
			version: oneRelease(run.rows),
			line: agentUpdateStatusText(run, true, []),
			stoppedAt,
			goesOn:
				stoppedAt === null &&
				automaticAgentUpdateStage(run.rows.map((row) => row.state)) === "going",
		};
	}
	return null;
}

/** What the offer says of its agents: the release they go to, and the
 * server of the one agent that runs on one. */
function offerBody(card: Extract<AgentUpdateCard, { kind: "offer" }>) {
	if (card.version === null) return t("agents.update.cardBodyReleases");
	if (card.count > 1)
		return t("agents.update.cardBodyMany", { version: card.version });
	return card.server === undefined ? (
		t("agents.update.cardBodyOne", { version: card.version })
	) : (
		<ServerSentence
			messageKey="agents.update.cardBodyOneServer"
			server={card.server}
			vars={{ version: card.version }}
		/>
	);
}

/** Says on a Mac that macOS may stop those of `agents`, a card's, that run on
 * it directly (not under Dure's session starter) from reaching other computers
 * on the local network until they restart: macOS goes by the app process that
 * started them, which the update ended, and may not ask (#4060). */
function LocalNetworkLine({
	agents,
}: {
	agents: readonly AgentUpdateCandidate[];
}) {
	if (!isMacPlatform()) return null;
	const affected = agents.filter(
		(agent) =>
			agent.hostId === undefined &&
			agent.hostLaunchMode !== "launchd_starter",
	);
	if (affected.length === 0) return null;
	return (
		<p className="mt-2 text-sm text-muted-foreground">
			{t(
				agents.length === 1
					? "agents.update.cardLocalNetworkOne"
					: "agents.update.cardLocalNetworkMany",
			)}
		</p>
	);
}

/** After an update, the agents that were running keep the build they started
 * with (#2694). This card says so in the main window's notice corner, after
 * the app's own update, and opens the list; "Not now" keeps it away until an
 * agent can go to a newer release. */
export function AgentUpdateNotice({ hidden = false }: { hidden?: boolean }) {
	const card = useAgentUpdateCard();
	const [, answerNotNow] = useAgentUpdateNotNow();
	if (hidden || card === null) return null;
	if (card.kind === "automatic") {
		return (
			<AutomaticAgentUpdateCard
				title={
					card.left === null
						? card.version === null
							? t("agents.update.autoCardTitleReleases")
							: t("agents.update.autoCardTitle", { version: card.version })
						: card.left.length === 0
							? t("agents.update.title")
							: card.left.length === 1
								? t("agents.update.cardTitleOne")
								: t("agents.update.cardTitleMany", { count: card.left.length })
				}
				line={card.line}
				left={card.left ?? []}
			/>
		);
	}
	if (card.kind === "progress") {
		return (
			<AgentUpdateProgressBar
				title={
					card.version === null
						? t("agents.update.autoCardTitleReleases")
						: t("agents.update.autoCardTitle", { version: card.version })
				}
				line={card.line}
				stoppedAt={card.stoppedAt}
				goesOn={card.goesOn}
			/>
		);
	}
	return (
		<CornerNotice>
			<section
				aria-labelledby="agent-update-title"
				className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
			>
				<h2 id="agent-update-title" className="text-base font-semibold">
					{card.count === 1
						? t("agents.update.cardTitleOne")
						: t("agents.update.cardTitleMany", { count: card.count })}
				</h2>
				<p className="mt-3 text-sm text-muted-foreground">{offerBody(card)}</p>
				<LocalNetworkLine agents={card.offered} />
				<div className="mt-4 flex flex-wrap items-center gap-2">
					<Button type="button" size="sm" onClick={openAgentUpdate}>
						{t("agents.update.open")}
					</Button>
					<Button
						type="button"
						size="sm"
						variant="outline"
						onClick={() => {
							answerAgentUpdateCard();
							answerNotNow(card.offered);
						}}
					>
						{t("agents.update.notNow")}
					</Button>
				</div>
			</section>
		</CornerNotice>
	);
}

/** The sentence of an update that stopped at the agent `name`. */
function StoppedLine({ name }: { name: string }) {
	const [before, after] = tAround("agents.update.stoppedLine", "name");
	return (
		<>
			{before}
			<WholeName name={name} />
			{after}
		</>
	);
}

/** Compact bottom-right indicator while an update run continues in the
 * background after its dialog was closed. Clicking it reopens Update agents;
 * its × hides only the indicator, and its hint says so while the run goes
 * on. What it says wraps: a state is never cut short. */
function AgentUpdateProgressBar({
	title,
	line,
	stoppedAt,
	goesOn,
}: {
	title: string;
	line: string;
	stoppedAt: string | null;
	goesOn: boolean;
}) {
	const stopped = stoppedAt !== null;
	const hint = goesOn ? t("agents.update.goesOn") : undefined;
	return (
		<CornerNotice className="w-[min(22rem,calc(100vw-2.5rem))]">
			<section
				aria-label={title}
				className={`pointer-events-auto flex items-start gap-2 px-3 py-2.5 text-foreground ${FLOATING_CARD}`}
			>
				<button
					type="button"
					onClick={openAgentUpdate}
					className="flex min-w-0 flex-1 items-start gap-2.5 rounded-md px-1 py-0.5 text-start outline-none transition-colors hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring"
				>
					<span
						aria-hidden="true"
						className={cn(
							"mt-1 h-2 w-2 shrink-0 rounded-full",
							stopped ? "bg-destructive" : "bg-primary animate-pulse",
						)}
					/>
					<span className="min-w-0 flex-1">
						<span className="line-clamp-3 text-xs font-medium text-foreground">
							{title}
						</span>
						<span
							role="status"
							className={cn(
								"line-clamp-3 text-xs",
								stopped ? "text-destructive" : "text-muted-foreground",
							)}
						>
							{stoppedAt === null ? line : <StoppedLine name={stoppedAt} />}
						</span>
					</span>
				</button>
				<Tooltip>
					<TooltipTrigger asChild>
						<Button
							type="button"
							size="icon-xs"
							variant="ghost"
							aria-label={t("agents.update.hideProgress")}
							onClick={hideAgentUpdateProgress}
						>
							<X className="h-3.5 w-3.5" />
						</Button>
					</TooltipTrigger>
					{/* The button has the name already: a screen reader gets only
					 * what the hint adds to it. */}
					<TooltipContent
						description={hint}
						aria-label={hint}
						collisionPadding={8}
					>
						{t("agents.update.hideProgress")}
					</TooltipContent>
				</Tooltip>
			</section>
		</CornerNotice>
	);
}

/** While the run updates agents by itself, and once it left some to the
 * person: how far it is, with the list behind Show. Answered, it stays away
 * for the session. */
function AutomaticAgentUpdateCard({
	title,
	line,
	left,
}: {
	title: string;
	line: string;
	left: readonly AgentUpdateCandidate[];
}) {
	return (
		<CornerNotice>
			<section
				aria-labelledby="agent-update-title"
				className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
			>
				<h2 id="agent-update-title" className="text-base font-semibold">
					{title}
				</h2>
				<p role="status" className="mt-3 text-sm text-muted-foreground">
					{line}
				</p>
				<LocalNetworkLine agents={left} />
				<div className="mt-4 flex flex-wrap items-center gap-2">
					<Button type="button" size="sm" onClick={openAgentUpdate}>
						{t("agents.update.show")}
					</Button>
					<Button
						type="button"
						size="sm"
						variant="outline"
						onClick={answerAgentUpdateCard}
					>
						{t("common.close")}
					</Button>
				</div>
			</section>
		</CornerNotice>
	);
}
