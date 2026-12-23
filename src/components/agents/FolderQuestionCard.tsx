import { FolderKey } from "lucide-react";
import { useId, useState } from "react";
import { useFolderQuestionNames } from "@/components/agents/useFolderQuestionNames";
import { FilePath } from "@/components/common/FilePath";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { answerFolderQuestion, type FolderAnswerOutcome } from "@/lib/agents/folderQuestions";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { t } from "@/lib/i18n";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast, showToast } from "@/lib/toast";
import { visiblePath } from "@/lib/ui/visibleText";

/** What each provider's trust covers, as its own record has it. */
const EFFECTS: Record<string, string> = {
	antigravity: "agents.folderTrust.effectAntigravity",
	claude: "agents.folderTrust.effectClaude",
	codex: "agents.folderTrust.effectCodex",
};

/** What to add for the person's own login, where accounts take their trust from it. */
const OWN_LOGIN_EFFECTS: Record<string, string> = {
	codex: "agents.folderTrust.effectCodexOwnLogin",
};

function trustEffect({ provider, account }: FolderQuestion, label: string): string {
	const effect = t(EFFECTS[provider] ?? "agents.folderTrust.effect", { provider: label });
	const ownLogin = account === null ? OWN_LOGIN_EFFECTS[provider] : undefined;
	return ownLogin ? t(ownLogin, { effect }) : effect;
}

/** Long enough to read a whole path. */
export const FOLDER_NOTE_MS = 6_000;

/** The corner card that asks the person whether a provider may trust the
 *  folder a start waits on. It never takes the focus, and Don't trust comes
 *  before Trust, so a key pressed for something else can't trust a folder; nor
 *  can a press that began while the card was new. Mount it anew, by its
 *  operation, for each question. */
function FolderQuestionCard({
	question,
	waiting,
}: {
	question: FolderQuestion;
	/** Every question that waits, this one included. */
	waiting: readonly FolderQuestion[];
}) {
	const [busy, setBusy] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers();
	const titleId = useId();
	const effectId = useId();
	const pausesId = useId();
	const names = useFolderQuestionNames(question);
	const folder = visiblePath(question.folder);
	const agent = question.agentName;
	const schedule = question.schedule?.name;
	const answer = async (trust: boolean) => {
		setBusy(true);
		try {
			const outcome = await answerFolderQuestion(question, trust, waiting);
			if (outcome.kind === "ended") {
				if (!question.accountGone)
					showToast(
						schedule
							? t("agents.folderTrust.schedulePaused", { schedule, folder })
							: t("agents.folderTrust.notStarted", { agent, folder }),
						{ ms: FOLDER_NOTE_MS, path: folder },
					);
			} else followTrust(outcome, { provider: names.provider, folder, agent });
		} catch (error) {
			showErrorToast(t("agents.folderTrust.failed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	return (
		<section
			aria-labelledby={titleId}
			aria-describedby={effectId}
			data-slot="folder-question"
			{...pressHandlers}
			className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
		>
			<div className="flex items-start gap-2.5">
				<FolderKey className="mt-1 size-4 shrink-0 text-muted-foreground" aria-hidden />
				<div className="min-w-0 flex-1">
					<h2 id={titleId} className="text-base font-semibold">
						{question.accountGone
							? t("agents.folderTrust.goneTitle", { agent })
							: t("agents.folderTrust.title", { provider: names.provider })}
					</h2>
					{!question.accountGone && (
						<p className="text-meta break-words text-muted-foreground">
							{names.account
								? t("agents.folderTrust.account", { account: names.account })
								: t("agents.folderTrust.ownLogin")}
						</p>
					)}
				</div>
			</div>
			<p className="mt-3 max-h-40 overflow-y-auto rounded-md bg-muted px-2.5 py-2 text-xs leading-4">
				<FilePath path={folder} className="text-xs leading-4" />
			</p>
			<p className="mt-2 text-meta break-words text-muted-foreground">
				{names.askedBy
					? t("agents.folderTrust.askedBy", { asker: names.askedBy, agent })
					: schedule
						? t("agents.folderTrust.forSchedule", { schedule })
						: t("agents.folderTrust.forAgent", { agent })}
			</p>
			<p id={effectId} className="mt-3 text-sm text-muted-foreground">
				{question.accountGone
					? t("agents.folderTrust.goneEffect")
					: trustEffect(question, names.provider)}
			</p>
			{schedule && !question.accountGone && (
				<p id={pausesId} className="mt-2 text-sm text-muted-foreground">
					{t("agents.folderTrust.pausesSchedule")}
				</p>
			)}
			<div className="mt-4 flex items-center justify-end gap-2">
				{waiting.length > 1 && (
					<p className="mr-auto text-meta text-muted-foreground">
						{t("agents.folderTrust.more", { count: waiting.length - 1 })}
					</p>
				)}
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy}
					aria-describedby={schedule && !question.accountGone ? pausesId : undefined}
					onClick={(click) => {
						if (answers(click)) void answer(false);
					}}
				>
					{t(question.accountGone ? "agents.folderTrust.endStart" : "agents.folderTrust.dontTrust")}
				</Button>
				{!question.accountGone && (
					<Button
						type="button"
						size="sm"
						disabled={busy}
						onClick={(click) => {
							if (answers(click)) void answer(true);
						}}
					>
						{t("agents.folderTrust.trust")}
					</Button>
				)}
			</div>
		</section>
	);
}

/** After Trust, here or on a phone: says why the start didn't go on, or lists
 *  the Agents that started. */
export function followTrust(
	outcome: Exclude<FolderAnswerOutcome, { kind: "ended" }>,
	{ provider, folder, agent }: { provider: string; folder: string; agent: string },
): void {
	if (outcome.kind === "still_untrusted")
		showErrorToast(t("agents.folderTrust.stillUntrusted", { provider, folder }));
	else if (outcome.kind === "failed")
		showErrorToast(t("agents.folderTrust.startFailed", { agent }));
	else for (const agentId of outcome.agentIds) listStarted(agentId);
}

/** Gives an Agent that started late its row: whoever asked for it, such as
 *  `dure run`, is no longer there to. */
function listStarted(agentId: string): void {
	listUnlistedAgent(agentId, {
		work: { profile: "local", current: () => true, startedHere: () => true },
	}).catch((error) => console.error("[folder questions]", agentId, error));
}

/** The corner's card for the oldest question, one at a time. `hidden` keeps
 *  the corner for a modal or a card that outranks it; the card is mounted
 *  again when it comes back, or when its start asks about another folder, and
 *  holds again. */
export function FolderQuestionCorner({
	waiting,
	hidden,
}: {
	waiting: readonly FolderQuestion[];
	hidden: boolean;
}) {
	const first = waiting[0];
	if (hidden || !first) return null;
	return (
		<div className="fixed right-5 bottom-5 z-[100] w-[min(24rem,calc(100vw-2.5rem))]">
			<FolderQuestionCard key={`${first.operationId} ${first.folder}`} question={first} waiting={waiting} />
		</div>
	);
}
