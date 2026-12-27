import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

// Its buttons are drawn at the size of its words.
const LINE =
	"flex min-w-0 items-baseline gap-2 text-[0.85em] text-muted-foreground [&_[data-slot=button]]:text-[length:inherit]";

/** The line's place, level with the words of the message above it. */
export function NowLine({ wraps, children }: { wraps?: boolean; children: ReactNode }) {
	return (
		// No live region: its time changes as the turn goes.
		<div data-slot="team-agent-now" className="shrink-0 px-2.5 pb-1 @2xl/chat:px-4">
			<div className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5">
				<div className="col-start-2 min-w-0">
					<div className={cn(LINE, wraps && "flex-wrap gap-y-1")}>{children}</div>
				</div>
			</div>
		</div>
	);
}
