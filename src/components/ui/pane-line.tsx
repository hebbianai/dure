import {
	type ComponentProps,
	type ReactNode,
	type RefObject,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import {
	DISCLOSURE_INDENT,
	Disclosure,
	type DisclosureOpenState,
} from "@/components/ui/disclosure";
import { type ScrollEdges, scrollEdges } from "@/lib/ui/scrollEdges";
import { cn } from "@/lib/utils";

/** One line of a pane under a hairline, at the pane's 12px inset: the box
 * every part below a pane's content stands in. PaneLabel names a part on
 * it, FoldLine folds one to it, and the goal bar holds its controls on it. */
export function PaneLine({
	as: Tag = "section",
	className,
	...props
}: Omit<ComponentProps<"section">, "ref"> & { as?: "section" | "h3" }) {
	return (
		<Tag
			className={cn(
				"shrink-0 border-t border-glass-hairline px-3 py-1.5 text-xs",
				className,
			)}
			{...props}
		/>
	);
}

/** A part's name on its PaneLine, starting where a fold line's label starts
 * (the chevron sits in the gutter before it), so a pane's parts read as
 * parallel sections whether or not they fold. */
export function PaneLabel({
	children,
	...props
}: Omit<ComponentProps<"h3">, "ref">) {
	return (
		<PaneLine as="h3" className="text-muted-foreground" {...props}>
			<span className={cn("block truncate", DISCLOSURE_INDENT)}>
				{children}
			</span>
		</PaneLine>
	);
}

type FoldLineProps = Omit<ComponentProps<"section">, "ref" | "children"> &
	DisclosureOpenState & {
		/** Shown before the summary only when it means something. */
		dot?: ReactNode;
		summary: ReactNode;
		/** Merged over the rows' 12rem cap, e.g. a cap relative to the pane. */
		rowsClassName?: string;
		children: ReactNode;
	};

/** An end of the rows that hides more fades: 1rem at the top once they are
 * scrolled, 1.5rem at the bottom while more follow. The next row shows
 * through the fade, so a list cut short by its cap never reads as
 * complete, and no row ends in a hard slice against the line below. */
const EDGE_FADE =
	"data-[more-above]:[--fold-fade-top:1rem] data-[more-below]:[--fold-fade-bottom:1.5rem] [mask-image:linear-gradient(to_bottom,transparent,black_var(--fold-fade-top,0px),black_calc(100%_-_var(--fold-fade-bottom,0px)),transparent)]";

/** One list that fades only at an edge with more rows out of sight. */
export function FadingRows({ children, className }: { children: ReactNode; className?: string }) {
	const rows = useRef<HTMLDivElement>(null);
	const edges = useScrollEdges(rows);
	return (
		<div
			ref={rows}
			data-more-above={edges.above || undefined}
			data-more-below={edges.below || undefined}
			className={cn("overflow-y-auto", EDGE_FADE, className)}
		>
			{children}
		</div>
	);
}

/** A part of a pane folded to its PaneLine: a dot and the words that sum the
 * part up, unfolding to its rows. The rows take their own height up to a
 * cap, scroll under it, and fade at an end that hides more (EDGE_FADE). */
export function FoldLine(props: FoldLineProps) {
	const {
		dot,
		summary,
		rowsClassName,
		children,
		className,
		open: _open,
		defaultOpen: _defaultOpen,
		onOpenChange: _onOpenChange,
		...section
	} = props;
	return (
		<PaneLine className={cn("text-muted-foreground", className)} {...section}>
			<Disclosure
				{...openStateOf(props)}
				label={
					<span className="inline-flex items-center gap-2 font-normal text-muted-foreground">
						{dot}
						{summary}
					</span>
				}
			>
				<FadingRows className={cn("max-h-48", rowsClassName)}>{children}</FadingRows>
			</Disclosure>
		</PaneLine>
	);
}

/** Just the fold's open state, from props that carry the section's too. */
function openStateOf(props: DisclosureOpenState): DisclosureOpenState {
	return props.open === undefined
		? { defaultOpen: props.defaultOpen, onOpenChange: props.onOpenChange }
		: { open: props.open, onOpenChange: props.onOpenChange };
}

/** Which ends of `scroller` hide its rows (scrollEdges), following its
 * scrolling, its size (a cap relative to a container changes with the
 * window and with what stands below) and its rows: its first child holds
 * them, mounted when the fold opens. */
function useScrollEdges(
	scroller: RefObject<HTMLElement | null>,
): ScrollEdges {
	const [edges, setEdges] = useState<ScrollEdges>(NO_EDGES);
	useLayoutEffect(() => {
		const element = scroller.current;
		if (!element) return;
		const observer = new ResizeObserver(() => measure());
		const measure = () => {
			const list = element.firstElementChild;
			// Rows mount when the fold opens; observing again is a no-op.
			if (list) observer.observe(list);
			const next = scrollEdges(element);
			// A scroll that keeps both ends as they were renders nothing.
			setEdges((last) =>
				last.above === next.above && last.below === next.below ? last : next,
			);
		};
		observer.observe(element);
		element.addEventListener("scroll", measure, { passive: true });
		measure();
		return () => {
			observer.disconnect();
			element.removeEventListener("scroll", measure);
		};
	}, [scroller]);
	return edges;
}

const NO_EDGES: ScrollEdges = { above: false, below: false };
