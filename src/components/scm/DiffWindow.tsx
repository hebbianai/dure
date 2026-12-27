import { useEffect, useState } from "react";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { PanelStatus } from "@/components/common/PanelStatus";
import { Titled } from "@/components/ui/tooltip";
import { DiffReview } from "@/components/scm/DiffPanel";
import {
	SecondaryWindowShell,
	useSecondaryWindowBoot,
	windowChromeDragHandler,
} from "@/components/workspace/SecondaryWindowShell";
import { t } from "@/lib/i18n";
import { startDiffReviewTargetRetention } from "@/lib/scm/review/diffReviewRetention";
import { newDiffReviewId } from "@/lib/scm/review/diffReviewTarget";
import { useDurableWindowClose } from "@/lib/workspace/window/useDurableWindowClose";
import { secondaryTitleInset } from "@/lib/workspace/window/windowShellShape";
import { useStore } from "@/store";

/** ?diff=<agentId>로 열린 단독 Diff 창의 루트. 사이드바·데스크탑 탭 등 IDE
 *  chrome 없이, 상단 드래그 스트립 + 전체 화면 DiffReview만 렌더한다. */
export function DiffWindowRoot({ agentId }: { agentId: string }) {
	const [reviewId] = useState(newDiffReviewId);
	const agent = useStore((s) => s.agents.find((a) => a.id === agentId));
	// The pane header's title authority, for the heading and the native title
	// (taskbar / window-switcher identity).
	const title = useAgentTitle(agent);

	// Shared secondary-window boot (dark class, language, keyboard focus,
	// store sync) — the native title follows the agent's title too.
	const lang = useSecondaryWindowBoot(title ? `Diff — ${title}` : "Diff");
	useDurableWindowClose();
	useEffect(() => startDiffReviewTargetRetention(), []);

	const heading = title ?? t("common.agentDeleted");

	return (
		<SecondaryWindowShell key={lang} className="overflow-hidden">
			{/* 상단 드래그 스트립 — 신호등(overlay) 자리를 비우고 제목만 표시 */}
			<div
				className="z-10 flex h-[var(--app-chrome-bar-height)] shrink-0 items-center gap-2 border-b border-border/60 bg-sidebar pr-3 text-sidebar-foreground select-none"
				onMouseDown={windowChromeDragHandler()}
			>
				<span
					className="shrink-0"
					style={{ width: secondaryTitleInset() }}
					aria-hidden="true"
				/>
				<Titled title={heading}>
					<span
						className="min-w-0 flex-1 truncate text-xs font-medium"
					>
						{heading}
					</span>
				</Titled>
			</div>
			<div className="relative min-h-0 flex-1">
				{agent ? (
					<DiffReview params={{ agentId, reviewId }} reviewId={reviewId} paneId={`diff-window:${agentId}`} />
				) : (
					<PanelStatus>{t("common.agentDeleted")}</PanelStatus>
				)}
			</div>
		</SecondaryWindowShell>
	);
}
