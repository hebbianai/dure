import { Fragment, type DragEvent, type MouseEvent } from "react";
import {
	OpenSpaceRow,
	type SpaceMenuHandlers,
} from "@/components/spaces/SpacesRows";
import type { PaneRow } from "./spacesRowTypes";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";
import {
	availableStandaloneDiff,
	type DiffReviewCapability,
} from "@/lib/scm/review/diffReviewCapability";
import { type PickRunLine, pickedRuns } from "@/lib/ui/rowPicks";

interface SpacesCloseConfirm {
	readonly anchorKey: string;
	readonly question: string;
	readonly destructive?: boolean;
	readonly busy: boolean;
}

export interface SpacesRowListBindings {
	selectedTerminals: number;
	diffCapabilities: ReadonlyMap<string, DiffReviewCapability>;
	selected: ReadonlySet<string>;
	contextMenuKey: string | null;
	conversionBusyKeys: ReadonlySet<string>;
	selectedPromotionEligible: number;
	selectedPromotionDeferred: number;
	onSpaceClick: (event: MouseEvent, key: string, desktopId: string) => void;
	onContextMenuOpenChange: (key: string, open: boolean) => void;
	onRowDragStart: (event: DragEvent, key: string) => void;
	onRowDragEnd: () => void;
	menuHandlers: SpaceMenuHandlers;
	closeConfirm: SpacesCloseConfirm | null;
	onCloseConfirm: () => void;
	onCloseCancel: () => void;
}

export function SpacesOpenRowList({
	spaces,
	selectedTerminals,
	diffCapabilities,
	selected,
	contextMenuKey,
	conversionBusyKeys,
	selectedPromotionEligible,
	selectedPromotionDeferred,
	onSpaceClick,
	onContextMenuOpenChange,
	onRowDragStart,
	onRowDragEnd,
	menuHandlers,
	closeConfirm,
	onCloseConfirm,
	onCloseCancel,
}: SpacesRowListBindings & {
	spaces: readonly PaneRow[];
}) {
	const confirmKey = closeConfirm?.anchorKey;
	const rowLines = (space: PaneRow, level: number): PickRunLine[] =>
		space.key === confirmKey
			? [{ key: space.key, level }, null]
			: [{ key: space.key, level }];
	const runs = pickedRuns(
		spaces.flatMap((row) => rowLines(row, 0)),
		// The row a close question hangs under wears the picked surface.
		confirmKey === undefined ? selected : new Set([...selected, confirmKey]),
	);
	const renderRow = (space: PaneRow) => {
		const confirm = closeConfirm?.anchorKey === space.key ? closeConfirm : null;
		return (
			// The row stays while its close is confirmed, wearing the selected
			// tint, and the question sits under it. Swapping the row for
			// the question left nothing on screen saying which session was
			// about to end (owner report 2026-09-14).
			<Fragment key={space.key}>
				<OpenSpaceRow
					space={space}
					terminalCount={
						selected.has(space.key)
							? selectedTerminals
							: Number(space.localShellRuntime !== undefined)
					}
					canViewDiff={
						availableStandaloneDiff(space, diffCapabilities) !== undefined
					}
					pickedRun={runs.get(space.key)}
					isContextTarget={contextMenuKey === space.key}
					selectionCount={selected.has(space.key) ? selected.size : 1}
					promotionEligibleCount={
						selected.has(space.key)
							? selectedPromotionEligible
							: space.managedPromotion === "eligible"
								? 1
								: 0
					}
					promotionDeferredCount={
						selected.has(space.key)
							? selectedPromotionDeferred
							: space.managedPromotion !== "hidden" &&
									space.managedPromotion !== "eligible"
								? 1
								: 0
					}
					promotionBusy={conversionBusyKeys.has(space.key)}
					onSpaceClick={onSpaceClick}
					onContextMenuOpenChange={onContextMenuOpenChange}
					onRowDragStart={onRowDragStart}
					onRowDragEnd={onRowDragEnd}
					menuHandlers={menuHandlers}
				/>
				{confirm && (
					<InlineConfirmRow
						className="mt-0.5"
						wholeQuestion
						confirmVariant={confirm.destructive ? "destructive" : "default"}
						question={confirm.question}
						confirmLabel={t("spaces.actions.confirm")}
						busy={confirm.busy}
						onConfirm={onCloseConfirm}
						onCancel={onCloseCancel}
					/>
				)}
			</Fragment>
		);
	};
	return <div className="flex flex-col">{spaces.map(renderRow)}</div>;
}
