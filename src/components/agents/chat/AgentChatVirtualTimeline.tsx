import { useMountedCount } from "@/components/common/usePageWork";
import {
	defaultRangeExtractor,
	measureElement,
	observeElementOffset,
	observeElementRect,
	useVirtualizer,
	type Key,
	type Virtualizer,
} from "@tanstack/react-virtual";
import {
	type ReactNode,
	useCallback,
	useEffect,
	useEffectEvent,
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
const TOP_INSET = 10;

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
	onVisible: () => void,
): typeof observeElementRect<HTMLDivElement> {
	return (instance, callback) =>
		observeElementRect(instance, (rect) => {
			// A hidden pane has no usable geometry. Retain its window so unanswered
			// request cards keep their local form state until the pane is shown again.
			if (rect.height === 0) return;
			callback(rect);
			if (endFollow.following) {
				instance.scrollToEnd();
			} else {
				onVisible();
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
	// The virtualizer owns all anchor corrections. Buffer only the writes it
	// actually requests while wheel or touch momentum is still running.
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
	const [headerSize, setHeaderSize] = useState<{
		height: number;
		revealFor?: Key;
	}>({ height: 0 });
	const committedHeight = useRef(0);
	// Only reveal this growth at the top of the same history. A prepend in
	// the same commit must anchor the old first row, including the new inset.
	const revealHeader =
		headerSize.height > committedHeight.current &&
		headerSize.revealFor !== undefined &&
		headerSize.revealFor === items[0]?.key;
	// All rendered rows share the same shift during a hold, even when a
	// prepend puts the new first row outside the mounted range.
	const placeHeader = (instance: Virtualizer<HTMLDivElement, HTMLDivElement>) => {
		const first = instance.getVirtualItems()[0];
		if (!headerRef.current || !first) return;
		const shift = first.start - instance.measurementsCache[first.index]!.start;
		headerRef.current.style.top = `${TOP_INSET + shift}px`;
	};
	const pendingRow = useRef<typeof showRow>(undefined);
	const showPendingRow = useEffectEvent(() => {
		const request = pendingRow.current;
		if (!request || !scrollRef.current?.offsetHeight) return;
		const index = items.findIndex((item) => item.key === request.key);
		if (index < 0) {
			pendingRow.current = undefined;
			return;
		}
		deviation.release();
		virtualizer.scrollToIndex(index, {
			align: "center",
			onSettled: (reached) => {
				if (reached && pendingRow.current === request)
					pendingRow.current = undefined;
			},
		});
	});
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
			const index = instance.indexFromElement(element);
			const cached = instance.itemSizeCache.get(instance.options.getItemKey(index));
			if (!instance.scrollElement?.offsetHeight)
				return cached ?? instance.options.estimateSize(index);
			const size = measureElement(element, entry, instance);
			// Extend the default only for rows entirely above a reader moving up.
			// At the top edge let the virtualizer distinguish a remount with a
			// stale cached height from further growth of a row still on screen.
			const offset = instance.scrollOffset ?? 0;
			instance.shouldAdjustScrollPositionOnItemSizeChange =
				cached !== undefined &&
				size !== cached &&
				instance.scrollDirection === "backward" &&
				index < (instance.getVirtualItemForOffset(offset)?.index ?? 0)
					? () => true
					: undefined;
			return size;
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
		// End anchoring also compensates for a change in the history header.
		paddingStart: TOP_INSET + headerSize.height,
		paddingEnd,
		anchorTo: revealHeader ? "start" : "end",
		scrollEndThreshold: END_THRESHOLD_PX,
		onChange: placeHeader,
		observeElementRect: observeChatViewport(endFollow, () => {
			deviation.flush();
			showPendingRow();
		}),
		observeElementOffset: (instance, callback) => {
			const element = instance.scrollElement;
			const input = () => deviation.input();
			element?.addEventListener("wheel", input, { passive: true });
			element?.addEventListener("touchmove", input, { passive: true });
			const unsubscribe = observeElementOffset(
				instance,
				(offset, scrolling) => {
					// Settle even while hidden. Report the last element position,
					// before the virtualizer adds its own held correction.
					if (!instance.scrollElement?.offsetHeight) {
						if (!scrolling) callback(deviation.offset(), false);
						return;
					}
					callback(deviation.scrolled(offset, scrolling), scrolling);
					// The settle report only repeats the last scroll.
					if (!scrolling) return;
					const atEnd = instance.isAtEnd();
					const wasFollowing = endFollow.following;
					const readerMoved = endFollow.scrolled(offset, atEnd);
					// Stop reconciling a jump or the end once the reader takes over.
					if (readerMoved && (pendingRow.current || (wasFollowing && !atEnd))) {
						pendingRow.current = undefined;
						instance.cancelScroll();
					}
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
		scrollToFn: (offset, { adjustments = 0 }, instance) => {
			// A hidden pane clamps a command to zero, less any held correction.
			if (offset <= 0 && !instance.scrollElement?.offsetHeight) {
				instance.cancelScroll();
				return;
			}
			deviation.scrollTo(offset + adjustments);
		},
	});
	useLayoutEffect(() => {
		committedHeight.current = headerSize.height;
	}, [headerSize.height]);
	useLayoutEffect(() => {
		const element = headerRef.current;
		if (!element) return;
		let measured = 0;
		const measure = () => {
			// Hidden panes have no usable layout; retain their last visible geometry.
			if (!scrollRef.current?.offsetHeight) return;
			const height = element.getBoundingClientRect().height;
			if (height === measured) return;
			measured = height;
			// Reveal the header at the top. Use the layout offset: native zero
			// can still be partway down a prepend held for a wheel gesture.
			const atTop = !endFollow.following && (virtualizer.scrollOffset ?? 0) <= 0;
			setHeaderSize({
				height,
				revealFor: atTop && virtualizer.options.count > 0
					? virtualizer.options.getItemKey(0)
					: undefined,
			});
		};
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, [endFollow, virtualizer]);
	const mountedRows = virtualizer.getVirtualItems();
	useLayoutEffect(() => placeHeader(virtualizer));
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
		if (!items.some((item) => item.key === showRow.key)) return;
		handledShowToken.current = showRow.token;
		pendingRow.current = showRow;
		endFollow.unfollow();
		showPendingRow();
	}, [showRow, items, endFollow]);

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
			{/* WebKit ignores scrollbar-gutter for styled scrollbars. Keep the
			    track allocated so shrinking rows cannot resize their own width. */}
			<div
				ref={scrollRef}
				className={`h-full overflow-y-scroll [overflow-anchor:none] ${rowsAtEnd ? "flex flex-col" : ""}`}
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
							pendingRow.current = undefined;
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
