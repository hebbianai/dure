import { Fragment } from "react";
import { OverflowRevealText } from "@/components/ui/overflow-reveal-text";
import { cn } from "@/lib/utils";

/** One part of a row's second line; `mono` where a person could paste it
 * (`rowInfoLine.ts`). */
export interface RowInfoPart {
	readonly text: string;
	readonly mono?: boolean;
}

const SEPARATOR = " · ";

/** The parts of a row's second line, each in its own font, as one text that
 * reveals what its width cuts off. */
export function SpacesRowInfoLine({
	parts,
	className = "text-sidebar-foreground/70",
}: {
	parts: readonly RowInfoPart[];
	className?: string;
}) {
	return (
		<OverflowRevealText
			text={parts.map(({ text }) => text).join(SEPARATOR)}
			className={cn("flex-1 text-meta", className)}
		>
			{parts.map(({ text, mono }, index) => (
				// Parts have no identity of their own: the line is their order.
				<Fragment key={`${index}:${text}`}>
					{index > 0 && SEPARATOR}
					{mono ? <span className="font-mono">{text}</span> : text}
				</Fragment>
			))}
		</OverflowRevealText>
	);
}
