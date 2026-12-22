import { Search, SquarePen } from "lucide-react";
import { useEffect, useRef } from "react";
import { SectionHeaderRow } from "@/components/sidebar/SidebarItems";
import { IconButton } from "@/components/ui/icon-button";
import { SearchField } from "@/components/ui/search-field";
import { useWorkNew } from "@/components/work/useWorkNew";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** The Work list's single header row (#2651): its name on the left, and the
 * search and New icon buttons on the right. The search field stands in the
 * band the Spaces and Files tabs keep theirs in, so the first row is where it
 * is there. Escape closes search and gives the search icon the focus back. */
export function WorkListHead() {
	const query = useWorkConversationStore((state) => state.query);
	const search = useWorkConversationStore((state) => state.search);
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
		</>
	);
}
