import { Fragment } from "react";
import { OverflowRevealText } from "@/components/ui/overflow-reveal-text";
import { WholeWords } from "@/components/ui/whole-words";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** One part of a row's second line; `mono` where a person could paste it
 * (`rowInfoLine.ts`). */
export interface RowInfoPart {
	readonly text: string;
	readonly mono?: boolean;
}

const SEPARATOR = " · ";

/** The parts of a row's second line, each in its own font, as one text that
 * reveals what its width cuts off. The computer a row is on leads them and is
 * never cut: where too little of the line is left beside it, the parts go on
 * a line of their own. */
export function SpacesRowInfoLine({
	computer,
	parts,
	wrap,
	className = "text-sidebar-foreground/70",
}: {
	computer?: string;
	wrap?: boolean;
	parts: readonly RowInfoPart[];
	className?: string;
}) {
	if (wrap) {
		// Each field owns its leading separator. Clip that gutter at the
		// start of every flex line, including when a field wraps.
		return (
			<span
				className={cn("min-w-0 flex-1 overflow-hidden text-meta", className)}
			>
				<span data-slot="space-row-info" className="-ml-3 flex flex-wrap">
					{parts.map(({ text, mono }, index) => (
						<span
							key={index}
							className={cn(
								"relative max-w-full truncate pl-3 before:absolute before:inset-y-0 before:left-0 before:w-3 before:text-center before:font-sans before:content-['·']",
								mono && "font-mono",
							)}
						>
							{text}
						</span>
					))}
				</span>
			</span>
		);
	}
	const line = parts.length > 0 && (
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
	if (!computer) return line;
	return (
		<span className={cn("min-w-0 flex-1 overflow-hidden text-meta", className)}>
			{/* Each item starts with a separator's width, which the edge cuts off:
			    a line of its own starts without the dot. */}
			<span className="-ml-2.5 flex flex-wrap">
				<span className="min-w-0 max-w-full break-words pl-2.5">
					<WholeWords text={t("agents.row.runsOn", { location: computer })} />
				</span>
				{line && (
					<span className="relative min-w-0 grow basis-16 pl-2.5">
						<span className="absolute inset-y-0 left-0 w-2.5 text-center">
							{SEPARATOR}
						</span>
						{line}
					</span>
				)}
			</span>
		</span>
	);
}
