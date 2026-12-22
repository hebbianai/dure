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
import type { ReactNode } from "react";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { IconButton } from "@/components/ui/icon-button";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkGroupDrop } from "@/components/work/useWorkGroupDrop";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { RESTING_SHOWN } from "@/lib/work/conversationList";
import { useWorkListChoices } from "@/lib/work/workListStore";
import type { WorkProjectedGroup } from "@/lib/work/workListViewOptions";
import { withGroupFolded } from "@/lib/work/workSections";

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
	onRemoveSection,
}: {
	readonly group: WorkProjectedGroup<WorkRow>;
	/** A plain single-group list renders no heading. */
	readonly headed: boolean;
	readonly folded: boolean;
	readonly all: boolean;
	showAll(): void;
	renderRow(row: WorkRow, under: boolean, indented: boolean): ReactNode;
	/** What dropping the row `key` on this group does; nothing where it changes nothing. */
	dropOf(key: string): (() => void) | undefined;
	/** Removes an empty custom section created from the organize menu. */
	onRemoveSection?(name: string): void;
}) {
	const { over, ...drop } = useWorkGroupDrop(dropOf);
	const shown = all ? group.rows : group.rows.slice(0, RESTING_SHOWN);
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
			data-slot="work-group"
			data-group-kind={group.kind}
			data-drop={over || undefined}
			className="mx-1.5"
			{...drop}
		>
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
				<ul className="flex flex-col gap-px">
					{shown.map((row) =>
						renderRow(row, group.under.has(row.key), indented),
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
