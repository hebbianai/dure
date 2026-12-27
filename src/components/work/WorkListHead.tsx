import { Search, SquarePen, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { SectionHeaderRow } from "@/components/sidebar/SidebarItems";
import { IconButton } from "@/components/ui/icon-button";
import { SearchField } from "@/components/ui/search-field";
import { useWorkNew } from "@/components/work/useWorkNew";
import { WorkListViewOptionsMenu } from "@/components/work/WorkListViewOptionsMenu";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import type { WorkListFilterBy } from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";

const FILTER_LABEL_KEY: Readonly<
	Record<Exclude<WorkListFilterBy, "all">, string>
> = {
	attention: "work.list.view.filterAttention",
	working: "work.list.view.filterWorking",
	unread: "work.list.view.filterUnread",
};

/** The Work list's single header row (#2651): its name on the left, and the
 * search, organize/view options, and New icon buttons on the right. Escape
 * closes search and restores focus to the search icon. */
export function WorkListHead({
	collapsibleGroupKeys = [],
}: {
	readonly collapsibleGroupKeys?: readonly string[];
}) {
	const query = useWorkConversationStore((state) => state.query);
	const search = useWorkConversationStore((state) => state.search);
	const filterBy = useWorkListViewStore((state) => state.filterBy);
	const setFilterBy = useWorkListViewStore((state) => state.setFilterBy);
	const open = query !== null;
	const { open: newOpen, show: showNew } = useWorkNew(false);
	const shortcut = formatShortcutLabels(useShortcutKeys("quick-dispatch"));
	const newLabel = t("work.new.title");
	const newTooltip = shortcut ? `${newLabel} ${shortcut}` : newLabel;
	const icon = useRef<HTMLButtonElement>(null);
	const field = useRef<HTMLInputElement>(null);
	// The field takes the focus when the person opens it, not when the list
	// comes back with search still open.
	const opened = useRef(false);
	useEffect(() => {
		if (!open || !opened.current) return;
		opened.current = false;
		field.current?.focus();
	}, [open]);

	return (
		<>
			<SectionHeaderRow
				as="h2"
				className="shrink-0"
				label={t("work.title")}
				actions={
					<>
						<IconButton
							ref={icon}
							title={t("work.conversations.search")}
							pressed={open}
							onClick={() => {
								opened.current = !open;
								search(open ? null : "");
							}}
						>
							<Search />
						</IconButton>
						<WorkListViewOptionsMenu
							collapsibleGroupKeys={collapsibleGroupKeys}
						/>
						<IconButton
							title={newTooltip}
							aria-label={newLabel}
							aria-current={newOpen ? "page" : undefined}
							className={
								newOpen ? "bg-glass-tint-selected text-foreground" : undefined
							}
							onClick={() => showNew()}
						>
							<SquarePen />
						</IconButton>
					</>
				}
			/>
			{open && (
				<div className="shrink-0 px-3 pt-3.5 pb-2">
					<SearchField
						ref={field}
						aria-label={t("work.conversations.search")}
						inputClassName="h-8"
						placeholder={t("work.conversations.search")}
						value={query}
						// A backend takes 256 bytes: 80 characters in any script.
						maxLength={80}
						onChange={(event) => search(event.target.value)}
						onClear={() => {
							search("");
							field.current?.focus();
						}}
						onKeyDown={(event) => {
							if (event.key !== "Escape") return;
							search(null);
							icon.current?.focus();
						}}
					/>
				</div>
			)}
			{filterBy !== "all" && (
				<div
					data-slot="work-active-filter"
					className="flex shrink-0 items-center justify-between gap-2 px-3 pt-1.5 pb-0.5 text-meta text-muted-foreground"
				>
					<span className="inline-flex min-w-0 items-center gap-1.5 rounded-full bg-glass-tint-selected px-2 py-0.5 text-[11px] font-medium text-foreground">
						<span className="truncate">{t(FILTER_LABEL_KEY[filterBy])}</span>
						<button
							type="button"
							aria-label={t("work.list.view.clearFilter")}
							onClick={() => setFilterBy("all")}
							className="rounded-full p-0.5 text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring focus-visible:outline-none"
						>
							<X className="size-3" />
						</button>
					</span>
				</div>
			)}
		</>
	);
}
