import { WorkNewComposer } from "./WorkNewComposer";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	type RefObject,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
} from "react";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import {
	WorkDetailColumn,
	WorkDetailEmpty,
} from "@/components/work/WorkDetail";
import {
	WorkConversationSource,
	WorkDirectConversation,
} from "@/components/work/WorkDirectConversation";
import { WorkList } from "@/components/work/WorkList";
import { useSelectedColumnInView } from "@/components/work/useSelectedColumnInView";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { WindowContentPainted } from "@/components/workspace/WindowContentPainted";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	type WorkDetailColumn as WorkDetailColumnPlace,
	workDetailColumns,
} from "@/lib/work/workViewState";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkPreview } from "@/lib/work/workPreview";
import { useWorkViewStore } from "@/lib/work/workViewStore";

/** The Work view in the main area, in front of the Spaces deck (which stays
 * mounted behind it). */
export function WorkMain() {
	const newOpen = useWorkNewStore((state) => state.open);
	return useWorkPreview() || newOpen ? (
		<WorkConversationsMain />
	) : (
		<WorkColumnsMain />
	);
}

/** The new Work screen's main area (#2651), while it is turned on (#2863):
 * the conversation of the row the list shows. */
function WorkConversationsMain() {
	const { selected, waiting } = useWorkConversations();
	const newOpen = useWorkNewStore((state) => state.open);
	const chosen = useWorkConversationStore((state) => state.selected);
	const opening = useWorkConversationStore((state) => state.opening);
	const select = useWorkConversationStore((state) => state.select);
	// What shows stays until the person picks another: read, it drops in the
	// list and takes nothing else with it. A conversation an alert asked for
	// becomes the one chosen once it shows, or once the list was read
	// without it.
	useEffect(() => {
		if (selected && (selected.key !== chosen || opening)) select(selected.key);
	}, [selected, chosen, opening, select]);
	const profile = selected?.direct?.source.profile;
	return (
		<div
			data-slot="work-main"
			className="pane-card-surface absolute inset-0 flex overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane"
		>
			{newOpen || (!selected && !waiting) ? (
				<section className="flex min-h-0 min-w-0 flex-1 flex-col">
					<header className="flex h-10 shrink-0 items-center border-b border-glass-hairline px-4">
						<h1 className="m-0 text-xs font-medium">{t("work.new.title")}</h1>
					</header>
					<WorkNewComposer
						onCancel={() => useWorkNewStore.getState().close()}
					/>
				</section>
			) : (
				<WorkConversationSource key={profile ?? ""} profile={profile}>
					<WorkDirectConversation
						key={selected?.key}
						row={selected}
						reading={waiting}
					/>
				</WorkConversationSource>
			)}
			<WindowContentPainted />
		</div>
	);
}

/** The detail columns, the pinned agents in the person's order, then the
 * selection. The Work list lives in the side panel, and closing the panel
 * closes it, so the columns take the space. With no column to show, the list
 * stands here instead, at a readable width. */
function WorkColumnsMain() {
	const sidebarOpen = useWindowSidebarStore((state) => state.open);
	const selected = useWorkViewStore((state) => state.selected);
	const pinned = useWorkViewStore((state) => state.pinned);
	const columns = useMemo(
		() => workDetailColumns({ selected, pinned }),
		[selected, pinned],
	);
	const listHere = !sidebarOpen && columns.length === 0;
	const main = useRef<HTMLDivElement>(null);
	useColumnTakesFocusFromList(main, listHere, selected);
	return (
		<div
			ref={main}
			data-slot="work-main"
			className="pane-card-surface absolute inset-0 flex overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane"
		>
			{listHere ? (
				<WorkList className="mx-auto w-full max-w-xl pt-1" />
			) : (
				<WorkDetail columns={columns} selected={selected} />
			)}
			{/* While Work is in front, it is what this window exists to show. */}
			<WindowContentPainted />
		</div>
	);
}

/** A row picked in the list standing here opens its column in the list's
 * place. Focus goes to that column instead of dropping out of the window
 * with the row that had it. */
function useColumnTakesFocusFromList(
	main: RefObject<HTMLElement | null>,
	listHere: boolean,
	selected: string | null,
) {
	const listWasHere = useRef(listHere);
	useLayoutEffect(() => {
		const handedOver = listWasHere.current && !listHere;
		listWasHere.current = listHere;
		const page = main.current?.ownerDocument;
		const focusLeft = !page?.activeElement || page.activeElement === page.body;
		if (!handedOver || selected === null || !focusLeft) return;
		main.current
			?.querySelector<HTMLElement>(
				`[data-work-column="${CSS.escape(selected)}"]`,
			)
			?.focus();
	}, [main, listHere, selected]);
}

function WorkDetail({
	columns,
	selected,
}: {
	columns: readonly WorkDetailColumnPlace[];
	selected: string | null;
}) {
	const dayStart = useLocalDayTick();
	const scroller = useRef<HTMLDivElement>(null);
	useSelectedColumnInView(scroller, selected, columns);
	return (
		<section
			data-slot="work-detail"
			aria-label={t("work.detail.label")}
			className="flex min-w-0 flex-1"
		>
			{columns.length === 0 ? (
				<WorkDetailEmpty />
			) : (
				<div ref={scroller} className="flex min-w-0 flex-1 overflow-x-auto">
					{columns.map((column) => (
						<WorkDetailColumn
							key={column.key}
							column={column}
							alone={columns.length === 1}
							dayStart={dayStart}
						/>
					))}
				</div>
			)}
		</section>
	);
}
