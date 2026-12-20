import {
	useAgentUpdateNotNow,
	useAgentUpdateRun,
	useAgentHostBuildReads,
	useAutomaticAgentUpdate,
	useOlderAgents,
	useServerName,
} from "@/components/agents/useAgentUpdate";
import { ServerSentence } from "@/components/agents/AgentUpdateServers";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	agentUpdateCounts,
	automaticAgentUpdateStage,
	oneRelease,
} from "@/lib/agents/agentUpdate";
import {
	answerAgentUpdateCard,
	agentUpdateRowInHand,
	isAgentUpdateRunning,
	openAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { agentUpdateStatusText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";
import { isNewerVersion } from "@/lib/updates/version";

/** In the main window: the reads of which Dure each agent's Host runs, and
 * "Update agents after each update". It shows nothing. */
export function AgentUpdateAutomatic() {
	useAgentHostBuildReads();
	useAutomaticAgentUpdate();
	return null;
}

/** The card the corner shows: while the run updates agents by itself, how
 * far it is, and how many it left to the person once only those are left;
 * otherwise the offer to update the agents that run an older Dure. Either
 * stays away once answered in this session, and the offer also once "Not
 * now" was said for the newest release it offered, until an agent can go to
 * a newer one. A run that updated every agent by itself shows no card.
 * `version` is the one release its agents go to; null when there are more. */
export type AgentUpdateCard =
	| {
			kind: "automatic";
			version: string | null;
			line: string;
			/** How many agents the run left to the person, once only those are
			 * left; null while it goes on. */
			left: number | null;
	  }
	| {
			kind: "offer";
			version: string | null;
			/** The newest release offered, which "Not now" is said for. */
			newest: string;
			count: number;
			/** The server of the one agent offered, when it runs on one. */
			server?: string;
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
	if (run.automatic) {
		const states = run.rows.map((row) => row.state);
		const stage = automaticAgentUpdateStage(states);
		if (run.cardAnswered || stage === "done") return null;
		const counts = agentUpdateCounts(states);
		// Nothing is left unchecked while the run goes on: the line is text.
		const status = agentUpdateStatusText(
			run,
			isAgentUpdateRunning(run),
			[],
			[],
		);
		return {
			kind: "automatic",
			version: oneRelease(run.rows),
			line: "text" in status ? status.text : "",
			left: stage === "left" ? counts.total - counts.updated : null,
		};
	}
	const newest = outside.reduce<string | null>(
		(found, candidate) =>
			found === null || isNewerVersion(candidate.toVersion, found)
				? candidate.toVersion
				: found,
		null,
	);
	if (
		newest === null ||
		run.cardAnswered ||
		(notNow !== undefined && !isNewerVersion(newest, notNow))
	) {
		return null;
	}
	return {
		kind: "offer",
		version: oneRelease(outside),
		newest,
		count: outside.length,
		...(server === undefined ? {} : { server }),
	};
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

/** After an update, the agents that were running keep the build they started
 * with (#2694). This card says so in the main window's notice corner, after
 * the app's own update and Restore all, and opens the list; "Not now" keeps
 * it away until the next version. */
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
						: card.left === 1
							? t("agents.update.cardTitleOne")
							: t("agents.update.cardTitleMany", { count: card.left })
				}
				line={card.line}
			/>
		);
	}
	return (
		<div className="fixed right-5 bottom-5 z-[100] w-[min(24rem,calc(100vw-2.5rem))]">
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
							answerNotNow(card.newest);
						}}
					>
						{t("agents.update.notNow")}
					</Button>
				</div>
			</section>
		</div>
	);
}

/** While the run updates agents by itself, and once it left some to the
 * person: how far it is, with the list behind Show. Answered, it stays away
 * for the session. */
function AutomaticAgentUpdateCard({
	title,
	line,
}: {
	title: string;
	line: string;
}) {
	return (
		<div className="fixed right-5 bottom-5 z-[100] w-[min(24rem,calc(100vw-2.5rem))]">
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
		</div>
	);
}
