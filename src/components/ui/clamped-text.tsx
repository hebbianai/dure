import { Fragment, useLayoutEffect, useState } from "react";
import { Titled } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

/** The classes that cut a text after so many lines. Tailwind sees only whole
 *  class names, so each count has its own. */
const CLAMP = { 1: "line-clamp-1", 2: "line-clamp-2", 3: "line-clamp-3" } as const;

/** Whether `node` holds more than it shows, down or across, kept as either
 *  changes size. */
function useCut(node: HTMLElement | null): boolean {
	const [cut, setCut] = useState(false);
	useLayoutEffect(() => {
		if (!node) return;
		const measure = () =>
			setCut(
				node.scrollHeight - node.clientHeight > 1 ||
					node.scrollWidth - node.clientWidth > 1,
			);
		measure();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(measure);
		observer.observe(node);
		return () => observer.disconnect();
	}, [node]);
	return cut;
}

/**
 * `words`, a space between each, wrapped to at most `lines` lines and ended
 * with an ellipsis where they are cut. A line breaks only between words, so a
 * host name or path in one stays whole. While anything is cut, the shared
 * tooltip shows all of it.
 */
export function ClampedText({
	words,
	lines,
	className,
}: {
	words: readonly string[];
	lines: keyof typeof CLAMP;
	className?: string;
}) {
	const [node, setNode] = useState<HTMLSpanElement | null>(null);
	const cut = useCut(node);
	return (
		<Titled title={cut ? words.join(" ") : undefined}>
			<span ref={setNode} data-slot="clamped-text" className={cn(CLAMP[lines], className)}>
				{words.map((word, at) => (
					// A word may repeat, and words never reorder: its place is its key.
					<Fragment key={at}>
						{at > 0 && " "}
						<span className="whitespace-nowrap">{word}</span>
					</Fragment>
				))}
			</span>
		</Titled>
	);
}
