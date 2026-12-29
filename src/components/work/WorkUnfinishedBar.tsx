// Quiet bar shown over a conversation's composer when an agent ended, stopped,
// or rested without finishing its work (#4859). Uses the shared neutral WaitBar
// surface and offers "Go on" (resuming stopped/exited agents through
// `resumeFromWork` before sending the continuation via `useGoOnTarget`) and
// "It's fine" (durable backend dismissal synced across windows and devices).
import { useCallback, useEffect, useState } from "react";
import { useGoOnTarget } from "@/components/agents/chat/useGoOn";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { useProfiledAgent } from "@/components/team/useAgentNow";
import { WaitBar } from "@/components/team/WaitBar";
import { Button } from "@/components/ui/button";
import { UncutText } from "@/components/work/UncutText";
import {
	resumeFailureText,
	resumeFromWork,
} from "@/components/work/useWorkResume";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	useAgentUnfinished,
	useAgentUnfinishedItem,
} from "@/lib/agents/agentUnfinishedStore";
import { t } from "@/lib/i18n";
import { inspectAgentWorktree } from "@/lib/sessions/managed/agentWorktreeInspection";
import { checkConversationWriter } from "@/lib/sessions/recovery/conversationWriterCheck";
import { CHAT_QUIET_ACTION, CHAT_QUIET_LABEL } from "@/lib/ui/chatQuietAction";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import {
	branchWrapParts,
	unfinishedBarParts,
} from "@/lib/work/unfinishedNotice";
import { writesToWorkTerminal } from "@/lib/work/writeWorkTerminal";

/** Renders unfinished notice text containing an optional branch name so the
 * branch breaks only after `/` and each segment between slashes stays whole. */
export function UnfinishedText({
	text,
	branch,
}: {
	readonly text: string;
	readonly branch?: string;
}) {
	if (!branch) return <>{text}</>;
	const at = text.lastIndexOf(branch);
	if (at < 0) return <>{text}</>;
	return (
		<>
			{text.slice(0, at)}
			<UncutText text={branch} whole={branchWrapParts(branch)} />
			{text.slice(at + branch.length)}
		</>
	);
}

export function WorkUnfinishedBar({
	profile,
	agentId,
}: {
	readonly profile: string;
	readonly agentId: string;
}) {
	const entry = useAgentUnfinishedItem(profile, agentId);
	const key = unfinishedKey(profile, agentId);
	const candidate = useProfiledAgent(agentId, profile);
	const app =
		candidate && agentManagerBackendProfileId(candidate) === profile
			? candidate
			: undefined;
	const displayState = useAgentAttention(
		(state) => state.displayStates[agentId],
	);
	const continuation = useConversationContinuation(app);
	const dismissing = useAgentUnfinished(
		(state) => entry !== undefined && state.dismissing[key] === entry.episode,
	);
	const dismissError = useAgentUnfinished((state) =>
		entry !== undefined && state.dismissError[key]?.episode === entry.episode
			? state.dismissError[key]?.message
			: undefined,
	);
	const goOn = useGoOnTarget(profile, agentId, entry?.episode);
	const [resuming, setResuming] = useState(false);
	const [resumeError, setResumeError] = useState<{
		readonly episode: string;
		readonly message: string;
	}>();
	const needsResume =
		app !== undefined &&
		entry !== undefined &&
		(entry.trigger === "stopped" ||
			displayState === "exited" ||
			(app.runtimeBinding?.runtime === "hmux_managed_v1" &&
				app.runtimeBinding.stopFence !== undefined));
	useEffect(() => {
		if (app && needsResume) void checkConversationWriter(app);
	}, [app, needsResume]);
	const handleGoOn = useCallback(() => {
		if (!entry || !goOn || resuming) return;
		if (!needsResume || !app) {
			setResumeError(undefined);
			void goOn.run();
			return;
		}
		setResuming(true);
		setResumeError(undefined);
		const episode = entry.episode;
		void (async () => {
			try {
				if (
					!writesToWorkTerminal(app) &&
					(await inspectAgentWorktree(app.id)) === "missing"
				) {
					setResumeError({
						episode,
						message: t("agents.resume.worktreeMissing", {
							action: t("terminal.recovery.recreateWorktree"),
						}),
					});
					return;
				}
				await resumeFromWork(app);
			} catch (cause) {
				setResumeError({
					episode,
					message: resumeFailureText(
						cause,
						app.runtimeBinding?.source === "ssh",
					),
				});
				return;
			} finally {
				setResuming(false);
			}
			await goOn.run();
		})();
	}, [app, entry, goOn, needsResume, resuming]);
	const dismiss = useCallback(() => {
		if (!entry) return;
		void useAgentUnfinished
			.getState()
			.dismiss(profile, agentId, entry.episode);
	}, [profile, agentId, entry]);

	if (!entry) return null;
	const { headline, detail, lastSentence } = unfinishedBarParts(entry);
	const activeResumeError =
		resumeError?.episode === entry.episode ? resumeError.message : undefined;
	const goOnBlockedByContinuation =
		needsResume && continuation.state !== "none";
	return (
		<WaitBar slot="work-unfinished-bar" tone="neutral" stacked>
			<div className="flex min-w-0 flex-1 flex-col gap-1.5">
				<div className="flex min-w-0 flex-col gap-0.5">
					<p
						role="status"
						className="font-medium text-foreground break-words"
					>
						{headline}
						{detail && (
							<span className="font-normal text-muted-foreground">
								{" · "}
								<UnfinishedText
									text={detail}
									branch={entry.worktree?.branch}
								/>
							</span>
						)}
					</p>
					{lastSentence && (
						<p className="line-clamp-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">
							{t("agents.row.programQuote", { message: lastSentence })}
						</p>
					)}
					{activeResumeError && (
						<p
							role="alert"
							className="text-meta text-status-error [overflow-wrap:anywhere]"
						>
							{activeResumeError}
						</p>
					)}
					{goOn?.note && (
						<p
							role="alert"
							className="text-meta text-status-error [overflow-wrap:anywhere]"
						>
							{goOn.note}
						</p>
					)}
					{dismissError && (
						<p
							role="alert"
							className="text-meta text-status-error [overflow-wrap:anywhere]"
						>
							{dismissError}
						</p>
					)}
				</div>
				<div className="flex flex-wrap items-center gap-1.5">
					{goOn && (
						<Button
							type="button"
							size="xs"
							variant="outline"
							className={CHAT_QUIET_ACTION}
							disabled={
								resuming ||
								goOn.told ||
								dismissing ||
								goOnBlockedByContinuation
							}
							aria-busy={resuming || undefined}
							onClick={handleGoOn}
						>
							{t("work.unfinished.goOn")}
						</Button>
					)}
					<Button
						type="button"
						size="xs"
						variant="ghost"
						className={CHAT_QUIET_LABEL}
						disabled={dismissing || resuming}
						aria-busy={dismissing || undefined}
						onClick={dismiss}
					>
						{t("work.unfinished.itsFine")}
					</Button>
				</div>
			</div>
		</WaitBar>
	);
}
