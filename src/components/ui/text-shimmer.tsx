import type { ComponentProps } from "react";
import { cn } from "@/lib/utils";

/** Text with light moving through it while `active`: the one live line of a
 * pane whose agent is at work (SOUL §5). Still with reduced motion.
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
	return (
		<span className={cn(active && "chat-shimmer", className)} {...props}>
			{children}
			{active && (
				<span aria-hidden="true" className="chat-shimmer-light">
					<span data-text={children} />
				</span>
			)}
		</span>
	);
}
