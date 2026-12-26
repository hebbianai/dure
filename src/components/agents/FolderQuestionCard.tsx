import { FolderKey } from "lucide-react";
import { Fragment, useCallback, useId, useState } from "react";
import { createPortal } from "react-dom";
import { create } from "zustand";
import { useFolderQuestionNames } from "@/components/agents/useFolderQuestionNames";
import { CornerNotice } from "@/components/common/CornerNotice";
import { FilePath } from "@/components/common/FilePath";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	answerFolderQuestion,
	type FolderTrustOutcome,
	trustPlace,
} from "@/lib/agents/folderQuestions";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { t } from "@/lib/i18n";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { refusalDetails, unpinnedServerLine } from "@/lib/settings/serverPhones";
import { showErrorToast, showToast } from "@/lib/toast";
import { visiblePath } from "@/lib/ui/visibleText";
import { cn } from "@/lib/utils";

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

function trustEffect(
	{ provider, account }: FolderQuestion,
	{ provider: label, server }: { provider: string; server?: string },
): string {
	const where = trustPlace(server);
	const effect = t(EFFECTS[provider] ?? "agents.folderTrust.effect", { provider: label, where });
	const ownLogin = account === null ? OWN_LOGIN_EFFECTS[provider] : undefined;
	return ownLogin ? t(ownLogin, { effect, where }) : effect;
}

/** Long enough to read a whole path. */
export const FOLDER_NOTE_MS = 6_000;

/** The corner card that asks the person whether a provider may trust the
 *  folder a start waits on. It never takes the focus, and Don't trust comes
 *  before Trust, so a key pressed for something else can't trust a folder; nor
 *  can a press that began while the card was new. Mount it anew, by its
 *  operation, for each question.
 *
 *  A server can go by the Dure app on another computer. The card then says so and
 *  offers to replace it, as a question of its own under the same guards. */
