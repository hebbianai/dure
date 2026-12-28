import { Check, Copy } from "lucide-react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { Titled } from "@/components/ui/tooltip";
import { WorkAccount } from "@/components/work/WorkAccount";
import { t } from "@/lib/i18n";
import { showCopyFailure } from "@/lib/platform/clipboardWrite";
import type { StartNote } from "@/lib/work/launchAccountNotice";
import { separateStartedWorktreePath } from "@/lib/work/newAgentCheckout";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import type { Agent } from "@/types";
import { UncutText } from "./UncutText";
import type { CloudOfferQuestion } from "./useCloudOffer";
import { WorkCloudOffer } from "./WorkCloudOffer";

/** Post-start confirmation above the conversation composer, including a
 * copyable worktree path when the agent launched in an isolated copy. */
export function WorkStartedBanner({
	started,
	name,
	agent,
	notice,
	offer,
}: {
	started: StartedNewAgent;
	name: string;
	agent?: Agent;
	notice?: StartNote;
	offer?: CloudOfferQuestion;
}) {
	const { status: copyStatus, copy } = useCopyFeedback();
	const startedWorktree = separateStartedWorktreePath({
		place: started.place,
		worktreePath: started.worktreePath,
		agentWorktreePath: agent?.worktreePath,
		cloud: started.cloud,
	});
	const copyLabel =
		copyStatus === "copied"
			? t("common.copiedToClipboard")
			: t("work.new.copyWorktreePath");

	return (
		<div
			data-slot="work-new-started"
			className="px-4 pb-2 text-meta text-muted-foreground [overflow-wrap:anywhere]"
		>
			<span>
				{t("work.new.started", {
					name: name || started.name,
					place: started.place,
				})}
			</span>
			{startedWorktree && (
				<div
					data-slot="work-new-started-worktree"
					className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-0.5"
				>
					<span>{t("work.new.startedWorktreeNote")}</span>
					<Titled title={copyLabel} side="top" size="sm">
						<button
							type="button"
							aria-label={copyLabel}
							onClick={() => {
								void copy(startedWorktree).then((outcome) => {
									if (outcome === "failed") showCopyFailure();
								});
							}}
							className="inline-flex max-w-full items-center gap-1 rounded px-1 py-0.5 font-mono text-meta text-muted-foreground transition-colors hover:bg-glass-tint-hover hover:text-foreground"
						>
							<span className="truncate">{startedWorktree}</span>
							{copyStatus === "copied" ? (
								<Check
									aria-hidden="true"
									className="size-3 shrink-0 text-status-done"
								/>
							) : (
								<Copy aria-hidden="true" className="size-3 shrink-0" />
							)}
						</button>
					</Titled>
				</div>
			)}
			{notice && (
				<div className="mt-1">
					<span role="status">
						<UncutText text={notice.text} whole={notice.whole} />
						{notice.warning && (
							<span className="text-status-warn"> {notice.warning}</span>
						)}
					</span>{" "}
					{notice.suggestion && agent && (
						<WorkAccount agent={agent} suggestion={notice.suggestion} />
					)}
				</div>
			)}
			{offer && <WorkCloudOffer offer={offer} />}
		</div>
	);
}
