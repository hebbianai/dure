import {
	type ComponentProps,
	type ReactNode,
	useEffect,
	useState,
} from "react";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { HOLD_LIMIT_MS } from "@/lib/team/flows/workspaceFlows";
import { cn } from "@/lib/utils";
import { OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";

/** The frame every workspace flow opens in. While a request whose answer
 * lives only here runs, it cannot be dismissed, up to `HOLD_LIMIT_MS`: past
 * that the request is overdue and the person may close it, so nothing keeps
 * the window. Where closing would lose something it closes only by its own
 * button. */
export function TeamFlowDialog({
	closable = true,
	onOpenAutoFocus,
	children,
}: {
	/** False where only the dialog's own button may close it. */
	closable?: boolean;
	onOpenAutoFocus?: ComponentProps<typeof DialogContent>["onOpenAutoFocus"];
	children: ReactNode;
}) {
	const close = useTeamFlowsView((view) => view.close);
	const holding = useTeamFlowsView(
		(view) => view.held !== null && view.held === view.dialog,
	);
	const [overdue, setOverdue] = useState(false);
	useEffect(() => {
		setOverdue(false);
		if (!holding) return;
		const timer = window.setTimeout(() => setOverdue(true), HOLD_LIMIT_MS);
		return () => window.clearTimeout(timer);
	}, [holding]);
	const dismissible = closable && (!holding || overdue);
	return (
		<Dialog open onOpenChange={(next) => !next && dismissible && close()}>
			<DialogContent
				// Opaque: these are decision surfaces (design/SOUL.md section 4),
				// and what sits behind them must not read through.
				className={cn(OPAQUE_SURFACE_CLASS, "sm:max-w-md")}
				dismiss={dismissible ? "all" : "none"}
				showCloseButton={dismissible}
				onOpenAutoFocus={onOpenAutoFocus}
			>
				{children}
			</DialogContent>
		</Dialog>
	);
}
