import { Clock3 } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import { removeFromWaitingChange } from "@/lib/agents/agentRuntimeAtRestActions";
import { providerMoveFailureReason, waitingMoveEnded } from "@/lib/agents/providerMove";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { type Agent, PROVIDERS } from "@/types";

/** The move to another provider an agent makes when its turn ends (#2857), and
 * the one press that takes it back; or why it was not made. */
export function WorkKeptProviderMove({ agent }: { agent: Agent }) {
	const [busy, setBusy] = useState(false);
	const change = agentWaitingChange(agent);
	if (!change?.moveTo) return null;
	const provider = PROVIDERS[change.moveTo.provider].label;
	const from = PROVIDERS[agent.provider].label;
	const remove = () => {
		setBusy(true);
		void removeFromWaitingChange(
			{ agentId: agent.id, backendProfileId: agentManagerBackendProfileId(agent) },
			"moveTo",
		)
			.catch((error: unknown) =>
				showErrorToast(providerMoveFailureReason(error instanceof Error ? error.message : String(error))),
			)
			.finally(() => setBusy(false));
	};
	if (change.cause !== undefined) {
		return (
			<div data-slot="work-kept-provider-move" className="flex flex-col items-start gap-1.5 py-1">
				<ErrorText className="text-status-warn" title={change.cause}>
					{t("agents.move.ended", { provider, reason: waitingMoveEnded(change.moveTo.provider, change.cause) })}
				</ErrorText>
				<Button type="button" variant="outline" size="xs" disabled={busy} onClick={remove}>
					{t("agents.move.stay", { from })}
				</Button>
			</div>
		);
	}
	return (
		<div
			data-slot="work-kept-provider-move"
			className="flex min-h-8 flex-wrap items-center justify-end gap-x-2 py-1 text-right"
		>
			<p role="status" className="m-0 flex items-center gap-1 text-xs text-muted-foreground">
				<Clock3 aria-hidden="true" className="size-3 shrink-0 text-status-warn" />
				{t("agents.move.waits", { provider })}
			</p>
			<Button
				type="button"
				variant="outline"
				size="xs"
				aria-label={t("agents.move.stay", { from })}
				disabled={busy}
				onClick={remove}
			>
				{t("common.cancel")}
			</Button>
		</div>
	);
}
