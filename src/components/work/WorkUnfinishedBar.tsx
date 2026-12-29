// Quiet bar shown over a conversation's composer when an agent ended, stopped,
// or rested without finishing its work (#4859). Uses the shared neutral WaitBar
// surface and offers "Go on" (resuming stopped/exited agents through
// `resumeFromWork` before sending the continuation via `useGoOnTarget`) and
// "It's fine" (durable backend dismissal synced across windows and devices).
import { Fragment, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useGoOnTarget } from "@/components/agents/chat/useGoOn";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { useProfiledAgent } from "@/components/team/useAgentNow";
import { WaitBar } from "@/components/team/WaitBar";
import { Button } from "@/components/ui/button";
import { UncutText } from "@/components/work/UncutText";
import { useWorkAgentProject } from "@/components/work/useWorkConversations";
import {
	resumeFailureText,
	resumeFromWork,
} from "@/components/work/useWorkResume";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useNativeRehostApplying } from "@/lib/agents/terminalLaunchPresentation";
import {
	useAgentUnfinished,
	useAgentUnfinishedItem,
	useLeadProgress,
} from "@/lib/agents/agentUnfinishedStore";
import { noteUntold } from "@/lib/hub/modelOffers";
import { t } from "@/lib/i18n";
import { inspectAgentWorktree } from "@/lib/sessions/managed/agentWorktreeInspection";
import { checkConversationWriter } from "@/lib/sessions/recovery/conversationWriterCheck";
import { noticeText } from "@/lib/team/teamNotices";
import { showErrorToast } from "@/lib/toast";
import { CHAT_QUIET_ACTION, CHAT_QUIET_LABEL } from "@/lib/ui/chatQuietAction";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import {
	branchWrapParts,
	claimNotice,
	unfinishedBarParts,
} from "@/lib/work/unfinishedNotice";
import { claimIssueUrl, workTeamGithubCache } from "@/lib/work/workTeamGithub";
import { writesToWorkTerminal } from "@/lib/work/writeWorkTerminal";
import type { Agent } from "@/types";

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

function ClaimBar({ notice, lead }: {
	notice: NonNullable<ReturnType<typeof claimNotice>>;
	lead?: Agent;
}) {
	const project = useWorkAgentProject(lead);
	// A Team lookup can supply an address while the notice is on screen.
	useSyncExternalStore(workTeamGithubCache.subscribe, workTeamGithubCache.getVersion, workTeamGithubCache.getVersion);
	return (
		<WaitBar slot="work-unfinished-bar" tone="neutral" stacked>
			<p className="min-w-0 [overflow-wrap:anywhere]">
				{notice.parts.map(({ item, before, label, punctuation }) => {
					const url = claimIssueUrl(item, project, workTeamGithubCache.peekIssue);
					return (
						<Fragment key={JSON.stringify([item.repository, item.issue])}>
							{before}
							{url ? (
								<span className="whitespace-nowrap">
									<ExternalTextLink href={url} textOnly>{label}</ExternalTextLink>{punctuation}
								</span>
							) : label + punctuation}
						</Fragment>
					);
				})}
				{notice.after}
			</p>
		</WaitBar>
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
	const claims = useLeadProgress(profile, agentId);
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
	const rehostApplying = useNativeRehostApplying(app);
	const dismissing = useAgentUnfinished(
		(state) => entry !== undefined && state.dismissing[key] === entry.episode,
	);
	const dismissError = useAgentUnfinished((state) =>
		entry !== undefined && state.dismissError[key]?.episode === entry.episode
			? state.dismissError[key]?.message
			: undefined,
	);
	const goOn = useGoOnTarget(profile, agentId, entry?.episode);
	const shown = useRef(true);
	useEffect(() => {
		shown.current = true;
		return () => {
			shown.current = false;
		};
	}, []);
	const standing = useRef(entry?.episode);
	standing.current = entry?.episode;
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
		if (!entry || !goOn || resuming || rehostApplying) return;
		const episode = entry.episode;
		if (!needsResume || !app) {
			setResumeError(undefined);
			void goOn.run().then((notice) => {
				if (notice !== undefined && (!shown.current || standing.current !== episode)) {
					showErrorToast(noticeText(notice));
				}
			});
			return;
		}
		setResuming(true);
		setResumeError(undefined);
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
			// After resume, the unfinished bar can unmount before delivery settles.
			// Surface a refused continuation via toast and noteUntold so the resumed
			// agent never sits idle silently (#4859).
			const works = () =>
				useAgentAttention.getState().displayStates[app.id] === "working";
			let worked = false;
			const unwatch = useAgentAttention.subscribe(() => {
				worked ||= works();
			});
			const notice = await goOn.run().finally(unwatch);
			if (notice === undefined) return;
			if (!shown.current || standing.current !== episode) {
				showErrorToast(noticeText(notice));
				if (!worked && !works()) noteUntold(app.id);
			}
		})();
	}, [app, entry, goOn, needsResume, rehostApplying, resuming]);
	const dismiss = useCallback(() => {
		if (!entry) return;
		void useAgentUnfinished
			.getState()
			.dismiss(profile, agentId, entry.episode);
	}, [profile, agentId, entry]);

	if (!entry) {
		const notice = claimNotice(claims);
		return notice ? <ClaimBar notice={notice} lead={app} /> : null;
	}
	const { headline, detail, lastSentence } = unfinishedBarParts(entry);
	const activeResumeError =
		resumeError?.episode === entry.episode ? resumeError.message : undefined;
	const goOnBlocked =
		rehostApplying || (needsResume && continuation.state !== "none");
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
								goOnBlocked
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
