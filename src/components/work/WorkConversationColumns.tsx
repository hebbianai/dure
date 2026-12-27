import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { WorkConversationSource, WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { useOpenBesideDrop } from "@/components/work/useOpenBesideDrop";
import { useSelectedColumnInView } from "@/components/work/useSelectedColumnInView";
import { useWorkConversations, type WorkRow } from "@/components/work/useWorkConversations";
import { WorkColumnClose } from "@/components/work/workColumnClose";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { roomFor, withShown } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";

/** The backend that keeps a row's conversation; none before the agent wrote. */
const profileOf = (row: WorkRow) => row.direct?.source.profile;

/** The new Work screen's conversations (#2651): the one the list shows, and
 * those opened beside it, each with its own head and its own box. They keep
 * the person's order and share the width; another opens only while each
 * keeps its least width, and a window made narrower lets them scroll
 * sideways. A click or a key in one makes it the one a row of the list
 * replaces. A row of the list dragged here opens where it is dropped: at the
 * right end or between two, in the place marked while it hovers. */
export function WorkConversationColumns() {
	const { selected, every, waiting } = useWorkConversations();
	const chosen = useWorkConversationStore((state) => state.selected);
	const opening = useWorkConversationStore((state) => state.opening);
	const open = useWorkConversationStore((state) => state.columns);
	const select = useWorkConversationStore((state) => state.select);
	const close = useWorkConversationStore((state) => state.close);
	const fits = useWorkConversationStore((state) => state.fits);
	const dragged = useWorkConversationStore((state) => state.dragged);
	const sides = useWorkSideStore((state) => state.byRow);
	// What shows stays until the person picks another: read, it drops in the
	// list and takes nothing else with it. A conversation an alert asked for
	// becomes the one chosen once it shows, or once the list was read
	// without it.
	useEffect(() => {
		if (selected && (selected.key !== chosen || opening || !open.includes(selected.key))) select(selected.key);
	}, [selected, chosen, opening, open, select]);
	const rows = useMemo(() => new Map(every.map((row) => [row.key, row])), [every]);
	const columns = useMemo(() => {
		const keys = selected
			? // As the store holds them once the row that shows is the chosen one.
				withShown({ columns: open, selected: chosen }, selected.key).columns
			: // What is open stays while a conversation asked for is still read.
				waiting
				? open
				: [];
		return keys.flatMap((key) => rows.get(key) ?? []);
	}, [rows, open, chosen, selected, waiting]);
	const scroller = useRef<HTMLDivElement>(null);
	const shown = useMemo(() => columns.map((row) => row.key), [columns]);
	const drop = useOpenBesideDrop(scroller, shown, (key) => rows.get(key));
	useSelectedColumnInView(scroller, selected?.key ?? null, columns);
	// How many fit side by side, for everything that opens one beside.
	const standing = columns.length > 0;
	useLayoutEffect(() => {
		const area = scroller.current;
		if (!standing || !area) return;
		// Not laid out says nothing about its room.
		const measure = () => area.clientWidth > 0 && fits(roomFor(area.clientWidth));
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(area);
		return () => {
			observer.disconnect();
			fits(Number.POSITIVE_INFINITY);
		};
	}, [standing, fits]);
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
	if (columns.length === 0) return <WorkDirectConversation row={undefined} reading={waiting} />;
	const alone = columns.length === 1;
	// The place marked takes a conversation's room, as the dropped row will.
	const wide = alone && drop.place === null;
	// One source for each backend, however many of its conversations show.
	const profiles = [...new Set(columns.map(profileOf))];
	return (
		<div
			ref={scroller}
			data-slot="work-columns"
			className="flex min-w-0 flex-1 overflow-x-auto overflow-y-hidden"
			onDragOver={drop.onDragOver}
			onDragLeave={drop.onDragLeave}
			onDrop={drop.onDrop}
		>
			{profiles.map((profile) => (
				<WorkConversationSource key={profile ?? ""} profile={profile}>
					{columns.map((row, place) =>
						profileOf(row) === profile ? (
							<div
								key={row.key}
								data-slot="work-column"
								data-work-column={row.key}
								tabIndex={-1}
								// Its place among all of them, whichever source it stands
								// in; the odd places between are the mark's.
								style={{ order: place * 2 }}
								className={cn(
									"flex min-h-0 flex-1 outline-none",
									// One with its agent's right side or a sign-in open
									// keeps its least width beside it.
									wide ? "min-w-0" : row.agent && sides.get(row.key)?.open ? "min-w-[45rem]" : "min-w-[22.5rem] has-[[data-slot=work-sign-in]]:min-w-[45rem]",
									place > 0 && "border-l border-glass-hairline",
								)}
								// On the click and the key themselves, not on the press or
								// the focus before them: the selected one is brought into
								// view, and a button that moved under a press takes no click.
								onClickCapture={alone ? undefined : () => select(row.key)}
								onKeyDownCapture={alone ? undefined : () => select(row.key)}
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
			{drop.place !== null &&
				// Under the drag, never in its way: what hovers stays over the area.
				(dragged !== null && shown.includes(dragged) ? (
					// One that is open only changes its place, which takes no room:
					// a line where it goes, so the others stay where they are.
					<div
						data-slot="work-open-beside"
						style={{ order: drop.place * 2 - 1 }}
						className="pointer-events-none w-0.5 shrink-0 bg-ring"
					/>
				) : (
					<div
						data-slot="work-open-beside"
						style={{ order: drop.place * 2 - 1 }}
						className="pointer-events-none flex min-w-[22.5rem] flex-1 items-center justify-center bg-glass-tint-hover inset-ring-1 inset-ring-ring/30"
					>
						<span className="rounded-md bg-glass-pane px-2.5 py-1 text-xs font-medium text-foreground shadow-sm">
							{t("work.conversations.openBeside")}
						</span>
					</div>
				))}
		</div>
	);
}
