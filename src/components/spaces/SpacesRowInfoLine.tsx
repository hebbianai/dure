import { cn } from "@/lib/utils";

/** One part of a row's second line; `mono` where a person could paste it
 * (`rowInfoLine.ts`). */
interface RowInfoPart {
	readonly text: string;
	readonly mono?: boolean;
}

export function SpacesRowInfoLine({ parts }: { parts: readonly RowInfoPart[] }) {
	// Each field owns its leading separator. Clip that gutter at the
	// start of every flex line, including when a field wraps.
	return (
		<span className="min-w-0 flex-1 overflow-hidden text-meta text-sidebar-foreground/70">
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
