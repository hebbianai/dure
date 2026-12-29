import type { ReactNode } from "react";
import { useSyncExternalStore } from "react";
import { FolderQuestionPlace } from "@/components/agents/FolderQuestionCard";
import { QuickDispatchFailureText } from "@/components/agents/quickDispatch/QuickDispatchFailureText";
import { FailureLine } from "@/components/common/FailureLine";
import { WaitBar } from "@/components/team/WaitBar";
import { Button } from "@/components/ui/button";
import { WholeWords } from "@/components/ui/whole-words";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkStartSignIn } from "@/components/work/WorkStartSignIn";
import { folderAnswersHere } from "@/lib/agents/folderAnswersHere";
import { startStepDetails, startStepSentence } from "@/lib/agents/startStepWords";
import { currentLang, t } from "@/lib/i18n";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { showErrorToast } from "@/lib/toast";
import { startLoginAnswered, useFailedStart, useFailedStarts, useStartWaits } from "@/lib/work/failedStartStore";
import { changeWorkRow } from "@/lib/work/workListActions";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { rowChoices } from "@/lib/work/workSections";

/** Over the box of a conversation whose agent never started (#3532): why, and
 * its recovery actions, or that it waits for the person's answer (#3460). `line`, what the agent does now, stands there otherwise. */
export function WorkFailedStart({ row, name, line }: { row: WorkRow; name: string; line: ReactNode }) {
	const start = useFailedStart(row);
	const signedIn = useFailedStarts((state) => start && startLoginAnswered(start, state.answered.get(row.key)));
	const folderWaits = useStartWaits(row);
	const busy = useFailedStarts((state) => state.busy.has(row.key));
	const confirming = useFailedStarts((state) => state.confirming === row.key);
	// Its Run ended with the person's answer, so removing it only hides its row.
	const removed = useWorkListChoices((choices) => start?.folderDeclined === true && rowChoices(row, choices).hidden);
	const { ask, retry, remove } = useFailedStarts.getState();
	const list = directConversations();
	const { sources } = useSyncExternalStore(list.subscribe, list.getState);
	const profile = row.direct?.source.profile ?? row.child?.profile;
	const answersHere = useBackendCompatibilityStore((state) => folderAnswersHere(profile, state));
	if (folderWaits)
		return (
			<>
				<WaitBar slot="work-start-waits">
					<span className="min-w-0 flex-1">
						<WholeWords text={t(answersHere ? "work.new.folderWaits" : "agents.startFailure.folderWaiting")} />
					</span>
				</WaitBar>
				{row.child && (
					<div className="px-2.5 @2xl/chat:px-4">
						<FolderQuestionPlace profile={row.child.profile} agentId={row.child.agentId} />
					</div>
				)}
			</>
		);
	if (!start || profile === undefined) return line;
	const server = sources.find((each) => each.profile === profile)?.server ?? null;
	const { step } = start;
	const why = signedIn ? (
		<span className="text-muted-foreground">
			<WholeWords text={start.onlyRemove
				? t("work.failedStart.onlyRemove")
				: t("agents.startFailure.signedIn", { retry: t("common.retry") })} />
		</span>
	) : step ? (
		<FailureLine
			text={<QuickDispatchFailureText text={startStepSentence(step, server, t, currentLang())} />}
			details={startStepDetails(step)}
			stacked={row.child !== undefined}
		/>
	) : (
		<span className={start.folderDeclined ? "text-muted-foreground" : "text-status-warn"}>
			{t(
				start.folderDeclined
					? "agents.startFailure.folderNotTrusted"
					: start.onlyRemove
						? "work.failedStart.onlyRemove"
						: "work.failedStart.cutOff",
			)}
		</span>
	);
	const ways = (
		<>
			{start.login && !signedIn && (
				<WorkStartSignIn key={JSON.stringify([row.key, start.operationId, start.authority.revision])}
					start={start} profile={profile} busy={busy} />
			)}
			{!start.onlyRemove && (
				<Button size="xs" variant="outline" disabled={busy} aria-busy={busy || undefined} onClick={() => void retry(row.key, profile)}>
					{t("common.retry")}
				</Button>
			)}
			{!removed && (
				<Button size="xs" variant="ghost" disabled={busy} onClick={() => ask(row.key)}>
					{t("common.remove")}
				</Button>
			)}
		</>
	);
	// Alone in the middle of its area, with the same bar as a folder's question.
	if (row.child && !confirming)
		return (
			<div data-slot="work-failed-start" className="flex flex-col gap-2">
				<WaitBar slot="work-start-waits"><span className="min-w-0 flex-1">{why}</span></WaitBar>
				<div className="flex flex-wrap justify-center gap-2 px-2.5 text-xs">{ways}</div>
			</div>
		);
	return (
		<div data-slot="work-failed-start" role="status" className="shrink-0 px-2.5 pt-1 pb-1.5 text-xs @2xl/chat:px-4">
			{confirming ? (
				<InlineConfirmRow
					question={t("work.failedStart.removeQuestion", { name })}
					wholeQuestion
					confirmLabel={t("common.remove")}
					busy={busy}
					onCancel={() => ask(null)}
					onConfirm={() =>
						void remove(row.key).then(async (removed) => {
							// Nothing is left to do in it, so it waits no longer. Its words
							// stay under the hidden ones.
							if (!removed) return;
							try {
								await changeWorkRow({ ...row, startWaits: false }, { operation: "hide" });
							} catch {
								showErrorToast(t("work.row.saveFailed"));
							}
						})
					}
				/>
			) : (
				<div className="flex flex-wrap items-start gap-2">
					<span className="min-w-48 flex-1 py-0.5">{why}</span>
					<span className="flex min-w-0 flex-wrap items-center gap-2">{ways}</span>
				</div>
			)}
		</div>
	);
}
