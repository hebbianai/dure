import {
	Clock,
	Folder,
	FolderOpen,
	Laptop,
	Layers,
	Pin,
	Server,
	X,
} from "lucide-react";
import {
	type ReactNode,
	type RefObject,
	useCallback,
	useLayoutEffect,
	useMemo,
	useRef,
} from "react";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { IconButton } from "@/components/ui/icon-button";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkGroupDrop } from "@/components/work/useWorkGroupDrop";
import {
	useWorkPinnedDrop,
	type WorkPinnedReorder,
} from "@/components/work/useWorkPinnedDrop";
import type { WorkRowPinMove } from "@/components/work/WorkRowMenu";
import type { AgentPinPosition } from "@/lib/agents/agentPin";
import { t } from "@/lib/i18n";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { cn } from "@/lib/utils";
import { RESTING_SHOWN } from "@/lib/work/conversationList";
import { useWorkListChoices } from "@/lib/work/workListStore";
import type { WorkProjectedGroup } from "@/lib/work/workListViewOptions";
import { withGroupFolded } from "@/lib/work/workSections";

export interface WorkPinnedRowRender {
	readonly pinMove: WorkRowPinMove;
	readonly dropLine?: AgentPinPosition;
}

const GROUP_HEADING_CLASS =
	"flex w-full min-w-0 items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs font-medium outline-none focus-visible:ring-1 focus-visible:ring-ring";

function GroupGlyph({
	group,
	folded,
}: {
	readonly group: WorkProjectedGroup<WorkRow>;
	readonly folded: boolean;
}) {
	const iconClass =
		"size-3.5 shrink-0 text-muted-foreground/80 transition-colors duration-150 group-hover/label:text-sidebar-foreground";
	switch (group.kind) {
		case "pinned":
			return <Pin aria-hidden="true" className={iconClass} />;
		case "section":
			return <Layers aria-hidden="true" className={iconClass} />;
		case "connection":
			return group.remote ? (
				<Server aria-hidden="true" className={iconClass} />
			) : (
				<Laptop aria-hidden="true" className={iconClass} />
			);
		case "recents":
			return <Clock aria-hidden="true" className={iconClass} />;
		case "project":
		case "other":
			return folded ? (
				<Folder aria-hidden="true" className={iconClass} />
			) : (
				<FolderOpen aria-hidden="true" className={iconClass} />
			);
	}
}

/** Binds the catalog Move up / Move down shortcuts only while the unfolded
 * Pinned group is mounted and a row inside it holds keyboard focus. */
function PinnedRowShortcuts({
	sectionRef,
	shown,
	onMove,
}: {
	readonly sectionRef: RefObject<HTMLElement | null>;
	readonly shown: readonly WorkRow[];
	readonly onMove: (index: number, direction: "up" | "down") => void;
}) {
	const moveFocused = (direction: "up" | "down"): boolean => {
		const section = sectionRef.current;
		const active = section?.ownerDocument.activeElement;
		if (!(active instanceof HTMLElement) || !section?.contains(active)) {
			return false;
		}
		const rowEl = active.closest<HTMLElement>("[data-work-row-key]");
		const key = rowEl?.dataset.workRowKey;
		if (!key) return false;
		const index = shown.findIndex((row) => row.key === key);
		if (index === -1) return false;
		onMove(index, direction);
		return true;
	};
	useCatalogShortcuts("bubble", [
		{
			id: "move-pinned-up",
			yieldTo: ["text-entry", "code-editor", "dialog"],
			run: () => moveFocused("up"),
		},
		{
			id: "move-pinned-down",
			yieldTo: ["text-entry", "code-editor", "dialog"],
			run: () => moveFocused("down"),
		},
	]);
	return null;
}

/** One group of the Work sidebar list: a pinned group, a custom section, a
 * project folder, or a computer connection, with fold toggle, drop target,
 * and per-group truncation with Show all. */
