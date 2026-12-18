import { Fragment } from "react";
import { cn } from "@/lib/utils";

/** `text` with each mention of `name` kept on one line: a browser breaks
 * after the hyphen of a name such as "build-box", and at the spaces of
 * "Build box 2". `className` styles `name`, such as a command set in the code
 * face. */
export function KeepWhole({
	text,
	name,
	className,
}: {
	text: string;
	name?: string;
	className?: string;
}) {
	if (!name || !text.includes(name)) return text;
	return text.split(name).map((part, index) => (
		// The parts of one fixed sentence never move.
		// biome-ignore lint/suspicious/noArrayIndexKey: see above
		<Fragment key={index}>
			{index > 0 && (
				<span className={cn("whitespace-nowrap", className)}>{name}</span>
			)}
			{part}
		</Fragment>
	));
}
