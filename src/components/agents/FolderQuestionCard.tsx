import { FolderKey } from "lucide-react";
import { Fragment, useCallback, useId, useState } from "react";
import { createPortal } from "react-dom";
import { create } from "zustand";
import { useFolderQuestionNames, useServerName } from "@/components/agents/useFolderQuestionNames";
import { CornerNotice } from "@/components/common/CornerNotice";
import { FilePath } from "@/components/common/FilePath";
import { KeepWhole } from "@/components/common/KeepWhole";
import { ConfirmServerButton, ServerIdExplanation, useServerIds } from "@/components/common/ServerIds";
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
import { backendIdNotice } from "@/lib/ipc/serverIds";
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

/** How far the answer to one question is: it is on its way, or the server went
 *  by another computer's app. Kept outside the card, which is mounted anew
 *  when it moves between the corner and the main area. */
type AnswerProgress = { busy: boolean; taken: boolean };
const UNANSWERED: AnswerProgress = { busy: false, taken: false };

/** The person's own login, as the list of trusted folders names it. */
const OWN_LOGINS: Record<string, string> = {
	codex: "settings.trustedFolders.codexOwnLogin",
};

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
	progress: { busy, taken },
	onProgress,
}: {
	question: FolderQuestion;
	/** Every question that waits, this one included. */
	waiting: readonly FolderQuestion[];
	progress: AnswerProgress;
	onProgress: (next: Partial<AnswerProgress>) => void;
}) {
	const setBusy = (busy: boolean) => onProgress({ busy });
	const setTaken = (taken: boolean) => onProgress({ taken });
	const server = question.accountGone ? undefined : question.server;
	const { notices, readAgain } = useServerIds(server, !!server);
	const notice = backendIdNotice(notices, server);
	const other = useServerName(notice?.sharedWith ?? undefined);
	const { answers, pressHandlers } = useHeldAnswers(undefined, [taken, notice]);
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
							: question.moves
								? t("agents.folderTrust.notMoved", { agent, provider: names.provider, folder })
								: t("agents.folderTrust.notStarted", { agent, folder }),
						{ ms: FOLDER_NOTE_MS, path: folder },
					);
			} else if (outcome.kind === "folder_changed")
				showErrorToast(t("agents.folderTrust.folderChanged"));
			else if (outcome.kind !== "other_app")
				followTrust(outcome, {
					provider: names.provider,
					folder,
					agent,
					moves: question.moves,
					profile: question.server,
				});
		} catch (error) {
			// Replaced or not by now, the next Trust says.
			setTaken(false);
			const hint = names.server && unpinnedServerLine(error, names.server);
			// The first attempt can be the one that records the server's ID.
			if (hint && backendIdNotice(await readAgain(), server)) return;
			showErrorToast(hint || t("agents.folderTrust.failed", { error: refusalDetails(error) }));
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
								: t(OWN_LOGINS[question.provider] ?? "agents.folderTrust.ownLogin")}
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
						: question.moves
							? t("agents.folderTrust.forMove", { agent, provider: names.provider })
							: t("agents.folderTrust.forAgent", { agent })}
			</p>
			<p
				id={effectId}
				className={cn("mt-3 text-sm", taken || notice ? "text-status-warn" : "text-muted-foreground")}
			>
				{question.accountGone ? (
					t("agents.folderTrust.goneEffect")
				) : notice ? (
					<ServerIdExplanation
						notice={notice}
						other={other}
						first={names.server && (
							<KeepWhole
								text={t("agents.folderTrust.confirmServer", { server: names.server })}
								name={names.server}
							/>
						)}
					/>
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
				{taken && !notice ? (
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
						{notice && names.server ? (
							<ConfirmServerButton
								variant="default"
								notice={notice}
								server={names.server}
								answers={answers}
								disabled={busy}
								onAnswered={readAgain}
							/>
						) : !question.accountGone && (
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
		moves,
		profile = "local",
	}: { provider: string; folder: string; agent: string; moves?: boolean; profile?: string },
): void {
	if (outcome.kind === "still_untrusted")
		showErrorToast(
			t(moves ? "agents.folderTrust.moveStillWaits" : "agents.folderTrust.stillUntrusted", { provider, folder }),
		);
	else if (outcome.kind === "failed")
		showErrorToast(
			moves
				? t("agents.folderTrust.moveFailed", { agent, provider })
				: t("agents.folderTrust.startFailed", { agent }),
		);
	else for (const agentId of outcome.agentIds) listStarted(agentId, profile);
}

/** Gives an Agent that started late its row: whoever asked for it, such as
 *  `dure run`, is no longer there to. */
function listStarted(agentId: string, profile: string): void {
	listUnlistedAgent(agentId, {
		work: { profile, current: () => true, startedHere: () => true },
	}).catch((error) => console.error("[folder questions]", agentId, error));
}

const placeKey = (profile: string, agentId: string) => `${profile}\n${agentId}`;

/** Where the main area shows agents whose start waits; it can show several. */
const useQuestionPlaces = create<{ places: ReadonlyMap<string, HTMLElement> }>()(() => ({ places: new Map() }));

/** The question of the start of this agent stands here instead of in the
 *  corner while this is shown (#4086). Only the corner asks and answers. */
export function FolderQuestionPlace({ profile, agentId }: { profile: string; agentId: string }) {
	const ref = useCallback(
		(element: HTMLElement | null) => {
			if (!element) return;
			const key = placeKey(profile, agentId);
			const change = (edit: (places: Map<string, HTMLElement>) => void) =>
				useQuestionPlaces.setState(({ places }) => {
					const next = new Map(places);
					edit(next);
					return { places: next };
				});
			change((places) => places.set(key, element));
			return () => change((places) => places.get(key) === element && places.delete(key));
		},
		[profile, agentId],
	);
	return <div ref={ref} />;
}

/** The corner's card for the oldest question, one at a time. `hidden` keeps
 *  the corner for a modal or a card that outranks it; the card is mounted
 *  again when it comes back, or when its start asks about another folder, and
 *  holds again. Questions whose agents are open in the main area are asked there. */
export function FolderQuestionCorner({
	waiting,
	hidden,
}: {
	waiting: readonly FolderQuestion[];
	hidden: boolean;
}) {
	const { places } = useQuestionPlaces();
	const [answers, setAnswers] = useState<Readonly<Record<string, AnswerProgress>>>({});
	const placeOf = ({ server, agentId }: FolderQuestion) =>
		agentId ? places.get(placeKey(server ?? "local", agentId)) : undefined;
	const first = waiting.find((question) => !placeOf(question));
	const card = (question: FolderQuestion) => {
		const key = `${question.server ?? ""} ${question.operationId} ${question.folder}`;
		return (
			<FolderQuestionCard
				key={key}
				question={question}
				waiting={waiting}
				progress={answers[key] ?? UNANSWERED}
				onProgress={(next) =>
					setAnswers(({ [key]: before = UNANSWERED, ...others }) => {
						const after = { ...before, ...next };
						return after.busy || after.taken ? { ...others, [key]: after } : others;
					})
				}
			/>
		);
	};
	return (
		<>
			{waiting.map((question) => {
				const place = placeOf(question);
				return place && createPortal(card(question), place, placeKey(question.server ?? "", question.operationId));
			})}
			{first && !hidden && <CornerNotice>{card(first)}</CornerNotice>}
		</>
	);
}
