import { lazy, Suspense, useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { FileDiff } from "lucide-react";
import { useComposerPlace } from "@/components/agents/chat/useComposerPlace";
import { LoadingStatus } from "@/components/common/PanelStatus";
import { Button } from "@/components/ui/button";
import { useWorkAgentProject, useWorkCompletedTurns, type WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { type AgentDiffStat, agentDiffStat } from "@/lib/ipc/diffReview";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { saidUnreachable } from "@/lib/platform/backendStatus";
import { statTotals } from "@/lib/scm/diff/diffReview";
import { newDiffReviewId } from "@/lib/scm/review/diffReviewTarget";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { composerControls } from "@/lib/team/grantedControls";
import type { TeamListedConversation } from "@/lib/team/teamModel";
import { reviewLine, workReviewSource } from "@/lib/work/workReview";
import { useWorkSideStore } from "@/lib/work/workSideStore";

const Review = lazy(() => import("@/components/scm/DiffPanel").then(({ DiffReview }) => ({ default: DiffReview })));

type Source = NonNullable<ReturnType<typeof workReviewSource>>;

function summary(stat: AgentDiffStat) {
	return { count: stat.files.length, ...statTotals(stat.files), base: stat.baseRef };
}

/** Only a visible column reads a local summary. Before there are messages,
 * a finished turn takes the place of a new message. Remote reviews stay on demand. */
export function useWorkReview(row: WorkRow, listed: TeamListedConversation | undefined, open: boolean) {
	const agent = row.agent?.app;
	const project = useWorkAgentProject(agent);
	const source = row.direct && !listed ? undefined : workReviewSource(agent, project, row.direct);
	const path = source?.hostId ? undefined : source?.cwd;
	const profile = source?.hostId ? row.agent?.profile : undefined;
	const unreachable = useBackendCompatibilityStore(saidUnreachable(profile));
	// The conversation's warning can arrive before the backend status does.
	const list = directConversations();
	const away = useSyncExternalStore(list.subscribe, () =>
		!!profile && list.getState().sources.some((item) => item.profile === profile && item.state === "unreachable"),
	);
	const key = JSON.stringify([row.key, listed?.key, source?.hostId, source?.cwd, source?.sessionId]);
	const turns = useWorkCompletedTurns(!row.direct && path ? source?.sessionId : undefined);
	const seq = row.direct?.newest.seq ?? turns;
	const place = useComposerPlace();
	const [last, setLast] = useState<{ key: string; totals?: ReturnType<typeof summary> }>();
	const onStat = useCallback((stat?: AgentDiffStat) => {
		setLast({ key, totals: stat && summary(stat) });
	}, [key]);
	useEffect(() => {
		if (open || !path) return;
		let current = true;
		const timer = window.setTimeout(() => {
			void agentDiffStat(path).then(
				(stat) => { if (current) onStat(stat); },
				() => { if (current) onStat(); },
			);
		}, 300);
		return () => {
			current = false;
			window.clearTimeout(timer);
		};
	}, [open, path, onStat, seq]);

	if (!source || unreachable || away) return {};
	const totals = !source.hostId && last?.key === key ? last.totals : undefined;
	return {
		panel: <WorkDiff key={key} source={source} listed={listed} onStat={onStat} />,
		action: !open && (source.hostId || last?.key === key) && totals?.count !== 0 && (
			<button
				ref={place}
				type="button"
				className="mx-3 mb-1 flex w-fit max-w-full items-center gap-2 self-start rounded px-2 py-1 text-meta text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
				onClick={() => useWorkSideStore.getState().openTab(row.key, "review")}
			>
				<FileDiff className="size-3.5 shrink-0" />
				<span className="truncate">{totals ? t("work.review.files", { n: totals.count, base: totals.base }) : t("work.review.open")}</span>
				{totals && totals.binary < totals.count && (
					<span className="shrink-0 font-mono"><span className="text-vcs-added">+{totals.added}</span>{" "}<span className="text-vcs-deleted">−{totals.deleted}</span></span>
				)}
			</button>
		),
	};
}

function WorkDiff({ source, listed, onStat }: {
	source: Source;
	listed: TeamListedConversation | undefined;
	onStat: (stat?: AgentDiffStat) => void;
}) {
	const [id] = useState(newDiffReviewId);
	const place = listed && composerControls(listed.granted, false).write ? draftPlace(listed.key) : undefined;
	const sending = useComposerDrafts((s) => place && draftAt(s, place).sending);
	return (
		<Suspense fallback={<LoadingStatus className="flex-1" />}>
			<Review
				params={source}
				reviewId={id}
				paneId={id}
				onStat={onStat}
				lineAction={(file, patch, cursor) => {
					if (!place) return null;
					const quote = reviewLine(file, patch, cursor);
					return (
						<Button
							className="m-2 self-start"
							size="xs"
							variant="outline"
							disabled={sending || !quote}
							onClick={() => {
								if (!quote) return;
								useComposerDrafts.getState().change(place, (draft) => draft.sending ? {} : ({
									body: `${[draft.body, quote.text].filter(Boolean).join("\n\n")}\n`,
								}));
							}}
						>
							{quote ? t("work.review.quote", { n: quote.number }) : t("work.review.pickLine")}
						</Button>
					);
				}}
			/>
		</Suspense>
	);
}
