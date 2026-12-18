import { type ComponentProps, createContext, useContext } from "react";
import { EndlessMotion } from "@/components/ui/endless-motion";
import { cn } from "@/lib/utils";

/** Whether light moves in the shimmering texts inside. A pane sets it while it
 * is in focus. Outside a pane, such as in a large window or the Work view, a
 * person looks at one conversation and it moves.
 *
 * The compositor draws every frame of every moving light, up to 120 a second:
 * eight at once took the window server and the GPU 11% more each (#1599). */
export const ShimmerMoves = createContext(true);

/** The live line of a pane whose agent is at work (SOUL §5): muted text while
 * `active`, with light moving through it where a person looks. Still with
 * reduced motion.
 *
 * The light is a brighter copy of the text seen through a moving window
 * (`.chat-shimmer` in index.css). Styles draw the copy from an attribute, so
 * the page holds the text once. */
export function TextShimmer({
	active = true,
	className,
	children,
	...props
}: Omit<ComponentProps<"span">, "children"> & {
	active?: boolean;
	children: string;
}) {
	const inView = useContext(ShimmerMoves);
	const moves = useContext(EndlessMotion) !== null && inView;
	return (
		<span className={cn(active && "chat-shimmer", className)} {...props}>
			{children}
			{active && moves && (
				<span aria-hidden="true" className="chat-shimmer-light">
					<span data-text={children} />
				</span>
			)}
		</span>
	);
}
