import type { ComponentProps } from "react";
import { shimmerText } from "@/lib/ui/textShimmer";
import { cn } from "@/lib/utils";

const shimmer = (element: HTMLSpanElement | null) =>
	element ? shimmerText(element) : undefined;

/** Text with light moving through it while `active`: the one live line of a
 * pane whose agent is at work (SOUL §5). Still with reduced motion. */
export function TextShimmer({
	active = true,
	className,
	...props
}: Omit<ComponentProps<"span">, "ref"> & { active?: boolean }) {
	return (
		<span
			ref={active ? shimmer : undefined}
			className={cn(active && "chat-shimmer", className)}
			{...props}
		/>
	);
}
