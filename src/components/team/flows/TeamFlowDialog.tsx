import type { ComponentProps, ReactNode } from "react";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";

/** The frame every workspace flow opens in. It cannot be dismissed while a
 * request it sent runs (an OS prompt may be up, and the answer belongs to
 * this dialog), nor at all where closing would lose something. */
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
	const dismissible = useTeamFlowsView(
		(view) => closable && view.pending === 0,
	);
	return (
		<Dialog open onOpenChange={(next) => !next && close()}>
			<DialogContent
				className="sm:max-w-md"
				dismiss={dismissible ? "all" : "none"}
				showCloseButton={dismissible}
				onOpenAutoFocus={onOpenAutoFocus}
			>
				{children}
			</DialogContent>
		</Dialog>
	);
}