export function WorkListGroup({
	group,
	headed,
	folded,
	all,
	showAll,
	renderRow,
	dropOf,
	pinnedReorder,
	onRemoveSection,
}: {
	readonly group: WorkProjectedGroup<WorkRow>;
	/** A plain single-group list renders no heading. */
	readonly headed: boolean;
	readonly folded: boolean;
	readonly all: boolean;
	showAll(): void;
	renderRow(
		row: WorkRow,
		under: boolean,
		indented: boolean,
		pinRow?: WorkPinnedRowRender,
	): ReactNode;
	/** What dropping the row `key` on this group does; nothing where it changes nothing. */
	dropOf(key: string): (() => void) | undefined;
	/** Row-level drag reorder, drag-to-pin, and keyboard move for the Pinned group. */
	readonly pinnedReorder?: WorkPinnedReorder;
	/** Removes an empty custom section created from the organize menu. */
	onRemoveSection?(name: string): void;
}) {
	const sectionRef = useRef<HTMLElement>(null);
	const listRef = useRef<HTMLUListElement>(null);
	const pendingFocusKeyRef = useRef<string | null>(null);
	const shown = useMemo(
		() => (all ? group.rows : group.rows.slice(0, RESTING_SHOWN)),
		[all, group.rows],
	);
	const shownOrderKey = shown.map((row) => row.key).join("\0");
	const pinnedActive = Boolean(pinnedReorder && !folded && shown.length > 0);
	const groupDrop = useWorkGroupDrop(dropOf);
	const pinnedDrop = useWorkPinnedDrop({
		enabled: pinnedActive,
		sectionRef,
		listRef,
		shown,
		reorder: pinnedReorder,
		onExpandTruncated: shown.length < group.rows.length ? showAll : undefined,
	});
	const over = pinnedActive ? pinnedDrop.headingOver : groupDrop.over;
	const drop = pinnedActive
		? {
				onDragEnter: pinnedDrop.onDragEnter,
				onDragOver: pinnedDrop.onDragOver,
				onDragLeave: pinnedDrop.onDragLeave,
				onDrop: pinnedDrop.onDrop,
			}
		: {
				onDragEnter: groupDrop.onDragEnter,
				onDragOver: groupDrop.onDragOver,
				onDragLeave: groupDrop.onDragLeave,
				onDrop: groupDrop.onDrop,
			};

	// Reordering a focused DOM node earlier in its parent blurs it in WebKit
	// and Chromium; restore focus to the moved row once the order updates,
	// without ever stealing focus from an unrelated surface.
	useLayoutEffect(() => {
		const key = pendingFocusKeyRef.current;
		if (!key) return;
		pendingFocusKeyRef.current = null;
		const section = sectionRef.current;
		const doc = section?.ownerDocument;
		const active = doc?.activeElement;
		if (active && active !== doc.body && !section?.contains(active)) {
			return;
		}
		const rowEl = [...(listRef.current?.children ?? [])].find(
			(element): element is HTMLElement =>
				element instanceof HTMLElement && element.dataset.workRowKey === key,
		);
		const button = rowEl?.querySelector<HTMLButtonElement>("button");
		if (!button) return;
		button.focus({ preventScroll: true });
		button.scrollIntoView?.({ block: "nearest" });
	}, [shownOrderKey]);

	const movePinned = useCallback(
		(index: number, direction: "up" | "down", restoreFocus = false) => {
			if (!pinnedReorder) return;
			const row = shown[index];
			const neighbor = direction === "up" ? shown[index - 1] : shown[index + 1];
			if (!row || !neighbor) return;
			if (restoreFocus) pendingFocusKeyRef.current = row.key;
			pinnedReorder.onPlace(
				row,
				neighbor,
				direction === "up" ? "before" : "after",
			);
		},
		[pinnedReorder, shown],
	);

	const pinMoves = useMemo(
		() =>
			pinnedReorder
				? shown.map(
						(_row, index): WorkRowPinMove => ({
							up: index > 0,
							down: index < shown.length - 1,
							moveUp: () => movePinned(index, "up"),
							moveDown: () => movePinned(index, "down"),
						}),
					)
				: undefined,
		[pinnedReorder, shown, movePinned],
	);

	const name = group.pinned
		? t("spaces.pane.pinned")
		: (group.name ?? t("work.row.other"));
	const fullTitle = group.hint ? `${name} · ${group.hint}` : name;
	const indented =
		headed &&
		(group.kind === "project" ||
			group.kind === "connection" ||
			group.kind === "section" ||
			group.kind === "other");
	const canRemove = Boolean(
		group.removable && group.name && group.rows.length === 0 && onRemoveSection,
	);

	return (
		<section
			ref={sectionRef}
			data-slot="work-group"
			data-group-kind={group.kind}
			data-drop={over || undefined}
			className="mx-1.5"
			{...drop}
		>
			{pinnedActive && (
				<PinnedRowShortcuts
					sectionRef={sectionRef}
					shown={shown}
					onMove={(index, direction) => movePinned(index, direction, true)}
				/>
			)}
			{headed && (
				<div className="group/label flex items-center gap-0.5 pt-1 first:pt-0.5">
					<h3 className="min-w-0 flex-1">
						<button
							type="button"
							aria-expanded={!folded}
							title={fullTitle}
							className={cn(
								GROUP_HEADING_CLASS,
								sidebarSectionLabelTone(),
								over && "bg-glass-tint-hover text-foreground",
							)}
							onClick={() =>
								useWorkListChoices.setState((choices) =>
									withGroupFolded(choices, group.key, !folded),
								)
							}
						>
							<GroupGlyph group={group} folded={folded} />
							<span className="min-w-0 truncate">
								{name}
								{group.hint && (
									<>
										{" "}
										<span className="font-normal text-muted-foreground/70">
											· {group.hint}
										</span>
									</>
								)}
							</span>
							<DisclosureChevron
								hint
								open={!folded}
								className="text-muted-foreground/70"
							/>
							{folded && group.rows.length > 0 && (
								<span className="ml-auto pl-2 text-meta font-normal text-muted-foreground/80 tabular-nums">
									{group.rows.length}
								</span>
							)}
						</button>
					</h3>
					{canRemove && group.name && onRemoveSection && (
						<IconButton
							title={t("work.list.view.removeSection")}
							className="size-6 shrink-0 opacity-0 transition-opacity group-focus-within/label:opacity-100 group-hover/label:opacity-100"
							onClick={() => onRemoveSection(group.name as string)}
						>
							<X className="size-3" />
						</IconButton>
					)}
				</div>
			)}
			{!folded && group.rows.length > 0 && (
				<ul ref={listRef} className="flex flex-col gap-px">
					{shown.map((row, index) =>
						renderRow(
							row,
							group.under.has(row.key),
							indented,
							pinMoves
								? {
										pinMove: pinMoves[index],
										dropLine:
											pinnedDrop.target?.anchorKey === row.key
												? pinnedDrop.target.position
												: undefined,
									}
								: undefined,
						),
					)}
				</ul>
			)}
			{!folded && group.rows.length === 0 && (
				<p
					className={cn(
						"py-1 text-meta text-muted-foreground/70",
						indented ? "pl-6 pr-2" : "px-2",
					)}
				>
					{t("work.list.view.emptySection")}
				</p>
			)}
			{!folded && shown.length < group.rows.length && (
				<button
					type="button"
					className={cn(
						"mt-0.5 w-full rounded-md py-1 pr-2 text-left text-meta text-muted-foreground transition-colors hover:bg-glass-tint-hover hover:text-foreground",
						indented ? "pl-6" : "pl-2",
					)}
					onClick={showAll}
				>
					{t("work.conversations.showAll", { count: group.rows.length })}
				</button>
			)}
		</section>
	);
}
