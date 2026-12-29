import { useMountedCount } from "@/components/common/usePageWork";
import {
	defaultRangeExtractor,
	measureElement,
	observeElementOffset,
	observeElementRect,
	useVirtualizer,
} from "@tanstack/react-virtual";
import {
	type ReactNode,
	useCallback,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import { ChatDisclosureState } from "@/components/agents/chat/ChatDisclosure";
import {
	ChatToolBurstViewportState,
	type ToolBurstViewportMemory,
} from "@/components/agents/chat/ChatToolBurst";
import { useComposerPlace } from "@/components/agents/chat/useComposerPlace";
import { ScrollToLatestButton } from "@/components/common/ScrollToLatestButton";
import { t } from "@/lib/i18n";
import { followCorner } from "@/lib/ui/composerClearance";
import { createGestureScrollDeviation } from "@/lib/ui/gestureScrollDeviation";
import {
	createScrollEndFollow,
	type ScrollEndFollow,
} from "@/lib/ui/scrollEndFollow";

/** Where a chat's column sits: centred at a reading width (an agent's
 * transcript), or from the start edge at full width, with the jump to the
 * latest row at the end edge (a team conversation, whose text keeps its own
 * line length). */
export type ChatColumnLayout = "centered" | "start";

const COLUMN: Readonly<Record<ChatColumnLayout, { column: string; latest: string }>> = {
	centered: { column: "mx-auto w-full max-w-3xl", latest: "justify-center" },
	start: { column: "w-full", latest: "justify-end pr-3" },
};

/** Allow for fractional scroll positions, but let even a small upward
 * gesture stop following before the next streaming resize. */
const END_THRESHOLD_PX = 1;
/** How close to its first row a view the person scrolled up has reached it. */
const START_THRESHOLD_PX = 200;

export interface ChatTimelineContent {
	key: string;
	content: ReactNode;
	/** Unanswered request cards own local, unsubmitted form state. */
	keepMounted?: boolean;
}

/** Opens at the end and keeps a following view there across resizes, hiding
 * and reparenting (moving a pane to another group), reconciling as unmeasured
 * rows report their true heights. */
function observeChatViewport(
	endFollow: ScrollEndFollow,
): typeof observeElementRect<HTMLDivElement> {
	return (instance, callback) =>
		observeElementRect(instance, (rect) => {
			// A hidden pane has no usable geometry. Retain its window so unanswered
			// request cards keep their local form state until the pane is shown again.
			if (rect.height === 0) return;
			callback(rect);
			if (endFollow.following) {
				instance.scrollToEnd();
			}
		});
}

/** One geometry owner handles windowing, prepend anchors and tail following.
 * Measured heights belong to stable row keys, never array positions. */
export function AgentChatVirtualTimeline({
	items,
	header,
	layout = "centered",
	rowsAtEnd = false,
	onAtEndChange,
	onStartShown,
	showRow,
}: {
	items: readonly ChatTimelineContent[];
	header?: ReactNode;
	layout?: ChatColumnLayout;
	/** Rows that don't fill the view sit at its end, above what is written
	 * below, as in a conversation; by default they start at its top. */
	rowsAtEnd?: boolean;
	/** Told whether the newest row is on screen, the same test that hides
	 * the scroll-to-latest button, whenever that changes. */
	onAtEndChange?: (atEnd: boolean) => void;
	/** Told the first row's key while the person has scrolled up to it, and
	 * nothing once they are below it: who holds rows before it can add
	 * them. Told again when another row is first and the person is still
	 * there. A view that follows its end has not scrolled up, however few
	 * rows it has. */
	onStartShown?: (first: string | undefined) => void;
	/** Brings the row of this key on screen, once for each token, and stops
	 * following the end for it. A key that is not among the items does
	 * nothing. */
	showRow?: { readonly key: string; readonly token: number };
}) {
	const [disclosures] = useState(() => new Map<string, Map<string, boolean>>());
	const [toolViewports] = useState(
		() => new Map<string, ToolBurstViewportMemory>(),
	);
	const toolViewport = (key: string) => {
		let state = toolViewports.get(key);
		if (!state) {
			state = { offset: 0, measurements: [] };
			toolViewports.set(key, state);
		}
		return state;
	};

	const disclosureState = (key: string) => {
		let state = disclosures.get(key);
		if (!state) {
			state = new Map<string, boolean>();
			disclosures.set(key, state);
		}
		return state;
	};
	const [focusedKey, setFocusedKey] = useState<string | null>(null);
	const scrollRef = useRef<HTMLDivElement>(null);
	const [endFollow] = useState(createScrollEndFollow);
	const [paddingEnd, setPaddingEnd] = useState(0);
	useLayoutEffect(() => {
		const scroller = scrollRef.current;
		if (scroller) return followCorner(scroller, setPaddingEnd);
	}, []);
	const contentRef = useRef<HTMLDivElement | null>(null);
	// Size corrections while the user scrolls shift the content instead of
	// writing the native position; see createGestureScrollDeviation.
	const [deviation] = useState(() =>
		createGestureScrollDeviation({
			readScrollOffset: () => scrollRef.current?.scrollTop ?? 0,
			writeScrollOffset: (offset) => {
				const element = scrollRef.current;
				if (!element) return;
				const from = element.scrollTop;
				element.scrollTo?.({ top: offset });
				endFollow.wrote(from, element.scrollTop);
			},
			showDeviation: (value) => {
				if (contentRef.current)
					contentRef.current.style.transform =
						value === 0 ? "" : `translateY(${-value}px)`;
			},
			isVisible: () => Boolean(scrollRef.current?.offsetHeight),
		}),
	);
	const headerRef = useRef<HTMLDivElement>(null);
	// Keep the history action outside the item list: a prepend must anchor the
	// first durable row even when the action is visible at scroll offset zero.
	const [headerHeight, setHeaderHeight] = useState(0);
	const headerAdjustment = useRef<{ offset: number; delta: number } | null>(
		null,
	);
	useLayoutEffect(() => {
		const element = headerRef.current;
		if (!element) return;
		// The first visible height belongs to the initial layout, which opens at
		// the end; only a later change moves the rows.
		let measuredHeight: number | null = null;
		const measure = () => {
			// Hidden panes have no usable layout; retain their last visible geometry.
			if (!scrollRef.current?.offsetHeight) return;
			const height = element.getBoundingClientRect().height;
			if (height === measuredHeight) return;
			if (measuredHeight !== null)
				headerAdjustment.current = {
					offset: deviation.offset(),
					delta: height - measuredHeight,
				};
			measuredHeight = height;
			setHeaderHeight(height);
		};
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, []);
	const persistentIndexes = items.flatMap((item, index) =>
		item.keepMounted ? [index] : [],
	);
	const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
		count: items.length,
		// Ref measurements can run in React's layout phase.
		useFlushSync: false,
		// Row positions and the total size are written in the same task as a
		// size correction, so no frame paints rows at their previous offsets.
		directDomUpdates: true,
		directDomUpdatesMode: "position",
		getScrollElement: () => scrollRef.current,
		getItemKey: (index) => items[index]!.key,
		measureElement: (element, entry, instance) => {
			if (!instance.scrollElement?.offsetHeight) {
				const index = instance.indexFromElement(element);
				return (
					instance.itemSizeCache.get(instance.options.getItemKey(index)) ??
					instance.options.estimateSize(index)
				);
			}
			return measureElement(element, entry, instance);
		},
		estimateSize: () => 96,
		overscan: 6,
		rangeExtractor: (range) => {
			const visible = defaultRangeExtractor(range);
			const focused =
				focusedKey === null
					? -1
					: items.findIndex((item) => item.key === focusedKey);
			if (focused >= 0) visible.push(focused);
			return [...new Set([...visible, ...persistentIndexes])].sort(
				(a, b) => a - b,
			);
		},
		paddingStart: 10 + headerHeight,
		paddingEnd,
		anchorTo: "end",
		scrollEndThreshold: END_THRESHOLD_PX,
		observeElementRect: observeChatViewport(endFollow),
		observeElementOffset: (instance, callback) => {
			const element = instance.scrollElement;
			const input = () => deviation.input();
			element?.addEventListener("wheel", input, { passive: true });
			element?.addEventListener("touchmove", input, { passive: true });
			const unsubscribe = observeElementOffset(
				instance,
				(offset, scrolling) => {
					// display:none can report zero without changing the saved native offset.
					if (!instance.scrollElement?.offsetHeight) {
						callback(instance.scrollOffset ?? 0, false);
						return;
					}
					callback(deviation.scrolled(offset, scrolling), scrolling);
					// The settle report only repeats the last scroll.
					if (!scrolling) return;
					const atEnd = instance.isAtEnd();
					endFollow.scrolled(offset, atEnd);
					// WebKit may report our own write after more rows have
					// measured. Only correct it if the reader still follows.
					if (!atEnd && endFollow.following) instance.scrollToEnd();
				},
			);
			return () => {
				element?.removeEventListener("wheel", input);
				element?.removeEventListener("touchmove", input);
				deviation.dispose();
				unsubscribe?.();
			};
		},
		scrollToFn: (offset, { adjustments = 0 }) =>
			deviation.scrollTo(offset + adjustments),
	});
	const mountedRows = virtualizer.getVirtualItems();
	useMountedCount("transcriptRows", mountedRows.length);
	const contentLayerRef = useCallback(
		(node: HTMLDivElement | null) => {
			contentRef.current = node;
			virtualizer.containerRef(node);
		},
		[virtualizer],
	);
	useEffect(() => {
		const retained = new Set(items.map((item) => item.key));
		for (const key of disclosures.keys()) {
			if (!retained.has(key)) disclosures.delete(key);
		}
		for (const key of toolViewports.keys()) {
			if (!retained.has(key)) toolViewports.delete(key);
		}
		// Tail trimming must release geometry as well as disclosure state.
		for (const key of virtualizer.itemSizeCache.keys()) {
			if (!retained.has(String(key))) virtualizer.itemSizeCache.delete(key);
		}
	}, [items, disclosures, toolViewports, virtualizer]);

	useLayoutEffect(() => {
		const adjustment = headerAdjustment.current;
		headerAdjustment.current = null;
		if (!adjustment) return;
		if (endFollow.following) {
			virtualizer.scrollToEnd();
		} else if (adjustment.offset > 0) {
			virtualizer.scrollToOffset(
				Math.max(0, deviation.offset() + adjustment.delta),
			);
		}
	}, [headerHeight, virtualizer, deviation]);

	// A progress line can become an answer without changing the count.
	// Conversely, Work can load steps above an answer without changing
	// the last key. The space under the last row can change independently
	// of both. Keep a following view at the end after the sizer commits.
	const tailKey = items[items.length - 1]?.key;
	const count = items.length;
	const shownTail = useRef({ key: tailKey, count, paddingEnd });
	useLayoutEffect(() => {
		const previous = shownTail.current;
		if (previous.key === tailKey && previous.count === count && previous.paddingEnd === paddingEnd) return;
		shownTail.current = { key: tailKey, count, paddingEnd };
		if (endFollow.following && scrollRef.current?.offsetHeight)
			virtualizer.scrollToEnd();
	}, [tailKey, count, paddingEnd, virtualizer, endFollow]);

	const handledShowToken = useRef<number | undefined>(undefined);
	useLayoutEffect(() => {
		if (!showRow || handledShowToken.current === showRow.token) return;
		const index = items.findIndex((item) => item.key === showRow.key);
		if (index < 0) return;
		handledShowToken.current = showRow.token;
		deviation.release();
		endFollow.unfollow();
		virtualizer.scrollToIndex(index, { align: "center" });
	}, [showRow, items, virtualizer, deviation, endFollow]);

	// Measured once the commit's rows are in place, with the layout the next
	// frame draws from. Measuring during render lays out the whole window once
	// more, for rows that are about to be replaced.
	const [atEnd, setAtEnd] = useState(true);
	// Claim the stationary wrapper, so notices never follow the button's animation.
	const latestPlace = useComposerPlace(!atEnd);
	const [startShown, setStartShown] = useState<string>();
	useLayoutEffect(() => {
		const scroller = scrollRef.current;
		if (!scroller) return;
		const showsEnd =
			scroller.scrollHeight - scroller.clientHeight - deviation.offset() <=
			END_THRESHOLD_PX;
		// A hidden view reports zero for every dimension. It cannot tell
		// us the latest message is visible or clear the jump button.
		if (scroller.offsetHeight && showsEnd !== atEnd) setAtEnd(showsEnd);
		// Kept only for who asked: a list nobody adds rows before renders no
		// more for it. A hidden pane reports no height and no offset: it is
		// nowhere.
		const showsStart =
			onStartShown !== undefined &&
			scroller.clientHeight > 0 &&
			!endFollow.following &&
			deviation.offset() <= START_THRESHOLD_PX;
		const first = showsStart ? items[0]?.key : undefined;
		if (first !== startShown) setStartShown(first);
	});
	useEffect(() => onAtEndChange?.(atEnd), [atEnd, onAtEndChange]);
	useEffect(() => onStartShown?.(startShown), [startShown, onStartShown]);

	return (
		<div
			data-selectable
			role="log"
			aria-label={t("agents.chat.transcript")}
			aria-relevant="additions"
			className="min-h-0 flex-1"
		>
			<div
				ref={scrollRef}
				className={`h-full overflow-y-auto [overflow-anchor:none] ${rowsAtEnd ? "flex flex-col" : ""}`}
			>
				<div
					ref={contentLayerRef}
					className={`relative ${COLUMN[layout].column} ${rowsAtEnd ? "mt-auto shrink-0" : ""}`}
				>
					{/* The header and every row only lay out what they hold: a
					    selection that runs past the words paints nothing in a row's
					    own space, such as the end inset, and cannot end in an empty
					    row (#2858). */}
					<div
						ref={headerRef}
						data-layout-only
						className="absolute top-2.5 left-0 w-full px-2.5 @2xl/chat:px-4"
					>
						{header}
					</div>
					{mountedRows.map((item) => (
						<div
							key={item.key}
							ref={virtualizer.measureElement}
							data-index={item.index}
							data-layout-only
							className="absolute top-0 left-0 w-full px-2.5 @2xl/chat:px-4"
							onFocusCapture={() => setFocusedKey(items[item.index]!.key)}
							onBlurCapture={(event) => {
								if (!event.currentTarget.contains(event.relatedTarget))
									setFocusedKey(null);
							}}
							style={{
								// Include the end inset in measured content so native scroll
								// bounds grow with an append before the sizer commits.
								paddingBottom: item.index === items.length - 1 ? 10 : 0,
							}}
						>
							<ChatDisclosureState
								value={disclosureState(items[item.index]!.key)}
							>
								<ChatToolBurstViewportState
									value={toolViewport(items[item.index]!.key)}
								>
									{items[item.index]!.content}
								</ChatToolBurstViewportState>
							</ChatDisclosureState>
						</div>
					))}
				</div>
			</div>
			<div className={`pointer-events-none flex h-0 items-end ${COLUMN[layout].latest}`}>
				<div ref={latestPlace} className="-translate-y-2">
					<ScrollToLatestButton
						visible={!atEnd}
						label={t("agents.chat.scrollToLatest")}
						onClick={() => {
							deviation.release();
							endFollow.follow();
							virtualizer.scrollToEnd();
						}}
					/>
				</div>
			</div>
		</div>
	);
}
