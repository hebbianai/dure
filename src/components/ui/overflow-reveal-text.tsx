import {
	memo,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
	type ComponentPropsWithoutRef,
	type RefObject,
} from "react";
import { cn } from "@/lib/utils";

export const OVERFLOW_REVEAL_DELAY_MS = 700;

const MIN_OVERFLOW_PX = 1;
/** How wide the fade at a cut edge is, as FADE and the trailing padding say. */
const FADE_PX = 16;
const FADE =
	"[mask-image:linear-gradient(to_right,black_calc(100%_-_16px),transparent)]";
const MIN_REVEAL_DURATION_MS = 650;
const MAX_REVEAL_DURATION_MS = 3_000;
const REVEAL_DURATION_MS_PER_PX = 10;

function revealDurationMs(distancePx: number) {
	return Math.min(
		MAX_REVEAL_DURATION_MS,
		Math.max(MIN_REVEAL_DURATION_MS, distancePx * REVEAL_DURATION_MS_PER_PX),
	);
}

function reducedMotionRequested() {
	return (
		typeof window.matchMedia === "function" &&
		window.matchMedia("(prefers-reduced-motion: reduce)").matches
	);
}

/** Whether `content` is wider than its `viewport`, kept as either changes
 * size. Only an inline text asks: it alone sets its fade by the answer. */
function useClipped(
	inline: boolean,
	viewportRef: RefObject<HTMLElement | null>,
	contentRef: RefObject<HTMLElement | null>,
): boolean {
	const [clipped, setClipped] = useState(false);
	useLayoutEffect(() => {
		const viewport = viewportRef.current;
		const content = contentRef.current;
		if (!inline || !viewport || !content) return;
		const measure = () =>
			setClipped(content.scrollWidth - viewport.clientWidth > MIN_OVERFLOW_PX);
		measure();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(measure);
		observer.observe(viewport);
		observer.observe(content);
		return () => observer.disconnect();
	}, [inline, viewportRef, contentRef]);
	return clipped;
}

/** A one-line viewport that reveals genuine overflow after an intentional hover.
 * Movement is bounded to the exact clipped distance; fitting text never moves.
 * Children can highlight the same text without changing its reveal identity.
 * It keeps room behind its text for the fade, so at the end of a line the text
 * never fades when it fits. An `inline` one stands between other parts of a
 * line: it keeps none, and fades only while its text is cut. */
export const OverflowRevealText = memo(function OverflowRevealText({
	text,
	children,
	className,
	contentClassName,
	inline = false,
	onPointerEnter,
	onPointerLeave,
	...props
}: ComponentPropsWithoutRef<"span"> & {
	text: string;
	contentClassName?: string;
	inline?: boolean;
}) {
	const viewportRef = useRef<HTMLSpanElement>(null);
	const contentRef = useRef<HTMLSpanElement>(null);
	const clipped = useClipped(inline, viewportRef, contentRef);
	const revealTimerRef = useRef<number | null>(null);
	const [reveal, setReveal] = useState<{
		readonly text: string;
		readonly distancePx: number;
	} | null>(null);
	const activeDistance = reveal?.text === text ? reveal.distancePx : null;

	const cancelPendingReveal = () => {
		if (revealTimerRef.current === null) return;
		window.clearTimeout(revealTimerRef.current);
		revealTimerRef.current = null;
	};

	useEffect(
		() => () => {
			if (revealTimerRef.current !== null) {
				window.clearTimeout(revealTimerRef.current);
			}
		},
		[],
	);

	return (
		<span
			ref={viewportRef}
			data-slot="overflow-reveal-text"
			className={cn(
				"block min-w-0 overflow-hidden whitespace-nowrap",
				(!inline || clipped) && FADE,
				className,
			)}
			onPointerEnter={(event) => {
				onPointerEnter?.(event);
				if (event.defaultPrevented) return;
				if (event.pointerType === "touch" || reducedMotionRequested()) return;
				cancelPendingReveal();
				const content = contentRef.current;
				if (!content) return;
				const distancePx = Math.round(
					content.scrollWidth - event.currentTarget.clientWidth,
				);
				if (distancePx <= MIN_OVERFLOW_PX) return;
				revealTimerRef.current = window.setTimeout(() => {
					revealTimerRef.current = null;
					// An inline text has no room behind it, so it moves clear of the
					// fade as well.
					setReveal({
						text,
						distancePx: distancePx + (inline ? FADE_PX : 0),
					});
				}, OVERFLOW_REVEAL_DELAY_MS);
			}}
			onPointerLeave={(event) => {
				onPointerLeave?.(event);
				cancelPendingReveal();
				setReveal(null);
			}}
			{...props}
		>
			<span
				ref={contentRef}
				data-slot="overflow-reveal-text-content"
				className={cn(
					"inline-block min-w-full whitespace-nowrap align-top transition-transform motion-reduce:transition-none",
					!inline && "pr-4",
					contentClassName,
				)}
				style={{
					transform:
						activeDistance === null
							? undefined
							: `translateX(-${activeDistance}px)`,
					transitionDuration:
						activeDistance === null
							? "160ms"
							: `${revealDurationMs(activeDistance)}ms`,
					transitionTimingFunction:
						activeDistance === null ? "ease-out" : "linear",
				}}
			>
				{children ?? text}
			</span>
		</span>
	);
});
