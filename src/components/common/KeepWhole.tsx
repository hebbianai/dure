import { Fragment, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/** `text` with each mention of `name` kept on one line: a browser breaks
 * after the hyphen of a name such as "build-box", and at the spaces of
 * "Build box 2". `className` styles `name`, such as a command set in the code
 * face. A list keeps each part whole, with room to wrap between them. */
export function KeepWhole({
	text,
	name,
	className,
}: {
	text: string;
	name?: string | readonly string[];
	className?: string;
}): ReactNode {
	const [part, ...rest] = typeof name === "string" ? [name] : (name ?? []);
	if (!part) return text;
	return text.split(part).map((piece, index) => (
		// The parts of one fixed sentence never move.
		<Fragment key={index}>
			{index > 0 && (
				<span className={cn("whitespace-nowrap", className)}>{part}</span>
			)}
			{rest.length ? (
				<KeepWhole text={piece} name={rest} className={className} />
			) : (
				piece
			)}
		</Fragment>
	));
}
