import type { ReactNode } from "react";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { cn } from "@/lib/utils";
import type { WorkListBandKey } from "@/lib/work/workListViewOptions";

/** Collapsible top-level band header in the Work sidebar (Projects,
 * Connections, Recents), styled consistently with Dure's sidebar hierarchy. */
export function WorkListBand({
	band,
	label,
	folded,
	count,
	onToggle,
	children,
}: {
	readonly band: WorkListBandKey;
	readonly label: string;
	readonly folded: boolean;
	readonly count?: number;
	onToggle(): void;
	readonly children: ReactNode;
}) {
	return (
		<div data-slot="work-band" data-band={band} className="mt-2 first:mt-0">
			<div className="group/label px-2.5 pb-0.5">
				<button
					type="button"
					aria-expanded={!folded}
					onClick={onToggle}
					className={cn(
						"flex h-6 w-full min-w-0 items-center gap-1 rounded-md px-1 text-left text-[11px] font-medium outline-none focus-visible:ring-1 focus-visible:ring-ring",
						sidebarSectionLabelTone(),
					)}
				>
					<span className="truncate">{label}</span>
					<DisclosureChevron
						hint
						open={!folded}
						className="text-muted-foreground/70"
					/>
					{folded && count !== undefined && count > 0 && (
						<span className="ml-auto pl-2 font-normal text-muted-foreground/70 tabular-nums">
							{count}
						</span>
					)}
				</button>
			</div>
			{!folded && children}
		</div>
	);
}
