import { Fragment } from "react";
import { cn } from "@/lib/utils";

/** `text` with each mention of `name`, or of each of several, kept on one
 * line: a browser breaks after the hyphen of a name such as "build-box", and at
 * the spaces of "Build box 2". `className` styles each, such as a command set in
 * the code face. */
export function KeepWhole({
	text,
	name,
	className,
}: {
	text: string;
	name?: string | readonly string[];
	className?: string;
}) {
	const names = (typeof name === "string" ? [name] : (name ?? []))
		.filter((each) => each !== "" && text.includes(each))
		// One name can begin with another: "build" and "build-box".
		.sort((a, b) => b.length - a.length);
	if (names.length === 0) return text;
	const mentions = new RegExp(
		`(${names.map((each) => each.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`,
	);
	// The parts between the mentions and the mentions take turns.
	return text.split(mentions).map((part, index) => (
		// The parts of one fixed sentence never move.
		// biome-ignore lint/suspicious/noArrayIndexKey: see above
		<Fragment key={index}>
			{index % 2 === 1 ? (
				<span className={cn("whitespace-nowrap", className)}>{part}</span>
			) : (
				part
			)}
		</Fragment>
	));
}
