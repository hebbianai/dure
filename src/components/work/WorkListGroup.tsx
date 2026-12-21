import { ChevronRight } from "lucide-react";
import type { ReactNode } from "react";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkGroupDrop } from "@/components/work/useWorkGroupDrop";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { RESTING_SHOWN } from "@/lib/work/conversationList";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { type WorkGroup, withGroupFolded } from "@/lib/work/workSections";

/** One group of the new Work screen's list (#2651): a section the person
 * made, or the agents of one project, under a heading that folds it. Folded,
 * the heading says how many it holds. A long group shows its first rows and
 * "Show all". A row of the list dragged over it marks the heading where a
 * drop changes its group (`dropOf`). */
export function WorkListGroup({
	group,
	headed,
	folded,
	all,
	showAll,
	renderRow,
	dropOf,
}: {
	group: WorkGroup<WorkRow>;
	/** A list of one group has no heading. */
	headed: boolean;
	folded: boolean;
	all: boolean;
	showAll(): void;
	renderRow(row: WorkRow, under: boolean): ReactNode;
	/** What dropping the row `key` on this group does; nothing where it changes nothing. */
	dropOf(key: string): (() => void) | undefined;
}) {
	const { over, ...drop } = useWorkGroupDrop(dropOf);
	const shown = all ? group.rows : group.rows.slice(0, RESTING_SHOWN);
	const name = group.pinned ? t("spaces.pane.pinned") : (group.name ?? t("work.row.other"));
	const fullTitle = group.hint ? `${name} · ${group.hint}` : name;
	return (
		<section data-slot="work-group" data-drop={over || undefined} className="mx-1.5" {...drop}>
			{headed && (
				<h3 className="pt-2">
					<button
						type="button"
						aria-expanded={!folded}
						title={fullTitle}
						className={cn(
							"flex w-full min-w-0 items-center gap-1 rounded-md px-1.5 py-1 text-left text-meta font-medium text-muted-foreground hover:text-foreground",
							over && "bg-glass-tint-hover text-foreground",
						)}
						onClick={() => useWorkListChoices.setState((choices) => withGroupFolded(choices, group.key, !folded))}
					>
						<ChevronRight aria-hidden className={cn("size-3 shrink-0", !folded && "rotate-90")} />
						<span className="min-w-0 truncate">
							{name}
							{group.hint && (
								<>
									{" "}
									<span className="font-normal text-muted-foreground/70">· {group.hint}</span>
								</>
							)}
						</span>
						{folded && <span className="ml-auto pl-2 font-normal tabular-nums">{group.rows.length}</span>}
					</button>
				</h3>
			)}
			{!folded && <ul className="flex flex-col gap-px">{shown.map((row) => renderRow(row, group.under.has(row.key)))}</ul>}
			{!folded && shown.length < group.rows.length && (
				<button
					type="button"
					className="mt-1 w-full rounded-md px-2 py-1 text-left text-meta text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground"
					onClick={showAll}
				>
					{t("work.conversations.showAll", { count: group.rows.length })}
				</button>
			)}
		</section>
	);
}
