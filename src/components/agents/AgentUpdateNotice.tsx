import {
	useAgentUpdateNotNow,
	useAgentUpdateRun,
	useAutomaticAgentUpdate,
	useInstalledDureVersion,
	useOlderAgents,
} from "@/components/agents/useAgentUpdate";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	answerAgentUpdateCard,
	agentUpdateRowInHand,
	isAgentUpdateRunning,
	openAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { agentUpdateStatusText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";

/** "Update agents after each update" in the main window: it shows nothing. */
export function AgentUpdateAutomatic() {
	useAutomaticAgentUpdate();
	return null;
}

/** The card the corner shows: while the run updates agents by itself, how
 * far it is; otherwise the offer to update the agents that run an older Dure.
 * Either stays away once answered in this session, and the offer also once
 * "Not now" was said for this version. */
export type AgentUpdateCard =
	| { kind: "automatic"; version: string; line: string }
	| { kind: "offer"; version: string; count: number };

export function useAgentUpdateCard(): AgentUpdateCard | null {
	const run = useAgentUpdateRun();
	const version = useInstalledDureVersion();
	const older = useOlderAgents();
	const [notNow] = useAgentUpdateNotNow();
	if (run.automaticVersion !== null) {
		return run.cardAnswered
			? null
			: {
					kind: "automatic",
					version: run.automaticVersion,
					line: agentUpdateStatusText(
						run,
						isAgentUpdateRunning(run),
						0,
						run.automaticVersion,
					),
				};
	}
	// Agents the run doesn't have: one a pane handed over is not asked about.
	const outside = older.filter(
		(candidate) => !agentUpdateRowInHand(candidate.agentId, run),
	).length;
	if (
		version === null ||
		outside === 0 ||
		run.cardAnswered ||
		notNow === version
	) {
		return null;
	}
	return { kind: "offer", version, count: outside };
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
		return <AutomaticAgentUpdateCard version={card.version} line={card.line} />;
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
				<p className="mt-3 text-sm text-muted-foreground">
					{card.count === 1
						? t("agents.update.cardBodyOne", { version: card.version })
						: t("agents.update.cardBodyMany", { version: card.version })}
				</p>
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
							answerNotNow(card.version);
						}}
					>
						{t("agents.update.notNow")}
					</Button>
				</div>
			</section>
		</div>
	);
}

/** While the run updates agents by itself, and once it is done: how far it
 * is, with the list behind Show. Answered, it stays away for the session. */
function AutomaticAgentUpdateCard({
	version,
	line,
}: {
	version: string;
	line: string;
}) {
	return (
		<div className="fixed right-5 bottom-5 z-[100] w-[min(24rem,calc(100vw-2.5rem))]">
			<section
				aria-labelledby="agent-update-title"
				className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
			>
				<h2 id="agent-update-title" className="text-base font-semibold">
					{t("agents.update.autoCardTitle", { version })}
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
