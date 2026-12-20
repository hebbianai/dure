import {
	useAgentUpdateNotNow,
	useAgentUpdateRun,
	useInstalledDureVersion,
	useOlderAgents,
} from "@/components/agents/useAgentUpdate";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	answerAgentUpdateCard,
	agentUpdateRowInHand,
	openAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";

/** Whether the card has something to say: agents run an older Dure than
 * the installed one, and the person has not answered it in this session or
 * said "Not now" for this version. */
export function useAgentUpdateCard(): {
	version: string;
	count: number;
} | null {
	const run = useAgentUpdateRun();
	const version = useInstalledDureVersion();
	const older = useOlderAgents();
	const [notNow] = useAgentUpdateNotNow();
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
	return { version, count: outside };
}

/** After an update, the agents that were running keep the build they started
 * with (#2694). This card says so in the main window's notice corner, after
 * the app's own update and Restore all, and opens the list; "Not now" keeps
 * it away until the next version. */
export function AgentUpdateNotice({ hidden = false }: { hidden?: boolean }) {
	const card = useAgentUpdateCard();
	const [, answerNotNow] = useAgentUpdateNotNow();
	if (hidden || card === null) return null;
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
