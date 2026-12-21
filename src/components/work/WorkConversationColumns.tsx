import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { WorkConversationSource, WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { useSelectedColumnInView } from "@/components/work/useSelectedColumnInView";
import { useWorkConversations, type WorkRow } from "@/components/work/useWorkConversations";
import { WorkColumnClose } from "@/components/work/workColumnClose";
import { cn } from "@/lib/utils";
import { withShown } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** The backend that keeps a row's conversation; none before the agent wrote. */
const profileOf = (row: WorkRow) => row.direct?.source.profile;

/** The new Work screen's conversations (#2651): the one the list shows, and
 * those opened beside it, each with its own head and its own box. They keep
 * the person's order, share the width and scroll sideways where they don't
 * fit. A click or a key in one makes it the one a row of the list replaces. */
export function WorkConversationColumns() {
	const { selected, every } = useWorkConversations();
	const chosen = useWorkConversationStore((state) => state.selected);
	const open = useWorkConversationStore((state) => state.open);
	const select = useWorkConversationStore((state) => state.select);
	const close = useWorkConversationStore((state) => state.close);
	// What shows stays until the person picks another: read, it drops in the
	// list and takes nothing else with it.
	useEffect(() => {
		if (selected && (selected.key !== chosen || !open.includes(selected.key))) select(selected.key);
	}, [selected, chosen, open, select]);
	const columns = useMemo(() => {
		if (!selected) return [];
		// As the store holds them once the row that shows is the chosen one.
		const keys = withShown({ open, selected: chosen }, selected.key).open;
		const rows = new Map(every.map((row) => [row.key, row]));
		return keys.flatMap((key) => rows.get(key) ?? []);
	}, [every, open, chosen, selected]);
	const scroller = useRef<HTMLDivElement>(null);
	useSelectedColumnInView(scroller, selected?.key ?? null, columns);
	// Focus doesn't drop out of the window with a closed one's button: the
	// one selected in its place takes it.
	const closed = useRef(false);
	useLayoutEffect(() => {
		if (!closed.current) return;
		closed.current = false;
		const page = scroller.current?.ownerDocument;
		if (!selected || (page?.activeElement && page.activeElement !== page.body)) return;
		scroller.current
			?.querySelector<HTMLElement>(`[data-work-column="${CSS.escape(selected.key)}"]`)
			?.focus();
	});
	if (columns.length === 0) return <WorkDirectConversation row={undefined} />;
	const alone = columns.length === 1;
	// One source for each backend, however many of its conversations show.
	const profiles = [...new Set(columns.map(profileOf))];
	return (
		<div ref={scroller} data-slot="work-columns" className="flex min-w-0 flex-1 overflow-x-auto overflow-y-hidden">
			{profiles.map((profile) => (
				<WorkConversationSource key={profile ?? ""} profile={profile}>
					{columns.map((row, place) =>
						profileOf(row) === profile ? (
							<div
								key={row.key}
								data-slot="work-column"
								data-work-column={row.key}
								tabIndex={-1}
								// Its place among all of them, whichever source it stands in.
								style={{ order: place }}
								className={cn(
									"flex min-h-0 flex-1 outline-none",
									alone ? "min-w-0" : "min-w-[22rem]",
									place > 0 && "border-l border-glass-hairline",
								)}
								onPointerDownCapture={alone ? undefined : () => select(row.key)}
								onFocusCapture={alone ? undefined : () => select(row.key)}
							>
								<WorkColumnClose.Provider
									value={
										alone
											? null
											: () => {
													closed.current = true;
													close(row.key);
												}
									}
								>
									<WorkDirectConversation row={row} />
								</WorkColumnClose.Provider>
							</div>
						) : null,
					)}
				</WorkConversationSource>
			))}
		</div>
	);
}
