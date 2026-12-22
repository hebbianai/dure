import { t } from "@/lib/i18n";
import type {
	HubDiagnosticsState,
	HubLaunchReason,
	HubPanicSummary,
	LastHubExit,
} from "@/lib/ipc/dureHubDiagnostics";
import { observedIdleDuration } from "@/lib/usage/agentIdleDiagnostics";

export function hubDiagnosticsStateLabel(state: HubDiagnosticsState): string {
	switch (state) {
		case "running":
			return t("usage.hubDiagnostics.state.running");
		case "running_without_record":
			return t("usage.hubDiagnostics.state.runningWithoutRecord");
		case "not_running":
			return t("usage.hubDiagnostics.state.notRunning");
	}
}

export function hubLaunchReasonLabel(reason: HubLaunchReason): string {
	switch (reason) {
		case "first_start":
			return t("usage.hubDiagnostics.launch.firstStart");
		case "restart_unreachable":
			return t("usage.hubDiagnostics.launch.restartUnreachable");
		case "replacement":
			return t("usage.hubDiagnostics.launch.replacement");
		case "activation_recovery":
			return t("usage.hubDiagnostics.launch.activationRecovery");
		case "unspecified":
			return t("usage.hubDiagnostics.launch.unspecified");
	}
}

export function hubExitSummary(exit: LastHubExit): string {
	const duration = observedIdleDuration(exit.uptimeMs);
	const pid = String(exit.processId);
	switch (exit.cause) {
		case "shutdown":
			return t("usage.hubDiagnostics.exit.shutdown", { duration, pid });
		case "signal":
			return t("usage.hubDiagnostics.exit.signal", {
				signal: exit.signal ?? t("usage.hubDiagnostics.exit.signalUnknown"),
				duration,
				pid,
			});
		case "error":
			return t("usage.hubDiagnostics.exit.error", {
				duration,
				pid,
				error: exit.error ?? t("common.unknown"),
			});
		case "panic":
			return t("usage.hubDiagnostics.exit.panic", { duration, pid });
		case "unrecorded":
			return t("usage.hubDiagnostics.exit.unrecorded", { duration, pid });
	}
}

export function hubPanicSummaryLine(panic: HubPanicSummary): string | null {
	const parts = [panic.message, panic.location].filter(
		(part): part is string => Boolean(part),
	);
	return parts.length > 0 ? parts.join(" · ") : null;
}
