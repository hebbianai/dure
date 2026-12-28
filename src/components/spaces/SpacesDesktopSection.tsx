import type { SpaceAgentStart } from "./DesktopAddMenuButton";
import type { ReactNode } from "react";
import { SpacesGroupHeader } from "@/components/spaces/SpacesGroupHeader";
import {
	FOLD_REVEAL_CLASS,
	useFoldMotion,
} from "@/components/spaces/useFoldMotion";
import {
	currentSpacesRowDrag,
	parseSpacesDragPayload,
	type SpacesDragItem,
} from "@/lib/spaces/spacesDrag";
import { cn } from "@/lib/utils";
import { movePanelToDesktop } from "@/lib/workspace/dock";
import { getDragState } from "@/lib/workspace/pane/paneDragState";
import { canDropPaneOnSpace } from "@/lib/spaces/spacesPaneTabDrop";
import type { Desktop } from "@/types";

export interface SpacesDesktopSectionProps extends SpaceAgentStart {
	desktop: Desktop;
	attentionCount: number;
	programStatusCount?: number;
	canClose: boolean;
	isDropTarget: boolean;
	onActivate: (desktopId: string) => void;
	onAddTerminal: (desktopId: string) => void;
	onDragEnterSection: (sectionKey: string) => void;
	onDragLeaveSection: (sectionKey: string) => void;
	/** Row-drag drop — the payload is the truth about what moves. */
	onDropOnDesktop: (
		desktopId: string,
		items: readonly SpacesDragItem[],
	) => void;
	children: ReactNode;
}

export function SpacesDesktopSection({
	desktop,
	attentionCount,
	programStatusCount,
	canClose,
	isDropTarget,
	onActivate,
	sshFolder,
	onAddAgent,
	onAddTerminal,
	onDragEnterSection,
	onDragLeaveSection,
	onDropOnDesktop,
	children,
}: SpacesDesktopSectionProps) {
	const fold = useFoldMotion(desktop.id);
	return (
		<section
			ref={fold.sectionRef}
			aria-label={desktop.name}
			className={cn(
				"rounded-md",
				fold.collapsed ? "pb-2" : "pb-3 last:pb-2",
				isDropTarget && "bg-accent/40 ring-1 ring-ring/30",
			)}
			data-space-desktop-section={desktop.id}
			onDragOver={(event) => {
				if (!canDropPaneOnSpace(desktop.id)) return;
				event.preventDefault();
				event.dataTransfer.dropEffect = "move";
				onDragEnterSection(desktop.id);
			}}
			onDragLeave={() => onDragLeaveSection(desktop.id)}
			onDrop={(event) => {
				const raw = event.dataTransfer.getData("text/plain");
				const items = parseSpacesDragPayload(raw);
				if (items !== null) {
					event.preventDefault();
					onDropOnDesktop(desktop.id, items);
					return;
				}
				// Invalid row data only spends the drag. Its paired pane-tab
				// identity must never turn a rejected payload into a move.
				if (raw || currentSpacesRowDrag()) {
					onDropOnDesktop(desktop.id, []);
					return;
				}
				const paneDrag = getDragState();
				if (!paneDrag || paneDrag.fromDesktopId === desktop.id) return;
				event.preventDefault();
				onDragLeaveSection(desktop.id);
				// Spends the drag before moving, so the next native drag over a
				// section is not mistaken for a pane move.
				movePanelToDesktop(desktop.id);
			}}
		>
			<SpacesGroupHeader
				desktop={desktop}
				attentionCount={attentionCount}
				programStatusCount={programStatusCount}
				canClose={canClose}
				isDropTarget={isDropTarget}
				onActivate={onActivate}
				sshFolder={sshFolder}
				onAddAgent={onAddAgent}
				onAddTerminal={onAddTerminal}
				collapsed={fold.collapsed}
				onToggleCollapsed={fold.onToggle}
			/>
			{!fold.collapsed && <div className={FOLD_REVEAL_CLASS}>{children}</div>}
		</section>
	);
}