function FolderQuestionCard({
	question,
	waiting,
}: {
	question: FolderQuestion;
	/** Every question that waits, this one included. */
	waiting: readonly FolderQuestion[];
}) {
	const [busy, setBusy] = useState(false);
	const [taken, setTaken] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers(undefined, taken);
	const titleId = useId();
	const effectId = useId();
	const pausesId = useId();
	const names = useFolderQuestionNames(question);
	const folder = visiblePath(question.folder);
	const agent = question.agentName;
	const schedule = question.schedule?.name;
	const answer = async (trust: boolean, replace = false) => {
		setBusy(true);
		try {
			const outcome = await answerFolderQuestion(question, trust, waiting, replace);
			setTaken(outcome.kind === "other_app");
			if (outcome.kind === "ended") {
				if (!question.accountGone)
					showToast(
						schedule
							? t("agents.folderTrust.schedulePaused", { schedule, folder })
							: t("agents.folderTrust.notStarted", { agent, folder }),
						{ ms: FOLDER_NOTE_MS, path: folder },
					);
			} else if (outcome.kind === "folder_changed")
				showErrorToast(t("agents.folderTrust.folderChanged"));
			else if (outcome.kind !== "other_app")
				followTrust(outcome, { provider: names.provider, folder, agent, profile: question.server });
		} catch (error) {
			// Replaced or not by now, the next Trust says.
			setTaken(false);
			showErrorToast(
				(names.server && unpinnedServerLine(error, names.server)) ||
					t("agents.folderTrust.failed", { error: refusalDetails(error) }),
			);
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
						{question.accountGone ? (
							t("agents.folderTrust.goneTitle", { agent })
						) : names.server ? (
							<KeepWhole
								text={t("agents.folderTrust.titleOnServer", {
									provider: names.provider,
									server: names.server,
								})}
								name={names.server}
							/>
						) : (
							t("agents.folderTrust.title", { provider: names.provider })
						)}
					</h2>
					{question.accountGone && names.server && (
						<p className="text-meta break-words text-muted-foreground">
							<KeepWhole text={names.server} name={names.server} />
						</p>
					)}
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
			<p
				id={effectId}
				className={cn("mt-3 text-sm", taken ? "text-status-warn" : "text-muted-foreground")}
			>
				{question.accountGone ? (
					t("agents.folderTrust.goneEffect")
				) : (
					<KeepWhole
						text={
							taken && names.server
								? t("settings.mobile.answers.otherAppReplace", { server: names.server })
								: trustEffect(question, names)
						}
						name={names.server}
					/>
				)}
			</p>
			{schedule && !question.accountGone && !taken && (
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
				{/* New buttons for the new question: neither starts out with the focus. */}
				{taken ? (
					<Fragment key="replace">
						<Button
							type="button"
							size="sm"
							variant="outline"
							disabled={busy}
							onClick={(click) => {
								if (answers(click)) setTaken(false);
							}}
						>
							{t("common.cancel")}
						</Button>
						<Button
							type="button"
							size="sm"
							variant="outline"
							disabled={busy}
							onClick={(click) => {
								if (answers(click)) void answer(true, true);
							}}
						>
							{t("agents.folderTrust.replace")}
						</Button>
					</Fragment>
				) : (
					<Fragment key="answer">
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
							{t(
								question.accountGone
									? "agents.folderTrust.endStart"
									: "agents.folderTrust.dontTrust",
							)}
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
					</Fragment>
				)}
			</div>
		</section>
	);
}

/** After Trust, here or on a phone: says why the start didn't go on, or lists
 *  the Agents that started. */
export function followTrust(
	outcome: FolderTrustOutcome,
	{
		provider,
		folder,
		agent,
		profile = "local",
	}: { provider: string; folder: string; agent: string; profile?: string },
): void {
	if (outcome.kind === "still_untrusted")
		showErrorToast(t("agents.folderTrust.stillUntrusted", { provider, folder }));
	else if (outcome.kind === "failed")
		showErrorToast(t("agents.folderTrust.startFailed", { agent }));
	else for (const agentId of outcome.agentIds) listStarted(agentId, profile);
}

/** Gives an Agent that started late its row: whoever asked for it, such as
 *  `dure run`, is no longer there to. */
function listStarted(agentId: string, profile: string): void {
	listUnlistedAgent(agentId, {
		work: { profile, current: () => true, startedHere: () => true },
	}).catch((error) => console.error("[folder questions]", agentId, error));
}

/** Where the main area shows the agent it has selected, whose start waits. */
const useQuestionPlace = create<{ place?: { profile: string; agentId: string; element: HTMLElement } }>()(() => ({}));

/** The question of the start of this agent stands here instead of in the
 *  corner while this is shown (#4086). Only the corner asks and answers. */
export function FolderQuestionPlace({ profile, agentId }: { profile: string; agentId: string }) {
	const ref = useCallback(
		(element: HTMLElement | null) => {
			if (!element) return;
			useQuestionPlace.setState({ place: { profile, agentId, element } });
			return () => {
				if (useQuestionPlace.getState().place?.element === element) useQuestionPlace.setState({ place: undefined });
			};
		},
		[profile, agentId],
	);
	return <div ref={ref} />;
}

/** The corner's card for the oldest question, one at a time. `hidden` keeps
 *  the corner for a modal or a card that outranks it; the card is mounted
 *  again when it comes back, or when its start asks about another folder, and
 *  holds again. A question whose agent is open in the main area is asked there. */
export function FolderQuestionCorner({
	waiting,
	hidden,
}: {
	waiting: readonly FolderQuestion[];
	hidden: boolean;
}) {
	const { place } = useQuestionPlace();
	const placed =
		place && waiting.find(({ server, agentId }) => agentId === place.agentId && (server ?? "local") === place.profile);
	const first = waiting.find((question) => question !== placed);
	const card = (question: FolderQuestion) => (
		<FolderQuestionCard
			key={`${question.server ?? ""} ${question.operationId} ${question.folder}`}
			question={question}
			waiting={waiting}
		/>
	);
	return (
		<>
			{placed && createPortal(card(placed), place.element)}
			{first && !hidden && <CornerNotice>{card(first)}</CornerNotice>}
		</>
	);
}
