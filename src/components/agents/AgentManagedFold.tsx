import type { ReactNode } from "react";
import { agentRowManagedText } from "@/components/agents/AgentRow";
import { ActivityDot } from "@/components/agents/StatusBits";
import { useAgentManagedSummary } from "@/components/agents/useAgentRelations";
import { FoldLine } from "@/components/ui/pane-line";
import { agentRowManagedState } from "@/lib/agents/agentRowModel";
import { t } from "@/lib/i18n";

/** What an agent manages, folded to one line under a hairline: the words
 * every row uses for it, after the status mark of someone below who needs a
 * person or is working. Unfolded, it holds the caller's rows, mounted only
 * while open so a folded line subscribes to no row. Whether it is open is the
 * caller's. Absent when it manages none. */
export function AgentManagedFold({
	agentId,
	slot,
	open,
	onOpenChange,
	rowsClassName,
	children,
}: {
	agentId: string;
	/** The `data-slot` that tells the surfaces holding the fold apart. */
	slot: string;
	open: boolean;
	onOpenChange: (open: boolean) => void;
	/** Merged over the fold's own cap on its rows. */
	rowsClassName?: string;
	children: ReactNode;
}) {
	const managed = useAgentManagedSummary(agentId);
	if (!managed) return null;
	const state = agentRowManagedState(managed);
	return (
		<FoldLine
			aria-label={t("agents.team.label")}
			data-slot={slot}
			// The status mark of its most urgent member, still: it stands for
			// several agents, and the summary beside it names them.
			dot={state && <ActivityDot activity={state} still decorative />}
			summary={agentRowManagedText(managed)}
			open={open}
			onOpenChange={onOpenChange}
			rowsClassName={rowsClassName}
		>
			{open && children}
		</FoldLine>
	);
}
