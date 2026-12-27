import type { ComponentPropsWithoutRef } from "react";
import { WholeWords } from "@/components/ui/whole-words";
import { cn } from "@/lib/utils";

/** A Host's name, or a sentence that has one in it, shown whole over as many
 *  lines as it takes. A line ends after a dot or at a space, never at a
 *  hyphen; a part breaks inside only where it alone is wider than the line.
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
			{text.split(/(?<=\.)(?=\S)/).map((part, at) => (
				// The parts of one text never change places.
				<WholeWords key={at} text={part} />
			))}
		</span>
	);
}
