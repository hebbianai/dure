import type { ComponentPropsWithoutRef } from "react";
import { hostNameEnd, hostNameParts } from "@/lib/ssh/hostNameParts";
import { cn } from "@/lib/utils";

/** A Host's name, or a sentence that has one in it, shown whole over as many
 *  lines as it takes. A line ends after a dot or at a space, and the last two
 *  parts of a name share one; a part breaks after a hyphen, and then anywhere,
 *  only where it alone is wider than its line.
 *  Its label is `text` too: a browser reads a space between the parts. */
export function HostNameText({
	text,
	className,
	...props
}: Omit<ComponentPropsWithoutRef<"span">, "children"> & { text: string }) {
	return (
		<span
			data-slot="host-name"
			role="img"
			aria-label={text}
			className={cn("min-w-0 wrap-anywhere", className)}
			{...props}
		>
			{hostNameParts(text).map((part, at) => {
				if (part === " ") return part;
				const [before, held, after] = hostNameEnd(part);
				return (
					// The first part starts its line, so it breaks only where that line
					// is too short for it. It is no block of its own: a block goes below
					// what floats beside the line rather than break there.
					// The parts of one text never change places.
					<span key={at} className={at > 0 ? "inline-block max-w-full" : undefined}>
						{before}
						{held && <span className="whitespace-nowrap">{held}</span>}
						{after}
					</span>
				);
			})}
		</span>
	);
}
