import { X } from "lucide-react";
import { type KeyboardEvent, type ReactNode, useId, useRef } from "react";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { IconButton } from "@/components/ui/icon-button";
import { WorkSideAbout } from "@/components/work/WorkSideAbout";
import { WorkSideFiles } from "@/components/work/WorkSideFiles";
import { WorkSideTeam } from "@/components/work/WorkSideTeam";
import { WorkSideWork } from "@/components/work/WorkSideWork";
import { t } from "@/lib/i18n";
import type { ConversationKey } from "@/lib/team/teamModel";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import { cn } from "@/lib/utils";
import {
	resolveWorkSideTab,
	stepWorkSideTab,
	type WorkSideTab,
	workSideTabs,
} from "@/lib/work/workSideState";
import type { WorkSidePreviewTarget } from "@/lib/work/workSideStore";
import type { Agent } from "@/types";

const TAB_LABEL_KEY: Readonly<Record<WorkSideTab, string>> = {
	work: "work.side.tab.work",
	team: "work.side.tab.team",
	files: "work.side.tab.files",
	review: "work.side.tab.review",
	about: "work.side.tab.about",
};

/** The right side of a Work conversation (#2651): one header aligned with the
 * conversation's head, one close button, and the tabs for this agent's work,
 * team (when it manages others), files, and details, replacing the old
 * WorkDetail card beside the conversation. */
export function WorkSide({
	agent,
	conversation,
	review,
	tab: remembered,
	previewFile = null,
	onSelectTab: selectTab,
	onOpenFilePreview,
	onClearFilePreview,
	onClose,
}: {
	agent: Agent;
	conversation?: ConversationKey;
	review?: ReactNode;
	tab: WorkSideTab;
	previewFile?: WorkSidePreviewTarget | null;
	onSelectTab: (tab: WorkSideTab) => void;
	onOpenFilePreview?: (target: WorkSidePreviewTarget) => void;
	onClearFilePreview?: () => void;
	onClose: () => void;
}) {
	const hasTeam = useAgentRelations().managedBy(agent.id).length > 0;
	const available = workSideTabs({ hasTeam, hasReview: !!review });
	const active = resolveWorkSideTab(remembered, available);
	const baseId = useId();
	const tabRefs = useRef<Partial<Record<WorkSideTab, HTMLButtonElement | null>>>(
		{},
	);

	const onAsideKeyDown = (event: KeyboardEvent<HTMLElement>) => {
		if (!isUnclaimedEscape(event.nativeEvent)) return;
		event.preventDefault();
		onClose();
	};

	const onTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
		const next = stepWorkSideTab(active, available, event.key);
		if (!next) return;
		event.preventDefault();
		selectTab(next);
		tabRefs.current[next]?.focus();
	};

	const tabId = (tab: WorkSideTab) => `${baseId}-tab-${tab}`;
	const panelId = `${baseId}-panel-${active}`;

	return (
		<aside
			data-slot="work-side"
			aria-label={t("work.side.label")}
			tabIndex={-1}
			onKeyDown={onAsideKeyDown}
			className="flex min-h-0 w-[min(28rem,45%)] shrink-0 flex-col border-l border-glass-hairline outline-none"
		>
			<header className="flex h-10 shrink-0 items-center gap-1 border-b border-glass-hairline pr-2 pl-3">
				<div
					role="tablist"
					aria-label={t("work.side.tabsLabel")}
					className="flex min-w-0 items-center gap-1 overflow-x-auto"
				>
					{available.map((tab) => {
						const selected = tab === active;
						return (
							<button
								key={tab}
								ref={(element) => {
									tabRefs.current[tab] = element;
								}}
								id={tabId(tab)}
								type="button"
								role="tab"
								aria-selected={selected}
								aria-controls={selected ? panelId : undefined}
								tabIndex={selected ? 0 : -1}
								onClick={() => selectTab(tab)}
								onKeyDown={onTabKeyDown}
								className={cn(
									"h-7 rounded-md px-2.5 text-xs font-medium whitespace-nowrap transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
									selected
										? "bg-glass-tint-selected text-foreground"
										: "text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground",
								)}
							>
								{t(TAB_LABEL_KEY[tab])}
							</button>
						);
					})}
				</div>
				<IconButton
					className="ml-auto"
					title={t("common.close")}
					onClick={onClose}
				>
					<X />
				</IconButton>
			</header>
			<div
				id={panelId}
				role="tabpanel"
				aria-labelledby={tabId(active)}
				className="flex min-h-0 flex-1 flex-col overflow-hidden"
			>
				{active === "work" ? (
					<WorkSideWork agent={agent} />
				) : active === "review" ? (
					review
				) : active === "team" ? (
					<WorkSideTeam agent={agent} />
				) : active === "files" ? (
					<WorkSideFiles
						conversation={conversation}
						previewFile={previewFile}
						onOpenFilePreview={onOpenFilePreview}
						onClearFilePreview={onClearFilePreview}
					/>
				) : (
					<WorkSideAbout agent={agent} />
				)}
			</div>
		</aside>
	);
}
