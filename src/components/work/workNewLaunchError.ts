import { ProviderPreflightError } from "@/lib/agents/providerPreflight";
import { preflightDisplay } from "@/lib/agents/providerPreflightStatus";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import { startFailureDetails } from "@/lib/agents/startStepFailure";
import { type WorkLevel, workLabel } from "@/lib/agents/launchMenu";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import { dureBackendAuthorityChanged, dureBackendRefused } from "@/lib/ipc/dureBackend";

/** Only a refused request can release the choice. An unanswered Send keeps
 * its original attempt until the host confirms what happened. */
export function staleWorkPreview(cause: unknown, kind: WorkLevel) {
	const conflict = "agent_spawn_revision_conflict";
	if (dureBackendRefused(cause, conflict) || (cause instanceof DureAgentRunError && cause.code === conflict))
		return t("work.new.kindChanged", { kind: workLabel(kind) });
	if (dureBackendAuthorityChanged(cause)) return t("ipc.dureBackend.generationChanged");
}

/** User-facing failure copy shared by immediate and queued Work New starts.
 * `hostName` is the server the start was for, or null for this computer. */
export function workNewLaunchErrorText(
	cause: unknown,
	hostName: string | null,
): string {
	if (cause instanceof ProviderPreflightError) {
		return preflightDisplay(cause.preflight).detail ?? cause.message;
	}
	if (startFailureDetails(cause)) {
		return quickDispatchFailureMessage(cause, hostName);
	}
	return cause instanceof Error ? cause.message : String(cause);
}
